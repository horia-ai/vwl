use std::collections::BTreeMap;
use std::fs;
use std::sync::{Arc, Barrier};
use tempfile::tempdir;
use vwl_core::node_autonomy::{
    may_accept_manual, may_claim_autonomously, may_continue_current, AutonomyDenied, AutonomyStore,
    CapacityDenied, CapacityLedger, CapacityPolicy, NodeOpState, Occupancy, PauseMode,
    STOP_SURVIVAL_NOTE,
};

#[derive(Debug, serde::Deserialize)]
struct AuditEventLine {
    seq: u64,
    alias: String,
    action: String,
    autonomy_enabled: bool,
    op_state: NodeOpState,
    occupancy: Occupancy,
}

fn read_audit_log(repo_root: &std::path::Path) -> Vec<AuditEventLine> {
    let path = repo_root.join(".vwl/nodes/autonomy/events.jsonl");
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<AuditEventLine>(line).unwrap())
        .collect()
}

#[test]
fn autonomy_transition_table_and_audit_log_sequences() {
    let temp = tempdir().unwrap();
    let store = AutonomyStore::new(temp.path());

    let initial = store.state("N101").unwrap();
    assert_eq!(initial.op_state, NodeOpState::ManualOnly);
    assert!(!initial.autonomy_enabled);
    assert_eq!(initial.occupancy, Occupancy::Idle);

    let autonomous = store.set_autonomy("N101", true).unwrap();
    assert_eq!(autonomous.op_state, NodeOpState::ActiveAutonomous);
    assert!(autonomous.autonomy_enabled);

    let paused_drain = store.pause("N101", PauseMode::Drain).unwrap();
    assert_eq!(paused_drain.op_state, NodeOpState::PausedDrain);
    assert!(paused_drain.autonomy_enabled);

    let paused_drain_manual = store.set_autonomy("N101", false).unwrap();
    assert_eq!(paused_drain_manual.op_state, NodeOpState::PausedDrain);
    assert!(!paused_drain_manual.autonomy_enabled);

    let manual_only = store.resume("N101").unwrap();
    assert_eq!(manual_only.op_state, NodeOpState::ManualOnly);
    assert!(!manual_only.autonomy_enabled);

    let paused_now = store.pause("N101", PauseMode::Now).unwrap();
    assert_eq!(paused_now.op_state, NodeOpState::PausedNow);
    assert!(!paused_now.autonomy_enabled);

    let paused_now_auto = store.set_autonomy("N101", true).unwrap();
    assert_eq!(paused_now_auto.op_state, NodeOpState::PausedNow);
    assert!(paused_now_auto.autonomy_enabled);

    let claimed = store.set_occupancy("N101", Occupancy::Claimed).unwrap();
    assert_eq!(claimed.op_state, NodeOpState::PausedNow);
    assert_eq!(claimed.occupancy, Occupancy::Claimed);

    let resumed = store.resume("N101").unwrap();
    assert_eq!(resumed.op_state, NodeOpState::ActiveAutonomous);
    assert!(resumed.autonomy_enabled);
    assert_eq!(resumed.occupancy, Occupancy::Claimed);

    let working = store.set_occupancy("N101", Occupancy::Working).unwrap();
    assert_eq!(working.op_state, NodeOpState::ActiveAutonomous);
    assert_eq!(working.occupancy, Occupancy::Working);

    let audit = read_audit_log(temp.path());
    assert_eq!(audit.len(), 9);
    let seqs: Vec<u64> = audit.iter().map(|line| line.seq).collect();
    assert_eq!(seqs, (1..=9).collect::<Vec<_>>());
    assert_eq!(audit.last().unwrap().alias, "N101");
    assert_eq!(audit.last().unwrap().action, "set_occupancy");
    assert!(audit.last().unwrap().autonomy_enabled);
    assert_eq!(
        audit.last().unwrap().op_state,
        NodeOpState::ActiveAutonomous
    );
    assert_eq!(audit.last().unwrap().occupancy, Occupancy::Working);
}

#[test]
fn autonomy_decision_matrix_and_pause_semantics() {
    assert_eq!(
        may_claim_autonomously(NodeOpState::ManualOnly, false),
        Err(AutonomyDenied::ManualOnly)
    );
    assert_eq!(
        may_claim_autonomously(NodeOpState::ManualOnly, true),
        Err(AutonomyDenied::ManualOnly)
    );
    assert_eq!(
        may_claim_autonomously(NodeOpState::ActiveAutonomous, false),
        Err(AutonomyDenied::NoActiveDemand)
    );
    assert_eq!(
        may_claim_autonomously(NodeOpState::ActiveAutonomous, true),
        Ok(())
    );
    assert_eq!(
        may_claim_autonomously(NodeOpState::PausedDrain, false),
        Err(AutonomyDenied::Paused)
    );
    assert_eq!(
        may_claim_autonomously(NodeOpState::PausedDrain, true),
        Err(AutonomyDenied::Paused)
    );
    assert_eq!(
        may_claim_autonomously(NodeOpState::PausedNow, false),
        Err(AutonomyDenied::Paused)
    );
    assert_eq!(
        may_claim_autonomously(NodeOpState::PausedNow, true),
        Err(AutonomyDenied::Paused)
    );

    assert_eq!(
        AutonomyDenied::ManualOnly.to_string(),
        "accepts only authorized manual requests"
    );

    assert!(may_continue_current(NodeOpState::ActiveAutonomous));
    assert!(may_continue_current(NodeOpState::ManualOnly));
    assert!(may_continue_current(NodeOpState::PausedDrain));
    assert!(!may_continue_current(NodeOpState::PausedNow));

    assert!(may_accept_manual(NodeOpState::ActiveAutonomous));
    assert!(may_accept_manual(NodeOpState::ManualOnly));
    assert!(may_accept_manual(NodeOpState::PausedDrain));
    assert!(!may_accept_manual(NodeOpState::PausedNow));
}

#[test]
fn autonomy_and_capacity_persist_across_reopen_and_stop_note_is_stable() {
    let temp = tempdir().unwrap();

    let store = AutonomyStore::new(temp.path());
    store.pause("N101", PauseMode::Now).unwrap();
    store.set_autonomy("N101", true).unwrap();
    store.set_autonomy("N202", true).unwrap();

    let capacity = CapacityLedger::new(temp.path());
    let reservation = capacity
        .reserve("N101", "HOST-A", "developer", "WU-1")
        .unwrap();
    assert_eq!(reservation.slot_id, "WU-1");

    let reopened_store = AutonomyStore::new(temp.path());
    let paused = reopened_store.state("N101").unwrap();
    assert_eq!(paused.op_state, NodeOpState::PausedNow);
    assert!(paused.autonomy_enabled);

    let active = reopened_store.state("N202").unwrap();
    assert_eq!(active.op_state, NodeOpState::ActiveAutonomous);

    let reopened_capacity = CapacityLedger::new(temp.path());
    let reservations = reopened_capacity.list_reservations().unwrap();
    assert_eq!(reservations.len(), 1);
    assert_eq!(reservations[0].slot_id, "WU-1");

    assert_eq!(
        STOP_SURVIVAL_NOTE,
        "Stopping the local VWL process stops this instance's discovery; durable Node/scope configuration is unchanged and a restarted watcher reconciles before resuming"
    );
}

#[test]
fn path_traversal_alias_is_rejected() {
    let temp = tempdir().unwrap();
    let store = AutonomyStore::new(temp.path());

    assert!(store.set_autonomy("../escape", true).is_err());
    assert!(store.state("../escape").is_err());

    let autonomy_dir = temp.path().join(".vwl/nodes/autonomy");
    if autonomy_dir.exists() {
        let yaml_files: Vec<_> = fs::read_dir(&autonomy_dir)
            .unwrap()
            .filter_map(|entry| {
                let path = entry.unwrap().path();
                (path.extension().and_then(|ext| ext.to_str()) == Some("yaml")).then_some(path)
            })
            .collect();
        assert!(yaml_files.is_empty(), "unexpected files: {yaml_files:?}");
    }
}

#[test]
fn capacity_node_host_role_limits_idempotence_and_release() {
    let temp = tempdir().unwrap();
    let ledger = CapacityLedger::new(temp.path());

    let first = ledger
        .reserve("N101", "HOST-A", "developer", "WU-1")
        .unwrap();
    assert_eq!(first.slot_id, "WU-1");

    let second_same_slot = ledger
        .reserve("N101", "HOST-A", "developer", "WU-1")
        .unwrap();
    assert_eq!(second_same_slot, first);
    assert_eq!(ledger.list_reservations().unwrap().len(), 1);

    let node_err = ledger
        .reserve("N101", "HOST-A", "developer", "WU-2")
        .unwrap_err();
    assert!(matches!(
        node_err,
        CapacityDenied::NodeLimit { ref alias, max } if alias == "N101" && max == 1
    ));
    assert!(node_err.to_string().contains("node"));

    ledger.release("WU-1").unwrap();
    let after_release = ledger
        .reserve("N101", "HOST-A", "developer", "WU-2")
        .unwrap();
    assert_eq!(after_release.slot_id, "WU-2");

    let host_ledger = CapacityLedger::new(temp.path());
    host_ledger.release("WU-2").unwrap();
    host_ledger
        .reserve("N101", "HOST-A", "developer", "WU-10")
        .unwrap();
    host_ledger
        .reserve("N102", "HOST-A", "developer", "WU-11")
        .unwrap();
    let host_err = host_ledger
        .reserve("N103", "HOST-A", "developer", "WU-12")
        .unwrap_err();
    assert!(matches!(
        host_err,
        CapacityDenied::HostLimit { ref host_id, max } if host_id == "HOST-A" && max == 2
    ));
    assert!(host_err.to_string().contains("host"));

    let role_policy = CapacityPolicy {
        max_concurrent_per_node: 4,
        max_concurrent_per_host: 4,
        role_capacity: BTreeMap::from([("validator".to_string(), 1usize)]),
    };
    role_policy.save(temp.path()).unwrap();

    let role_ledger = CapacityLedger::new(temp.path());
    role_ledger.release("WU-10").unwrap();
    role_ledger.release("WU-11").unwrap();
    role_ledger
        .reserve("N201", "HOST-B", "validator", "VAL-1")
        .unwrap();
    let role_err = role_ledger
        .reserve("N202", "HOST-C", "validator", "VAL-2")
        .unwrap_err();
    assert!(matches!(
        role_err,
        CapacityDenied::RoleLimit { ref role, max } if role == "validator" && max == 1
    ));
    assert!(role_err.to_string().contains("role"));
}

#[test]
fn concurrent_capacity_reserve_never_exceeds_limit() {
    let temp = tempdir().unwrap();
    let repo_root = temp.path();
    let barrier = Arc::new(Barrier::new(8));
    let mut results = Vec::new();

    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for idx in 0..8 {
            let barrier = Arc::clone(&barrier);
            handles.push(scope.spawn(move || {
                let ledger = CapacityLedger::new(repo_root);
                barrier.wait();
                ledger.reserve("N101", "HOST-A", "developer", &format!("WU-{idx}"))
            }));
        }

        for handle in handles {
            results.push(handle.join().unwrap());
        }
    });

    let successes: Vec<_> = results
        .iter()
        .filter_map(|result| result.as_ref().ok())
        .collect();
    let denials: Vec<_> = results
        .iter()
        .filter_map(|result| result.as_ref().err())
        .collect();
    assert_eq!(successes.len(), 1);
    assert_eq!(denials.len(), 7);
    assert!(denials.iter().all(|denial| matches!(
        denial,
        CapacityDenied::NodeLimit { alias, max } if alias == "N101" && *max == 1
    )));

    let ledger = CapacityLedger::new(repo_root);
    assert_eq!(ledger.list_reservations().unwrap().len(), 1);
}
