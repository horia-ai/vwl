use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Barrier,
};
use tempfile::tempdir;
use vwl_core::factory_scope::{admits, Lineage, ScopeSelector, ScopeState, ScopeStore};

#[derive(Debug, Deserialize)]
struct TestEvent {
    seq: u64,
    scope_key: String,
    action: String,
}

fn write_factory_config(root: &Path, raw: &str) {
    let dir = root.join(".vwl").join("factory");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("config.yaml"), raw).unwrap();
}

fn read_events(root: &Path) -> Vec<TestEvent> {
    let path = root.join(".vwl").join("factory").join("scope_events.jsonl");
    if !path.exists() {
        return Vec::new();
    }
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<TestEvent>(line).unwrap())
        .collect()
}

fn lineage(project: &str) -> Lineage {
    Lineage {
        task_issue: BTreeMap::new(),
        issue_milestone: BTreeMap::new(),
        task_project: project.to_string(),
        descendants: BTreeMap::new(),
    }
}

#[test]
fn test_scope_selector_parsing_table_and_display() {
    let cases = vec![
        (
            "issue #918",
            ScopeSelector::Issue(918),
            "issue:918",
            "issue #918",
        ),
        (
            "ISSUE 918",
            ScopeSelector::Issue(918),
            "issue:918",
            "issue #918",
        ),
        (
            "milestone M3",
            ScopeSelector::Milestone("M3".to_string()),
            "milestone:M3",
            "milestone M3",
        ),
        (
            "PrOjEcT P91",
            ScopeSelector::Project("P91".to_string()),
            "project:P91",
            "project P91",
        ),
        (
            "wu WU-9",
            ScopeSelector::WorkUnit("WU-9".to_string()),
            "wu:WU-9",
            "wu WU-9",
        ),
    ];

    for (raw, expected, key, display) in cases {
        let parsed = ScopeSelector::parse(raw).unwrap();
        assert_eq!(parsed, expected, "failed to parse {raw}");
        assert_eq!(parsed.canonical_key(), key);
        assert_eq!(parsed.to_string(), display);
    }
}

#[test]
fn test_resolve_default_scope_and_missing_error() {
    let dir = tempdir().unwrap();
    write_factory_config(dir.path(), "default_scope: \"project:P91\"\n");

    assert_eq!(
        ScopeStore::resolve_default(dir.path()).unwrap(),
        ScopeSelector::Project("P91".to_string())
    );

    let missing = tempdir().unwrap();
    let err = ScopeStore::resolve_default(missing.path())
        .unwrap_err()
        .to_string();
    assert!(err.contains("SCOPE_DEFAULT_MISSING: pass an explicit selector"));

    let absent = tempdir().unwrap();
    write_factory_config(absent.path(), "other_key: true\n");
    let err = ScopeStore::resolve_default(absent.path())
        .unwrap_err()
        .to_string();
    assert!(err.contains("SCOPE_DEFAULT_MISSING: pass an explicit selector"));
}

#[test]
fn test_concurrent_start_is_idempotent_and_logs_exactly_one_start_event() {
    let dir = tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let barrier = Arc::new(Barrier::new(8));
    let selector = ScopeSelector::Issue(918);
    let mut results = Vec::new();

    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for idx in 0..8 {
            let root = root.clone();
            let barrier = Arc::clone(&barrier);
            let selector = selector.clone();
            handles.push(scope.spawn(move || {
                let store = ScopeStore::new(&root);
                barrier.wait();
                store
                    .start(&selector, &format!("actor-{idx}"))
                    .map_err(|err| err.to_string())
            }));
        }
        for handle in handles {
            results.push(handle.join().unwrap());
        }
    });

    let records: Vec<_> = results.into_iter().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(records.len(), 8);
    assert!(records
        .iter()
        .all(|record| record.state == ScopeState::Active));
    assert!(records
        .iter()
        .all(|record| record.scope_key == "issue:918" && record.since_seq == records[0].since_seq));

    let starts: Vec<_> = read_events(dir.path())
        .into_iter()
        .filter(|event| event.scope_key == "issue:918" && event.action == "start")
        .collect();
    assert_eq!(starts.len(), 1, "expected one durable start event");
    assert_eq!(ScopeStore::new(dir.path()).list().unwrap().len(), 1);
}

#[test]
fn test_admits_for_each_scope_type_and_membership_change() {
    let mut lineage = Lineage {
        task_issue: BTreeMap::from([("TASK-918".to_string(), 918), ("TASK-919".to_string(), 919)]),
        issue_milestone: BTreeMap::from([(918_u64, "M3".to_string()), (919_u64, "M4".to_string())]),
        task_project: "P91".to_string(),
        descendants: BTreeMap::from([
            (
                "WU-9".to_string(),
                vec!["WU-9.1".to_string(), "WU-9.2".to_string()],
            ),
            (
                "WU-9.1".to_string(),
                vec!["WU-9.1.a".to_string(), "DEPENDENT-ONLY".to_string()],
            ),
        ]),
    };

    assert!(admits(&ScopeSelector::Issue(918), "TASK-918", &lineage));
    assert!(!admits(&ScopeSelector::Issue(918), "TASK-919", &lineage));
    assert!(!admits(
        &ScopeSelector::Issue(918),
        "issue-918-text-only",
        &lineage,
    ));
    assert!(!admits(
        &ScopeSelector::Issue(918),
        "DEPENDENT-ONLY",
        &lineage,
    ));

    assert!(admits(
        &ScopeSelector::Milestone("M3".to_string()),
        "TASK-918",
        &lineage,
    ));
    lineage.issue_milestone.insert(918, "M4".to_string());
    assert!(!admits(
        &ScopeSelector::Milestone("M3".to_string()),
        "TASK-918",
        &lineage,
    ));

    assert!(admits(
        &ScopeSelector::Project("P91".to_string()),
        "ANY-TASK",
        &lineage,
    ));
    assert!(!admits(
        &ScopeSelector::Project("P92".to_string()),
        "ANY-TASK",
        &lineage,
    ));

    assert!(admits(
        &ScopeSelector::WorkUnit("WU-9".to_string()),
        "WU-9",
        &lineage,
    ));
    assert!(admits(
        &ScopeSelector::WorkUnit("WU-9".to_string()),
        "WU-9.1",
        &lineage,
    ));
    assert!(admits(
        &ScopeSelector::WorkUnit("WU-9".to_string()),
        "WU-9.1.a",
        &lineage,
    ));
    assert!(!admits(
        &ScopeSelector::WorkUnit("WU-9".to_string()),
        "OTHER-WU",
        &lineage,
    ));
}

#[test]
fn test_pause_closes_admit_claim_and_resume_reopens() {
    let dir = tempdir().unwrap();
    let selector = ScopeSelector::Project("P91".to_string());
    let store = ScopeStore::new(dir.path());
    let started = store.start(&selector, "starter").unwrap();

    let admitted = ScopeStore::admit_claim(dir.path(), "TASK-1", &lineage("P91"), 1).unwrap();
    assert_eq!(admitted.scope_key, "project:P91");
    assert_eq!(admitted.seq, started.since_seq);

    let paused = store.pause(&selector, "pauser").unwrap();
    assert_eq!(paused.state, ScopeState::Paused);

    let err = ScopeStore::admit_claim(dir.path(), "TASK-1", &lineage("P91"), 2)
        .unwrap_err()
        .to_string();
    assert!(err.contains("SCOPE_CLOSED: no active scope admits TASK-1"));
    assert!(err.contains("project:P91"));

    let resumed = store.resume(&selector, "resumer").unwrap();
    assert_eq!(resumed.state, ScopeState::Active);

    let admitted = ScopeStore::admit_claim(dir.path(), "TASK-1", &lineage("P91"), 3).unwrap();
    assert_eq!(admitted.scope_key, "project:P91");
    assert_eq!(admitted.seq, resumed.since_seq);
}

#[test]
fn test_overlapping_issue_and_project_scopes_admit_via_active_project_when_issue_paused() {
    let dir = tempdir().unwrap();
    let store = ScopeStore::new(dir.path());
    let issue = ScopeSelector::Issue(918);
    let project = ScopeSelector::Project("P91".to_string());
    store.start(&issue, "starter-issue").unwrap();
    let project_record = store.start(&project, "starter-project").unwrap();
    store.pause(&issue, "pauser").unwrap();

    let mut lineage = lineage("P91");
    lineage.task_issue.insert("TASK-918".to_string(), 918);

    let admitted = ScopeStore::admit_claim(dir.path(), "TASK-918", &lineage, 10).unwrap();
    assert_eq!(admitted.scope_key, "project:P91");
    assert_eq!(admitted.seq, project_record.since_seq);
}

#[test]
fn test_pause_race_never_admits_with_seq_greater_than_pause_seq() {
    let dir = tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let selector = ScopeSelector::Project("P91".to_string());
    let store = ScopeStore::new(&root);
    store.start(&selector, "starter").unwrap();

    for iteration in 0..50 {
        if iteration > 0 {
            store
                .resume(&selector, &format!("resume-{iteration}"))
                .unwrap();
        }

        let barrier = Arc::new(Barrier::new(2));
        let pause_done = Arc::new(AtomicBool::new(false));
        let claimant_root = root.clone();
        let pauser_root = root.clone();
        let selector_for_pause = selector.clone();
        let barrier_for_pause = Arc::clone(&barrier);
        let barrier_for_claim = Arc::clone(&barrier);
        let pause_done_for_pause = Arc::clone(&pause_done);
        let pause_done_for_claim = Arc::clone(&pause_done);
        let claimant_lineage = lineage("P91");

        let (pause_seq, admitted_seqs) = std::thread::scope(|scope| {
            let pause_handle = scope.spawn(move || {
                let store = ScopeStore::new(&pauser_root);
                barrier_for_pause.wait();
                let paused = store
                    .pause(&selector_for_pause, &format!("pauser-{iteration}"))
                    .unwrap();
                pause_done_for_pause.store(true, Ordering::SeqCst);
                paused.since_seq
            });

            let claim_handle = scope.spawn(move || {
                let mut admitted = Vec::new();
                barrier_for_claim.wait();
                for _ in 0..256 {
                    match ScopeStore::admit_claim(&claimant_root, "TASK-RACE", &claimant_lineage, 0)
                    {
                        Ok(result) => admitted.push(result.seq),
                        Err(err) => {
                            if pause_done_for_claim.load(Ordering::SeqCst)
                                && err.to_string().contains("SCOPE_CLOSED")
                            {
                                break;
                            }
                        }
                    }
                    std::thread::yield_now();
                }
                admitted
            });

            (pause_handle.join().unwrap(), claim_handle.join().unwrap())
        });

        let logged_pause_seq = read_events(&root)
            .into_iter()
            .rev()
            .find(|event| event.scope_key == "project:P91" && event.action == "pause")
            .unwrap()
            .seq;
        assert_eq!(pause_seq, logged_pause_seq);
        assert!(
            admitted_seqs.iter().all(|seq| *seq <= pause_seq),
            "observed admits {:?} after pause seq {pause_seq}",
            admitted_seqs
        );
    }
}

#[test]
fn test_status_reports_closed_for_paused_scope_and_survives_restart() {
    let dir = tempdir().unwrap();
    let selector = ScopeSelector::Project("P91".to_string());
    let store = ScopeStore::new(dir.path());
    store.start(&selector, "starter").unwrap();
    store
        .set_in_flight(&selector, vec!["WU-1".to_string(), "WU-2".to_string()])
        .unwrap();
    let paused = store.pause(&selector, "pauser").unwrap();

    let status = store.status(&selector).unwrap();
    assert_eq!(status.state, ScopeState::Paused);
    assert_eq!(status.since_seq, paused.since_seq);
    assert_eq!(
        status.in_flight,
        vec!["WU-1".to_string(), "WU-2".to_string()]
    );
    assert!(format!("{status}").contains("new autonomous claims: Closed"));

    let reopened = ScopeStore::new(dir.path());
    let status_after_restart = reopened.status(&selector).unwrap();
    assert_eq!(status_after_restart.state, ScopeState::Paused);
    assert_eq!(status_after_restart.since_seq, paused.since_seq);
    assert_eq!(status_after_restart.in_flight, status.in_flight);

    let listed = reopened.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].scope_key, "project:P91");
}
