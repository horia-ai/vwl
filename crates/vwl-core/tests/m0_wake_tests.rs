use std::fs;
use std::path::Path;
use std::sync::{Arc, Barrier};

use tempfile::tempdir;
use vwl_core::claim_lease::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind};
use vwl_core::wake::{
    recheck_in_claim, PendingWake, ScheduleWindow, WakeEvent, WakeOutcome, WakeSource, WakeStore,
};

fn sample_event(source: WakeSource) -> WakeEvent {
    WakeEvent {
        source,
        source_id: "github:horia-ai/vwl".to_string(),
        delivery_id: Some("delivery-001".to_string()),
        subject: Some("issue:918".to_string()),
        payload_digest: "sha256:payload-001".to_string(),
        authenticated: true,
        received_at: 1_700_000_000,
        origin_actor: None,
    }
}

fn count_event_files(repo_root: &Path) -> usize {
    let dir = repo_root.join(".vwl/wake/events");
    if !dir.exists() {
        return 0;
    }
    fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "yaml"))
        .count()
}

fn pending_ids(pending: &[PendingWake]) -> Vec<String> {
    let mut ids: Vec<String> = pending.iter().map(|wake| wake.wake_id.clone()).collect();
    ids.sort();
    ids
}

#[test]
fn duplicate_delivery_same_delivery_id_returns_duplicate() {
    let dir = tempdir().unwrap();
    let projection_actors: Vec<String> = Vec::new();
    let event = sample_event(WakeSource::Webhook);

    let first = WakeStore::record(dir.path(), &event, &projection_actors).unwrap();
    let wake_id = match first {
        WakeOutcome::Accepted { wake_id } => wake_id,
        other => panic!("expected Accepted, got {other:?}"),
    };

    let second = WakeStore::record(dir.path(), &event, &projection_actors).unwrap();
    assert_eq!(
        second,
        WakeOutcome::Duplicate {
            of: wake_id.clone()
        }
    );
    assert_eq!(count_event_files(dir.path()), 1);

    let pending = WakeStore::pending(dir.path()).unwrap();
    assert_eq!(pending_ids(&pending), vec![wake_id]);
}

#[test]
fn same_payload_from_poll_twice_returns_duplicate() {
    let dir = tempdir().unwrap();
    let projection_actors: Vec<String> = Vec::new();

    let event = WakeEvent {
        source: WakeSource::Poll,
        source_id: "poller:github-issues".to_string(),
        delivery_id: None,
        subject: Some("issue:918".to_string()),
        payload_digest: "sha256:poll-payload".to_string(),
        authenticated: false,
        received_at: 1_700_000_001,
        origin_actor: None,
    };

    let first = WakeStore::record(dir.path(), &event, &projection_actors).unwrap();
    let wake_id = match first {
        WakeOutcome::Accepted { wake_id } => wake_id,
        other => panic!("expected Accepted, got {other:?}"),
    };

    let second = WakeStore::record(dir.path(), &event, &projection_actors).unwrap();
    assert_eq!(second, WakeOutcome::Duplicate { of: wake_id });
    assert_eq!(count_event_files(dir.path()), 1);
}

#[test]
fn self_projection_is_suppressed_logged_and_creates_no_pending_wake() {
    let dir = tempdir().unwrap();
    let projection_actors = vec!["vwl-bot".to_string(), "node:N101".to_string()];

    let event = WakeEvent {
        source: WakeSource::Webhook,
        source_id: "github:webhook".to_string(),
        delivery_id: Some("delivery-self".to_string()),
        subject: Some("issue:918".to_string()),
        payload_digest: "sha256:self-loop".to_string(),
        authenticated: true,
        received_at: 1_700_000_010,
        origin_actor: Some("vwl-bot".to_string()),
    };

    let outcome = WakeStore::record(dir.path(), &event, &projection_actors).unwrap();
    assert_eq!(outcome, WakeOutcome::SuppressedSelfProjection);
    assert_eq!(count_event_files(dir.path()), 0);
    assert!(WakeStore::pending(dir.path()).unwrap().is_empty());

    let suppressed = fs::read_to_string(dir.path().join(".vwl/wake/suppressed.jsonl")).unwrap();
    assert!(
        suppressed.contains("SUPPRESSED_SELF_PROJECTION"),
        "{suppressed}"
    );
    assert!(suppressed.contains("vwl-bot"), "{suppressed}");
    assert!(suppressed.contains("payload_digest"), "{suppressed}");
}

#[test]
fn unauthenticated_webhook_is_rejected_but_schedule_is_accepted_without_auth() {
    let dir = tempdir().unwrap();
    let projection_actors: Vec<String> = Vec::new();

    let webhook = WakeEvent {
        source: WakeSource::Webhook,
        source_id: "github:webhook".to_string(),
        delivery_id: Some("delivery-unauth".to_string()),
        subject: Some("issue:918".to_string()),
        payload_digest: "sha256:unauth".to_string(),
        authenticated: false,
        received_at: 1_700_000_020,
        origin_actor: Some("alice".to_string()),
    };
    assert_eq!(
        WakeStore::record(dir.path(), &webhook, &projection_actors).unwrap(),
        WakeOutcome::RejectedUnauthenticated
    );

    let schedule = WakeEvent {
        source: WakeSource::Schedule,
        source_id: "schedule:nightly".to_string(),
        delivery_id: None,
        subject: Some("scope:M0".to_string()),
        payload_digest: "sha256:schedule".to_string(),
        authenticated: false,
        received_at: 1_700_000_021,
        origin_actor: None,
    };
    let accepted = WakeStore::record(dir.path(), &schedule, &projection_actors).unwrap();
    assert!(matches!(accepted, WakeOutcome::Accepted { .. }));
    assert_eq!(count_event_files(dir.path()), 1);
    assert_eq!(WakeStore::pending(dir.path()).unwrap().len(), 1);
}

#[test]
fn eight_thread_race_has_exactly_one_accepted() {
    let dir = tempdir().unwrap();
    let repo_root = dir.path();
    let projection_actors: Vec<String> = Vec::new();
    let barrier = Arc::new(Barrier::new(8));
    let mut results: Vec<Result<WakeOutcome, String>> = Vec::new();

    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for _ in 0..8 {
            let barrier = Arc::clone(&barrier);
            let projection_actors = &projection_actors;
            handles.push(s.spawn(move || {
                let event = WakeEvent {
                    source: WakeSource::Webhook,
                    source_id: "github:webhook".to_string(),
                    delivery_id: Some("delivery-race".to_string()),
                    subject: Some("issue:918".to_string()),
                    payload_digest: "sha256:race".to_string(),
                    authenticated: true,
                    received_at: 1_700_000_030,
                    origin_actor: Some("alice".to_string()),
                };
                barrier.wait();
                WakeStore::record(repo_root, &event, projection_actors).map_err(|e| e.to_string())
            }));
        }
        for handle in handles {
            results.push(handle.join().unwrap());
        }
    });

    let accepted: Vec<String> = results
        .iter()
        .filter_map(|result| match result {
            Ok(WakeOutcome::Accepted { wake_id }) => Some(wake_id.clone()),
            _ => None,
        })
        .collect();
    let duplicates: Vec<String> = results
        .iter()
        .filter_map(|result| match result {
            Ok(WakeOutcome::Duplicate { of }) => Some(of.clone()),
            _ => None,
        })
        .collect();
    let errors: Vec<&String> = results
        .iter()
        .filter_map(|result| result.as_ref().err())
        .collect();

    assert!(errors.is_empty(), "wake race should not error: {errors:?}");
    assert_eq!(accepted.len(), 1, "expected exactly one accepted wake");
    assert_eq!(duplicates.len(), 7, "expected 7 duplicate outcomes");
    assert!(duplicates.iter().all(|of| of == &accepted[0]));
    assert_eq!(count_event_files(repo_root), 1);
    assert_eq!(
        pending_ids(&WakeStore::pending(repo_root).unwrap()),
        accepted
    );
}

#[test]
fn pending_and_mark_reconciled_are_idempotent() {
    let dir = tempdir().unwrap();
    let projection_actors: Vec<String> = Vec::new();
    let event = sample_event(WakeSource::Schedule);

    let accepted = WakeStore::record(dir.path(), &event, &projection_actors).unwrap();
    let wake_id = match accepted {
        WakeOutcome::Accepted { wake_id } => wake_id,
        other => panic!("expected Accepted, got {other:?}"),
    };

    let pending = WakeStore::pending(dir.path()).unwrap();
    assert_eq!(pending_ids(&pending), vec![wake_id.clone()]);

    WakeStore::mark_reconciled(dir.path(), &wake_id).unwrap();
    WakeStore::mark_reconciled(dir.path(), &wake_id).unwrap();

    assert!(WakeStore::pending(dir.path()).unwrap().is_empty());
    assert_eq!(count_event_files(dir.path()), 1);
}

#[test]
fn schedule_window_contains_table_including_cross_midnight_and_day_filter() {
    let monday_window = ScheduleWindow {
        start_minute_utc: 540,
        end_minute_utc: 600,
        days: vec![0],
    };
    assert!(monday_window.contains(1_704_704_400), "monday 09:00");
    assert!(monday_window.contains(1_704_707_940), "monday 09:59");
    assert!(!monday_window.contains(1_704_708_000), "monday 10:00");
    assert!(!monday_window.contains(1_704_792_600), "tuesday 09:30");

    let friday_night = ScheduleWindow {
        start_minute_utc: 1_380,
        end_minute_utc: 120,
        days: vec![4],
    };
    assert!(!friday_night.contains(1_704_495_540), "friday 22:59");
    assert!(friday_night.contains(1_704_495_600), "friday 23:00");
    assert!(
        friday_night.contains(1_704_506_340),
        "saturday 01:59 via friday window"
    );
    assert!(!friday_night.contains(1_704_506_400), "saturday 02:00");
    assert!(!friday_night.contains(1_704_411_000), "thursday 23:30");
}

#[test]
fn recheck_in_claim_rejects_after_window_closes() {
    let monday_window = ScheduleWindow {
        start_minute_utc: 540,
        end_minute_utc: 600,
        days: vec![0],
    };

    assert!(recheck_in_claim(None, 1_704_706_200).is_ok());
    assert!(recheck_in_claim(Some(&monday_window), 1_704_706_200).is_ok());
    assert_eq!(
        recheck_in_claim(Some(&monday_window), 1_704_708_060),
        Err("SCHEDULE_WINDOW_CLOSED".to_string())
    );
}

#[test]
fn two_nodes_record_same_wake_and_only_one_claims_the_slot() {
    let dir = tempdir().unwrap();
    let repo_root = dir.path();
    let projection_actors: Vec<String> = Vec::new();
    let record_barrier = Arc::new(Barrier::new(2));
    let claim_barrier = Arc::new(Barrier::new(2));
    let lease_store = ClaimLeaseStore::new(repo_root);

    let mut wake_results: Vec<WakeOutcome> = Vec::new();
    let mut lease_results = Vec::new();

    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for idx in 0..2 {
            let record_barrier = Arc::clone(&record_barrier);
            let claim_barrier = Arc::clone(&claim_barrier);
            let projection_actors = &projection_actors;
            let lease_store = &lease_store;
            handles.push(s.spawn(move || {
                let event = WakeEvent {
                    source: WakeSource::Ci,
                    source_id: "ci:buildkite".to_string(),
                    delivery_id: Some("delivery-claim".to_string()),
                    subject: Some("slot:TRIAGE-918".to_string()),
                    payload_digest: "sha256:claim".to_string(),
                    authenticated: true,
                    received_at: 1_700_000_040,
                    origin_actor: Some(format!("watcher-{idx}")),
                };
                record_barrier.wait();
                let wake_result = WakeStore::record(repo_root, &event, projection_actors).unwrap();
                claim_barrier.wait();
                let lease = lease_store
                    .acquire_lease(&ClaimLeaseRequest {
                        slot_id: "TRIAGE-918".to_string(),
                        slot_kind: SlotKind::TriageSlot,
                        owner_node_id: format!("N{}", idx + 1),
                        execution_id: Some(format!("EX-{}", idx + 1)),
                        ttl_secs: Some(60),
                        now: 1_700_000_041,
                    })
                    .map_err(|e| e.to_string());
                (wake_result, lease)
            }));
        }
        for handle in handles {
            let (wake, lease) = handle.join().unwrap();
            wake_results.push(wake);
            lease_results.push(lease);
        }
    });

    assert_eq!(
        wake_results
            .iter()
            .filter(|outcome| matches!(outcome, WakeOutcome::Accepted { .. }))
            .count(),
        1
    );
    assert_eq!(
        wake_results
            .iter()
            .filter(|outcome| matches!(outcome, WakeOutcome::Duplicate { .. }))
            .count(),
        1
    );
    assert_eq!(count_event_files(repo_root), 1);

    let lease_wins = lease_results.iter().filter(|result| result.is_ok()).count();
    let lease_conflicts: Vec<&String> = lease_results
        .iter()
        .filter_map(|result| result.as_ref().err())
        .collect();
    assert_eq!(lease_wins, 1, "exactly one node should acquire the slot");
    assert_eq!(
        lease_conflicts.len(),
        1,
        "the loser must see CLAIM_CONFLICT"
    );
    assert!(
        lease_conflicts[0].contains("CLAIM_CONFLICT"),
        "{}",
        lease_conflicts[0]
    );
}

#[test]
fn only_payload_digest_is_stored_for_wake_events() {
    let dir = tempdir().unwrap();
    let projection_actors: Vec<String> = Vec::new();
    let event = WakeEvent {
        source: WakeSource::Webhook,
        source_id: "github:webhook".to_string(),
        delivery_id: Some("delivery-digest".to_string()),
        subject: Some("issue:999".to_string()),
        payload_digest: "sha256:only-digest".to_string(),
        authenticated: true,
        received_at: 1_700_000_050,
        origin_actor: Some("alice".to_string()),
    };

    let accepted = WakeStore::record(dir.path(), &event, &projection_actors).unwrap();
    let wake_id = match accepted {
        WakeOutcome::Accepted { wake_id } => wake_id,
        other => panic!("expected Accepted, got {other:?}"),
    };

    let yaml = fs::read_to_string(
        dir.path()
            .join(".vwl")
            .join("wake")
            .join("events")
            .join(format!("{wake_id}.yaml")),
    )
    .unwrap();
    assert!(
        yaml.contains("payload_digest: sha256:only-digest"),
        "{yaml}"
    );

    let stored: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
    let root = stored.as_mapping().unwrap();
    assert!(root.contains_key(serde_yaml::Value::String("payload_digest".to_string())));
    assert!(!root.contains_key(serde_yaml::Value::String("payload".to_string())));
    assert!(!root.contains_key(serde_yaml::Value::String("raw_payload".to_string())));
}
