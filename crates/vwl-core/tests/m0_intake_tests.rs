//! M0-INTAKE-002: governed GitHub-Issue intake + Triage/Spec slot chain.
//! Strict TDD: these tests are written first against `vwl_core::intake`.

use std::fs;
use std::sync::{Arc, Barrier};
use std::thread;

use serde_json::json;
use tempfile::tempdir;

use vwl_core::claim_lease::{ClaimLeaseStore, SlotKind};
use vwl_core::factory_scope::{admits, Lineage, ScopeSelector, ScopeStore};
use vwl_core::intake::{
    GithubIssueSnapshot, IntakeOutcome, IntakeStage, IntakeStore, TriageRouting,
};

const NOW: u64 = 1_700_000_000;

/// Recorded GitHub REST `GET /repos/{owner}/{repo}/issues/{number}` fixture (issue #918).
fn github_issue_918_json() -> serde_json::Value {
    json!({
        "number": 918,
        "title": "Triage intake drops milestone on re-admit",
        "body": "Steps to reproduce...\n\nMilestone changes are not reconciled.",
        "labels": [
            { "name": "bug" },
            { "name": "m0" }
        ],
        "milestone": { "title": "M0" },
        "state": "open",
        "user": { "login": "octocat" },
        "updated_at": "2026-12-01T00:00:00Z"
    })
}

fn snapshot_918() -> GithubIssueSnapshot {
    GithubIssueSnapshot::from_json(&github_issue_918_json()).expect("fixture parses")
}

// ---------------------------------------------------------------- (1) from_json

#[test]
fn from_json_accepts_github_rest_shape() {
    let snap = snapshot_918();
    assert_eq!(snap.number, 918);
    assert_eq!(snap.title, "Triage intake drops milestone on re-admit");
    assert_eq!(
        snap.body,
        "Steps to reproduce...\n\nMilestone changes are not reconciled."
    );
    assert_eq!(snap.labels, vec!["bug".to_string(), "m0".to_string()]);
    assert_eq!(snap.milestone, Some("M0".to_string()));
    assert_eq!(snap.state, "open");
    assert_eq!(snap.author, "octocat");
    assert_eq!(snap.updated_at, "2026-12-01T00:00:00Z");
}

#[test]
fn from_json_accepts_null_body_and_null_milestone() {
    let value = json!({
        "number": 5,
        "title": "No body",
        "body": null,
        "labels": [],
        "milestone": null,
        "state": "open",
        "user": { "login": "someone" },
        "updated_at": "2026-12-02T00:00:00Z"
    });
    let snap = GithubIssueSnapshot::from_json(&value).expect("null body parses");
    assert_eq!(snap.body, "");
    assert_eq!(snap.milestone, None);
    assert_eq!(snap.number, 5);
}

#[test]
fn from_json_accepts_string_labels() {
    let value = json!({
        "number": 7,
        "title": "t",
        "body": "b",
        "labels": ["bug", "m0"],
        "milestone": { "title": "M1" },
        "state": "open",
        "user": { "login": "x" },
        "updated_at": "2026-12-02T00:00:00Z"
    });
    let snap = GithubIssueSnapshot::from_json(&value).expect("string labels parse");
    assert_eq!(snap.labels, vec!["bug".to_string(), "m0".to_string()]);
    assert_eq!(snap.milestone, Some("M1".to_string()));
}

// ------------------------------------------------- (2) admit_issue idempotency

#[test]
fn admit_issue_admitted_with_int_id_and_persisted_atomically() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    let outcome = IntakeStore::admit_issue(root, &snapshot_918(), Some("wake-1")).unwrap();
    assert_eq!(
        outcome,
        IntakeOutcome::Admitted {
            intake_id: "INT-918".to_string()
        }
    );

    let record_path = root
        .join(".vwl")
        .join("ledger")
        .join("intake")
        .join("INT-918.yaml");
    assert!(
        record_path.exists(),
        "intake record must persist under .vwl/ledger/intake"
    );
    let raw = fs::read_to_string(&record_path).unwrap();
    assert!(raw.contains("INT-918"));
    assert!(raw.contains("918"));
    assert!(raw.contains("wake-1"), "wake id recorded");

    let events_path = root
        .join(".vwl")
        .join("ledger")
        .join("intake")
        .join("events.jsonl");
    assert!(events_path.exists(), "events.jsonl appended");
    let events = fs::read_to_string(&events_path).unwrap();
    assert!(
        events.contains("admitted"),
        "admitted event appended: {events}"
    );
    assert!(events.contains("INT-918"));

    // No leftover temp files from atomic write.
    let dir_entries: Vec<_> = fs::read_dir(record_path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        dir_entries.iter().all(|n| !n.contains("writing")),
        "no temp files left behind: {dir_entries:?}"
    );
}

#[test]
fn admit_issue_is_idempotent_by_issue_number_identical_digest() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let snap = snapshot_918();

    let first = IntakeStore::admit_issue(root, &snap, None).unwrap();
    assert!(matches!(first, IntakeOutcome::Admitted { .. }));

    let second = IntakeStore::admit_issue(root, &snap, None).unwrap();
    assert_eq!(
        second,
        IntakeOutcome::Duplicate {
            of: "INT-918".to_string()
        }
    );

    // creates nothing: still exactly one intake record for this issue
    let intake_dir = root.join(".vwl").join("ledger").join("intake");
    let count = fs::read_dir(&intake_dir)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .and_then(|x| x.to_str())
                == Some("yaml")
        })
        .count();
    assert_eq!(count, 1);

    // no extra `admitted` events
    let events = fs::read_to_string(intake_dir.join("events.jsonl")).unwrap();
    assert_eq!(events.matches("\"event\":\"admitted\"").count(), 1);
}

#[test]
fn admit_issue_appends_updated_event_on_changed_title_or_body_without_second_intake() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let snap = snapshot_918();

    IntakeStore::admit_issue(root, &snap, None).unwrap();

    let mut changed = snap.clone();
    changed.body = "REWRITTEN BODY with new reproduction steps".to_string();
    let outcome = IntakeStore::admit_issue(root, &changed, None).unwrap();
    assert_ne!(
        outcome,
        IntakeOutcome::Duplicate {
            of: "INT-918".to_string()
        },
        "changed body is not a duplicate"
    );

    let intake_dir = root.join(".vwl").join("ledger").join("intake");
    let count = fs::read_dir(&intake_dir)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .and_then(|x| x.to_str())
                == Some("yaml")
        })
        .count();
    assert_eq!(count, 1, "no second intake created");

    let events = fs::read_to_string(intake_dir.join("events.jsonl")).unwrap();
    assert!(
        events.contains("\"event\":\"updated\""),
        "updated event appended: {events}"
    );

    // stored snapshot digest reflects new content; body updated
    let raw = fs::read_to_string(intake_dir.join("INT-918.yaml")).unwrap();
    assert!(
        raw.contains("REWRITTEN BODY"),
        "stored snapshot updated: {raw}"
    );

    // and now identical re-admit is a Duplicate again
    let again = IntakeStore::admit_issue(root, &changed, None).unwrap();
    assert_eq!(
        again,
        IntakeOutcome::Duplicate {
            of: "INT-918".to_string()
        }
    );
}

#[test]
fn admit_issue_skips_closed() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut snap = snapshot_918();
    snap.state = "closed".to_string();

    let outcome = IntakeStore::admit_issue(root, &snap, None).unwrap();
    assert_eq!(outcome, IntakeOutcome::SkippedClosed);
    assert!(!root
        .join(".vwl")
        .join("ledger")
        .join("intake")
        .join("INT-918.yaml")
        .exists());
}

#[test]
fn admit_issue_skips_self_projection_marker_in_body() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut snap = snapshot_918();
    snap.body = format!("{}\n<!-- vwl:projection -->\nprojected by vwl", snap.body);

    let outcome = IntakeStore::admit_issue(root, &snap, None).unwrap();
    assert_eq!(outcome, IntakeOutcome::SkippedSelfProjection);
    assert!(!root
        .join(".vwl")
        .join("ledger")
        .join("intake")
        .join("INT-918.yaml")
        .exists());
}

#[test]
fn admit_issue_skips_self_projection_label() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut snap = snapshot_918();
    snap.labels.push("vwl:projection".to_string());

    let outcome = IntakeStore::admit_issue(root, &snap, None).unwrap();
    assert_eq!(outcome, IntakeOutcome::SkippedSelfProjection);
    assert!(!root
        .join(".vwl")
        .join("ledger")
        .join("intake")
        .join("INT-918.yaml")
        .exists());
}

// --------------------------------------- (3) milestone/issue reconciliation

#[test]
fn lineage_from_intake_and_links_drives_issue_and_milestone_scope() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    IntakeStore::admit_issue(root, &snapshot_918(), None).unwrap();
    IntakeStore::link_task(root, "INT-918", "TASK-1").unwrap();

    let lineage: Lineage = IntakeStore::lineage(root, "P1").unwrap();
    assert_eq!(lineage.task_issue.get("TASK-1"), Some(&918));
    assert_eq!(lineage.issue_milestone.get(&918), Some(&"M0".to_string()));
    assert_eq!(lineage.task_project, "P1");

    assert!(admits(&ScopeSelector::Issue(918), "TASK-1", &lineage));
    assert!(admits(
        &ScopeSelector::Milestone("M0".to_string()),
        "TASK-1",
        &lineage
    ));
    assert!(!admits(&ScopeSelector::Issue(918), "UNRELATED", &lineage));
    assert!(!admits(
        &ScopeSelector::Milestone("M1".to_string()),
        "TASK-1",
        &lineage
    ));
    assert!(admits(
        &ScopeSelector::Project("P1".to_string()),
        "TASK-1",
        &lineage
    ));
}

#[test]
fn milestone_change_on_readmit_is_visible_on_next_lineage_and_admit_claim() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut snap = snapshot_918(); // milestone M0

    IntakeStore::admit_issue(root, &snap, None).unwrap();
    IntakeStore::link_task(root, "INT-918", "TASK-1").unwrap();

    // open an active M1 scope; nothing admits yet (issue is in M0)
    let scope_store = ScopeStore::new(root);
    scope_store
        .start(&ScopeSelector::Milestone("M1".to_string()), "test")
        .unwrap();

    let before = IntakeStore::lineage(root, "P1").unwrap();
    assert!(!admits(
        &ScopeSelector::Milestone("M1".to_string()),
        "TASK-1",
        &before
    ));
    assert!(ScopeStore::admit_claim(root, "TASK-1", &before, NOW).is_err());

    // re-admit same issue with a milestone change
    snap.milestone = Some("M1".to_string());
    IntakeStore::admit_issue(root, &snap, None).unwrap();

    let after = IntakeStore::lineage(root, "P1").unwrap();
    assert_eq!(after.issue_milestone.get(&918), Some(&"M1".to_string()));
    assert!(admits(
        &ScopeSelector::Milestone("M1".to_string()),
        "TASK-1",
        &after
    ));

    let admitted = ScopeStore::admit_claim(root, "TASK-1", &after, NOW).unwrap();
    assert_eq!(admitted.scope_key, "milestone:M1");
}

#[test]
fn text_or_labels_mentioning_issue_number_never_create_membership() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    // issue whose body/title/labels mention "#918"
    let mut noise = snapshot_918();
    noise.number = 4242;
    noise.title = "see #918 for context".to_string();
    noise.body = "related to #918, mentions issue 918 in text".to_string();
    noise.labels = vec!["scope:#918".to_string(), "vwl-milestone".to_string()];
    noise.milestone = None;
    IntakeStore::admit_issue(root, &noise, None).unwrap();

    // a task whose id mentions #918 in text
    let lineage = IntakeStore::lineage(root, "P1").unwrap();
    assert!(!admits(&ScopeSelector::Issue(918), "TASK-#918", &lineage));
    assert!(!admits(&ScopeSelector::Issue(918), "918", &lineage));
    assert!(!admits(&ScopeSelector::Issue(918), "see #918", &lineage));
    assert!(!admits(
        &ScopeSelector::Milestone("M0".to_string()),
        "TASK-#918",
        &lineage
    ));

    // no lineage links => no membership at all for issue 918
    assert!(lineage.task_issue.is_empty());
}

#[test]
fn link_descendant_records_parent_child_lineage() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    IntakeStore::admit_issue(root, &snapshot_918(), None).unwrap();
    IntakeStore::link_task(root, "INT-918", "PARENT").unwrap();
    IntakeStore::link_descendant(root, "PARENT", "CHILD").unwrap();

    let lineage = IntakeStore::lineage(root, "P1").unwrap();
    assert_eq!(
        lineage.descendants.get("PARENT"),
        Some(&vec!["CHILD".to_string()])
    );
    assert!(admits(
        &ScopeSelector::WorkUnit("PARENT".to_string()),
        "CHILD",
        &lineage
    ));
}

// ------------------------------------------------- (4) Triage/Spec slot chain

#[test]
fn triage_slot_id_is_tri_issue() {
    assert_eq!(IntakeStore::triage_slot("INT-918"), "TRI-918");
    assert_eq!(IntakeStore::triage_slot("INT-1"), "TRI-1");
}

#[test]
fn spec_slot_id_is_spec_issue() {
    assert_eq!(IntakeStore::spec_slot("INT-918"), "SPEC-918");
}

#[test]
fn slot_kind_triage_spec_developer_composition_exist() {
    // extend SlotKind without removing existing variants
    let _ = SlotKind::Triage;
    let _ = SlotKind::Spec;
    let _ = SlotKind::Developer;
    let _ = SlotKind::Composition;
    let _ = SlotKind::TriageSlot;
    let _ = SlotKind::SpecSlot;
    let _ = SlotKind::WorkUnit;
    let _ = SlotKind::ValidationSlot;
    let _ = SlotKind::CompositionSlot;
    let _ = SlotKind::RepairSlot;
}

#[test]
fn two_nodes_race_for_triage_slot_exactly_one_wins() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    IntakeStore::admit_issue(root, &snapshot_918(), None).unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let root_a = root.to_path_buf();
    let root_b = root.to_path_buf();
    let bar_a = barrier.clone();
    let bar_b = barrier.clone();

    let ta = thread::spawn(move || {
        bar_a.wait();
        IntakeStore::claim_triage(&root_a, "INT-918", "node-A", Some(600), NOW)
    });
    let tb = thread::spawn(move || {
        bar_b.wait();
        IntakeStore::claim_triage(&root_b, "INT-918", "node-B", Some(600), NOW)
    });

    let ra = ta.join().unwrap();
    let rb = tb.join().unwrap();
    let wins = [&ra, &rb].iter().filter(|r| r.is_ok()).count();
    assert_eq!(wins, 1, "exactly one node wins: {ra:?} / {rb:?}");
    let loser_err = if ra.is_ok() { rb.err() } else { ra.err() }
        .expect("loser has error")
        .to_string();
    assert!(
        loser_err.contains("SLOT_CLAIMED"),
        "loser gets SLOT_CLAIMED: {loser_err}"
    );

    // also sequential: while held by winner, another node cannot claim
    let held = IntakeStore::claim_triage(root, "INT-918", "node-C", Some(600), NOW);
    assert!(held.is_err());
    let msg = held.err().unwrap().to_string();
    assert!(msg.contains("SLOT_CLAIMED"), "SLOT_CLAIMED: {msg}");
}

#[test]
fn stale_fence_rejected_on_triage_submit() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    IntakeStore::admit_issue(root, &snapshot_918(), None).unwrap();

    let claim = IntakeStore::claim_triage(root, "INT-918", "node-A", Some(600), NOW).unwrap();
    let err = IntakeStore::submit_triage(
        root,
        "INT-918",
        "node-A",
        claim.fence + 1, // stale
        TriageRouting::Spec {
            reason: "clear repro".to_string(),
        },
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("STALE_FENCE"), "STALE_FENCE: {err}");

    // node that does not hold the lease cannot submit
    let err = IntakeStore::submit_triage(
        root,
        "INT-918",
        "node-B",
        claim.fence,
        TriageRouting::Spec {
            reason: "not my lease".to_string(),
        },
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("CLAIM_CONFLICT") || err.contains("not") || err.contains("OWNER"),
        "non-holder cannot submit: {err}"
    );

    // correct holder + correct fence works
    IntakeStore::submit_triage(
        root,
        "INT-918",
        "node-A",
        claim.fence,
        TriageRouting::Spec {
            reason: "clear repro".to_string(),
        },
    )
    .unwrap();
}

#[test]
fn spec_slot_not_claimable_before_triage_routes_to_spec() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    IntakeStore::admit_issue(root, &snapshot_918(), None).unwrap();

    // before any triage
    let err = IntakeStore::claim_spec(root, "INT-918", "node-A", Some(600), NOW)
        .unwrap_err()
        .to_string();
    assert!(!err.is_empty());

    // triage claimed but not submitted yet
    let claim = IntakeStore::claim_triage(root, "INT-918", "node-A", Some(600), NOW).unwrap();
    let err = IntakeStore::claim_spec(root, "INT-918", "node-A", Some(600), NOW)
        .unwrap_err()
        .to_string();
    assert!(!err.is_empty());

    // triage routed to NeedsHuman -> chain ends, spec not claimable
    IntakeStore::submit_triage(
        root,
        "INT-918",
        "node-A",
        claim.fence,
        TriageRouting::NeedsHuman {
            why: "ambiguous scope".to_string(),
        },
    )
    .unwrap();
    assert!(IntakeStore::claim_spec(root, "INT-918", "node-A", Some(600), NOW).is_err());
}

#[test]
fn triage_spec_chain_submit_spec_links_tasks_to_issue() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    IntakeStore::admit_issue(root, &snapshot_918(), None).unwrap();

    // Admitted stage
    let st = IntakeStore::status(root, "INT-918").unwrap();
    assert_eq!(st.stage, IntakeStage::Admitted);

    // claim triage -> Triaging
    let tclaim = IntakeStore::claim_triage(root, "INT-918", "node-A", Some(600), NOW).unwrap();
    assert_eq!(tclaim.slot_id, "TRI-918");
    assert_eq!(tclaim.node_id, "node-A");
    assert!(tclaim.fence >= 1);
    let st = IntakeStore::status(root, "INT-918").unwrap();
    assert_eq!(st.stage, IntakeStage::Triaging);

    // submit triage routing to Spec -> Triaged{Spec}
    IntakeStore::submit_triage(
        root,
        "INT-918",
        "node-A",
        tclaim.fence,
        TriageRouting::Spec {
            reason: "reproducible, scoped".to_string(),
        },
    )
    .unwrap();
    let st = IntakeStore::status(root, "INT-918").unwrap();
    assert_eq!(
        st.stage,
        IntakeStage::Triaged {
            routing: TriageRouting::Spec {
                reason: "reproducible, scoped".to_string()
            }
        }
    );

    // claim spec -> Specifying
    let sclaim = IntakeStore::claim_spec(root, "INT-918", "node-B", Some(600), NOW).unwrap();
    assert_eq!(sclaim.slot_id, "SPEC-918");
    let st = IntakeStore::status(root, "INT-918").unwrap();
    assert_eq!(st.stage, IntakeStage::Specifying);

    // submit spec -> Specified{tasks}, tasks linked to issue via link_task
    IntakeStore::submit_spec(
        root,
        "INT-918",
        "node-B",
        sclaim.fence,
        vec!["M0-INTAKE-002".to_string(), "M0-INTAKE-003".to_string()],
    )
    .unwrap();

    let st = IntakeStore::status(root, "INT-918").unwrap();
    assert_eq!(
        st.stage,
        IntakeStage::Specified {
            tasks: vec!["M0-INTAKE-002".to_string(), "M0-INTAKE-003".to_string()]
        }
    );

    let lineage = IntakeStore::lineage(root, "P1").unwrap();
    assert!(admits(
        &ScopeSelector::Issue(918),
        "M0-INTAKE-002",
        &lineage
    ));
    assert!(admits(
        &ScopeSelector::Milestone("M0".to_string()),
        "M0-INTAKE-003",
        &lineage
    ));

    // slots reported
    assert!(st.slots.iter().any(|s| s.slot_id == "TRI-918"));
    assert!(st.slots.iter().any(|s| s.slot_id == "SPEC-918"));

    // spec stale fence rejected
    let err = IntakeStore::submit_spec(root, "INT-918", "node-B", sclaim.fence + 9, vec![])
        .unwrap_err()
        .to_string();
    assert!(err.contains("STALE_FENCE"), "STALE_FENCE: {err}");
}

#[test]
fn direct_developer_marks_developer_derived_provenance_and_creates_no_spec_slot() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let snap = snapshot_918();
    IntakeStore::admit_issue(root, &snap, None).unwrap();

    let claim = IntakeStore::claim_triage(root, "INT-918", "node-A", Some(600), NOW).unwrap();
    IntakeStore::submit_triage(
        root,
        "INT-918",
        "node-A",
        claim.fence,
        TriageRouting::DirectDeveloper {
            reason: "already a precise reproducible bug; raw body is contract".to_string(),
        },
    )
    .unwrap();

    // no spec slot created
    let leases_dir = root.join(".vwl").join("leases");
    if leases_dir.exists() {
        let spec_leases: Vec<_> = fs::read_dir(&leases_dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("SPEC-918")
            })
            .collect();
        assert!(spec_leases.is_empty(), "no spec slot for DirectDeveloper");
    }
    assert!(IntakeStore::claim_spec(root, "INT-918", "node-A", Some(600), NOW).is_err());
    assert!(!root
        .join(".vwl")
        .join("leases")
        .join("SPEC-918.yaml")
        .exists());

    // provenance marker derived_by: developer; raw body is contract; nothing fabricated
    let raw = fs::read_to_string(
        root.join(".vwl")
            .join("ledger")
            .join("intake")
            .join("INT-918.yaml"),
    )
    .unwrap();
    assert!(
        raw.contains("derived_by: developer"),
        "derived_by marker: {raw}"
    );
    assert!(
        raw.contains("Milestone changes are not reconciled."),
        "raw body preserved"
    );
    assert!(!raw.contains("fabricated"), "no fabricated spec");

    let st = IntakeStore::status(root, "INT-918").unwrap();
    assert_eq!(
        st.stage,
        IntakeStage::Triaged {
            routing: TriageRouting::DirectDeveloper {
                reason: "already a precise reproducible bug; raw body is contract".to_string()
            }
        }
    );
    // no SPEC slot entry claimable
    assert!(!st.slots.iter().any(|s| s.slot_id == "SPEC-918"
        && matches!(s.state, vwl_core::intake::IntakeSlotState::Claimed { .. })));
}

#[test]
fn needs_human_and_not_actionable_end_the_chain() {
    for (routing, name) in [
        (
            TriageRouting::NeedsHuman {
                why: "needs product decision".to_string(),
            },
            "NeedsHuman",
        ),
        (
            TriageRouting::NotActionable {
                reason: "duplicate of #900".to_string(),
            },
            "NotActionable",
        ),
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        IntakeStore::admit_issue(root, &snapshot_918(), None).unwrap();

        let claim = IntakeStore::claim_triage(root, "INT-918", "node-A", Some(600), NOW).unwrap();
        IntakeStore::submit_triage(root, "INT-918", "node-A", claim.fence, routing.clone())
            .unwrap();

        // chain ends: no spec slot claimable
        assert!(
            IntakeStore::claim_spec(root, "INT-918", "node-A", Some(600), NOW).is_err(),
            "{name} ends chain; spec not claimable"
        );
        assert!(!root
            .join(".vwl")
            .join("leases")
            .join("SPEC-918.yaml")
            .exists());

        let st = IntakeStore::status(root, "INT-918").unwrap();
        assert_eq!(st.stage, IntakeStage::Triaged { routing }, "{name}");
    }
}

#[test]
fn claims_use_claim_lease_store_with_fencing() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    IntakeStore::admit_issue(root, &snapshot_918(), None).unwrap();

    let claim = IntakeStore::claim_triage(root, "INT-918", "node-A", Some(600), NOW).unwrap();
    let store = ClaimLeaseStore::new(root);
    let lease = store
        .get_lease("TRI-918")
        .unwrap()
        .expect("lease persisted");
    assert_eq!(lease.owner_node_id, "node-A");
    assert_eq!(lease.fencing_token, claim.fence);
    assert_eq!(lease.slot_kind, SlotKind::Triage);
    assert!(lease.is_active(NOW + 1));

    IntakeStore::submit_triage(
        root,
        "INT-918",
        "node-A",
        claim.fence,
        TriageRouting::Spec {
            reason: "ok".to_string(),
        },
    )
    .unwrap();
    // lease released after submission
    let lease = store.get_lease("TRI-918").unwrap().unwrap();
    assert!(lease.released);
}

// --------------------------------------------------------- (1) no network access

#[test]
fn intake_module_source_contains_no_network_access() {
    let src = include_str!("../src/intake.rs");
    // scan only real code, not doc comments mentioning what is forbidden
    let banned = ["reqwest", "TcpStream", "Command::new(\"gh\")"];
    for needle in banned {
        assert!(
            !src.contains(needle),
            "intake.rs must not contain `{needle}` (no network access)"
        );
    }
}

#[test]
fn closed_stage_when_intake_closed() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    IntakeStore::admit_issue(root, &snapshot_918(), None).unwrap();

    let st = IntakeStore::status(root, "INT-918").unwrap();
    assert_eq!(st.stage, IntakeStage::Admitted);

    IntakeStore::close(root, "INT-918").unwrap();
    let st = IntakeStore::status(root, "INT-918").unwrap();
    assert_eq!(st.stage, IntakeStage::Closed);

    // no further slots claimable
    assert!(IntakeStore::claim_triage(root, "INT-918", "node-A", Some(600), NOW).is_err());
}
