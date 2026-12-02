use tempfile::tempdir;
use vwl_core::{
    ClaimLeaseStore, CompositionCandidate, CompositionEngine, CompositionProofStore,
    CompositionVerdict, DecisionOutcome, QueueKind, SlotKind, TypedQueueStore,
};

#[test]
fn test_composition_engine_parallel_disjoint_stale_base_conflict_and_regression() {
    let temp = tempdir().unwrap();
    let queue_store = TypedQueueStore::new(temp.path());
    let lease_store = ClaimLeaseStore::new(temp.path());
    let comp_store = CompositionProofStore::new(temp.path());

    // 1. Disjoint parallel confirmed candidates at C100 compose cleanly -> Passed
    let c_a = CompositionCandidate {
        work_unit_id: "WU-A".to_string(),
        candidate_commit: "C100-A".to_string(),
        base_commit: "C100".to_string(),
        decision_outcome: DecisionOutcome::Confirmed,
        touched_files: vec!["crates/a.rs".to_string()],
    };
    let c_b = CompositionCandidate {
        work_unit_id: "WU-B".to_string(),
        candidate_commit: "C100-B".to_string(),
        base_commit: "C100".to_string(),
        decision_outcome: DecisionOutcome::Confirmed,
        touched_files: vec!["crates/b.rs".to_string()],
    };

    let res_ok = CompositionEngine::compose_batch(
        None,
        &queue_store,
        &lease_store,
        &comp_store,
        "C100",
        &[c_a.clone(), c_b.clone()],
        true,
        "canon-coordinator",
        1_700_000_010,
    )
    .expect("parallel disjoint compose");
    assert_eq!(res_ok.proof.verdict, CompositionVerdict::Passed);
    assert!(!res_ok.proof.repair_routed);
    assert_eq!(res_ok.proof.candidate_commits, vec!["C100-A", "C100-B"]);
    assert_eq!(comp_store.list_proofs().unwrap().len(), 1);
    let slot = lease_store.get_lease("composition:C100").unwrap().unwrap();
    assert_eq!(slot.slot_kind, SlotKind::CompositionSlot);
    assert!(slot.released);

    // 2. Stale base candidate (base C099 != canonical head C100) -> StaleBase + RepairQueue!
    let mut stale = c_a.clone();
    stale.base_commit = "C099".to_string();
    let res_stale = CompositionEngine::compose_batch(
        None,
        &queue_store,
        &lease_store,
        &comp_store,
        "C100",
        &[stale],
        true,
        "canon-coordinator",
        1_700_000_020,
    )
    .expect("stale base returns CompositionProof");
    assert_eq!(res_stale.proof.verdict, CompositionVerdict::StaleBase);
    assert!(res_stale.proof.repair_routed);
    assert_eq!(
        queue_store
            .list_queue(QueueKind::RepairQueue)
            .unwrap()
            .len(),
        1
    );

    // 3. Conflicting parallel candidates touching shared file -> ConflictDetected + RepairQueue!
    let mut conflict_b = c_b.clone();
    conflict_b.touched_files.push("crates/a.rs".to_string());
    let res_conflict = CompositionEngine::compose_batch(
        None,
        &queue_store,
        &lease_store,
        &comp_store,
        "C100",
        &[c_a.clone(), conflict_b],
        true,
        "canon-coordinator",
        1_700_000_030,
    )
    .expect("conflict returns CompositionProof");
    assert_eq!(
        res_conflict.proof.verdict,
        CompositionVerdict::ConflictDetected
    );
    assert_eq!(res_conflict.proof.conflict_files, vec!["crates/a.rs"]);
    assert!(res_conflict.proof.repair_routed);
    assert_eq!(
        queue_store
            .list_queue(QueueKind::RepairQueue)
            .unwrap()
            .len(),
        2
    );

    // 4. Composed verification regression (gate = false) -> RegressionDetected + RepairQueue!
    let res_reg = CompositionEngine::compose_batch(
        None,
        &queue_store,
        &lease_store,
        &comp_store,
        "C100",
        &[c_a.clone(), c_b],
        false,
        "canon-coordinator",
        1_700_000_040,
    )
    .expect("regression returns CompositionProof");
    assert_eq!(
        res_reg.proof.verdict,
        CompositionVerdict::RegressionDetected
    );
    assert!(res_reg.proof.repair_routed);
    assert_eq!(
        queue_store
            .list_queue(QueueKind::RepairQueue)
            .unwrap()
            .len(),
        3
    );

    // 5. Unconfirmed candidate rejected cleanly before composing.
    let mut unconfirmed = c_a.clone();
    unconfirmed.decision_outcome = DecisionOutcome::Pending;
    assert!(CompositionEngine::compose_batch(
        None,
        &queue_store,
        &lease_store,
        &comp_store,
        "C100",
        &[unconfirmed],
        true,
        "canon-coordinator",
        1_700_000_050,
    )
    .is_err());

    // 6. Single-candidate compose sets composed_head == candidate_commit; empty args rejected
    let single = CompositionEngine::compose_batch(
        None,
        &queue_store,
        &lease_store,
        &comp_store,
        "C100",
        std::slice::from_ref(&c_a),
        true,
        "canon-coordinator",
        1_700_000_060,
    )
    .unwrap();
    assert_eq!(single.proof.composed_head, "C100-A");

    assert!(CompositionEngine::compose_batch(
        None,
        &queue_store,
        &lease_store,
        &comp_store,
        "",
        std::slice::from_ref(&c_a),
        true,
        "canon-coordinator",
        1_700_000_061,
    )
    .is_err());

    // 7. Real Git repo diff-tree conflict detection when touched_files is empty
    let git_dir = tempdir().unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.email", "t@vwl.local"],
        vec!["config", "user.name", "VWL"],
    ] {
        std::process::Command::new("git")
            .args(args)
            .current_dir(git_dir.path())
            .output()
            .unwrap();
    }
    std::fs::write(git_dir.path().join("shared.txt"), "base\n").unwrap();
    std::process::Command::new("git")
        .args(["add", "shared.txt"])
        .current_dir(git_dir.path())
        .output()
        .unwrap();
    std::process::Command::new("git")
        .args(["commit", "-m", "base"])
        .current_dir(git_dir.path())
        .output()
        .unwrap();
    let base_sha = String::from_utf8_lossy(
        &std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(git_dir.path())
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string();

    std::process::Command::new("git")
        .args(["checkout", "-b", "cand-a"])
        .current_dir(git_dir.path())
        .output()
        .unwrap();
    std::fs::write(git_dir.path().join("shared.txt"), "from A\n").unwrap();
    std::process::Command::new("git")
        .args(["commit", "-am", "cand-a"])
        .current_dir(git_dir.path())
        .output()
        .unwrap();
    let sha_a = String::from_utf8_lossy(
        &std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(git_dir.path())
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string();

    std::process::Command::new("git")
        .args(["checkout", "-b", "cand-b", &base_sha])
        .current_dir(git_dir.path())
        .output()
        .unwrap();
    std::fs::write(git_dir.path().join("shared.txt"), "from B\n").unwrap();
    std::process::Command::new("git")
        .args(["commit", "-am", "cand-b"])
        .current_dir(git_dir.path())
        .output()
        .unwrap();
    let sha_b = String::from_utf8_lossy(
        &std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(git_dir.path())
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string();

    let git_conflict = CompositionEngine::compose_batch(
        Some(git_dir.path()),
        &queue_store,
        &lease_store,
        &comp_store,
        &base_sha,
        &[
            CompositionCandidate {
                work_unit_id: "WU-GA".to_string(),
                candidate_commit: sha_a,
                base_commit: base_sha.clone(),
                decision_outcome: DecisionOutcome::Confirmed,
                touched_files: vec![],
            },
            CompositionCandidate {
                work_unit_id: "WU-GB".to_string(),
                candidate_commit: sha_b,
                base_commit: base_sha.clone(),
                decision_outcome: DecisionOutcome::Confirmed,
                touched_files: vec![],
            },
        ],
        true,
        "canon-coordinator",
        1_700_000_070,
    )
    .unwrap();
    assert_eq!(
        git_conflict.proof.verdict,
        CompositionVerdict::ConflictDetected
    );
    assert_eq!(git_conflict.proof.conflict_files, vec!["shared.txt"]);
}
