use std::fs;
use tempfile::tempdir;
use vwl_core::{
    ClaimLeaseStore, IssueIntakeProof, IssueIntakeProofStore, ObjectKind, OriginType, QueueKind,
    RolePlan, SlotKind, TriageEngine, TriageInput, TriageOutcome, TypedQueueStore,
};

#[test]
fn test_triage_outcomes_grounding_validation_and_typed_queue_routing() {
    let temp = tempdir().unwrap();
    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::write(
        temp.path().join("src/lib.rs"),
        "pub fn ok() -> bool { true }\n",
    )
    .unwrap();

    // 1. All 10 canonical triage outcomes exist and match SCREAMING_SNAKE_CASE
    let all = TriageOutcome::all();
    assert_eq!(all.len(), 10);
    assert!(all.contains(&TriageOutcome::ReadyForSpec));
    assert!(all.contains(&TriageOutcome::NeedsRegressionAnalysis));
    assert!(all.contains(&TriageOutcome::NeedsSecurityAnalysis));
    assert!(all.contains(&TriageOutcome::NeedsHuman));
    assert!(all.contains(&TriageOutcome::Duplicate));
    assert!(all.contains(&TriageOutcome::AlreadyImplemented));
    assert!(all.contains(&TriageOutcome::NotReproducible));
    assert!(all.contains(&TriageOutcome::BlockedByDependency));
    assert!(all.contains(&TriageOutcome::OutOfScope));
    assert!(all.contains(&TriageOutcome::Unknown));

    // 2. Grounded clear bug/feature issue -> READY_FOR_SPEC -> SpecQueue + TriageSlot + RoleWorkLedger
    let lease_store = ClaimLeaseStore::new(temp.path());
    let queue_store = TypedQueueStore::new(temp.path());
    let proof_store = IssueIntakeProofStore::new(temp.path());

    let res = TriageEngine::assess_and_route(
        temp.path(),
        &queue_store,
        &lease_store,
        &proof_store,
        &TriageInput {
            issue_ref: "GH-101".to_string(),
            execution_id: "EX-TRIAGE-1".to_string(),
            triage_node_id: "N201".to_string(),
            title: "Fix off-by-one in parser".to_string(),
            summary: "src/lib.rs returns wrong bound when slice is empty".to_string(),
            referenced_files: vec!["src/lib.rs".to_string()],
            reproducer_command: Some("cargo test".to_string()),
            proposed_outcome: Some(TriageOutcome::ReadyForSpec),
            now: 1_700_000_010,
        },
    )
    .expect("grounded triage succeeds");

    assert_eq!(res.proof.outcome, TriageOutcome::ReadyForSpec);
    assert_eq!(res.routed_queue, Some(QueueKind::SpecQueue));
    assert_eq!(res.role_ledger.role_plan_id, "vwl.triage/v1");
    assert_eq!(
        res.role_ledger.role_plan_digest,
        RolePlan::base_by_id("vwl.triage/v1").unwrap().plan_digest()
    );
    assert_eq!(
        queue_store.list_queue(QueueKind::SpecQueue).unwrap().len(),
        1
    );
    assert!(queue_store
        .list_queue(QueueKind::TriageQueue)
        .unwrap()
        .is_empty());
    assert_eq!(proof_store.list_proofs().unwrap().len(), 1);
    // SlotKind::TriageSlot acquired and released cleanly
    let slot = lease_store.get_lease("triage:GH-101").unwrap().unwrap();
    assert_eq!(slot.slot_kind, SlotKind::TriageSlot);
    assert!(slot.released);

    // 3. Ungrounded classification claiming nonexistent file is blocked!
    let ungrounded = TriageEngine::assess_and_route(
        temp.path(),
        &queue_store,
        &lease_store,
        &proof_store,
        &TriageInput {
            issue_ref: "GH-102".to_string(),
            execution_id: "EX-TRIAGE-2".to_string(),
            triage_node_id: "N201".to_string(),
            title: "Make everything fast enough".to_string(),
            summary: "Fix the nonexistent module".to_string(),
            referenced_files: vec!["src/does_not_exist.rs".to_string()],
            reproducer_command: None,
            proposed_outcome: Some(TriageOutcome::ReadyForSpec),
            now: 1_700_000_020,
        },
    );
    assert!(ungrounded.is_err());

    // 4. Unsupported READY_FOR_SPEC without any files OR reproducer is blocked!
    let unsupported = TriageEngine::assess_and_route(
        temp.path(),
        &queue_store,
        &lease_store,
        &proof_store,
        &TriageInput {
            issue_ref: "GH-103".to_string(),
            execution_id: "EX-TRIAGE-3".to_string(),
            triage_node_id: "N201".to_string(),
            title: "Improve quality".to_string(),
            summary: "Looks off".to_string(),
            referenced_files: vec![],
            reproducer_command: None,
            proposed_outcome: Some(TriageOutcome::ReadyForSpec),
            now: 1_700_000_030,
        },
    );
    assert!(unsupported.is_err());

    // 5. Auto-assessed ambiguous request (proposed_outcome = None, no files/repro) routes to NEEDS_HUMAN -> HumanQueue!
    let ambiguous = TriageEngine::assess_and_route(
        temp.path(),
        &queue_store,
        &lease_store,
        &proof_store,
        &TriageInput {
            issue_ref: "GH-104".to_string(),
            execution_id: "EX-TRIAGE-4".to_string(),
            triage_node_id: "N201".to_string(),
            title: "Unclear product preference".to_string(),
            summary: "Should we change default color scheme?".to_string(),
            referenced_files: vec![],
            reproducer_command: None,
            proposed_outcome: None,
            now: 1_700_000_040,
        },
    )
    .expect("ambiguous routes to HumanQueue");
    assert_eq!(ambiguous.proof.outcome, TriageOutcome::NeedsHuman);
    assert_eq!(ambiguous.routed_queue, Some(QueueKind::HumanQueue));
    assert_eq!(
        queue_store.list_queue(QueueKind::HumanQueue).unwrap().len(),
        1
    );

    // 6. Verify IssueIntakeProof digest & loop guard: WorkUnit cannot re-enter TriageQueue
    assert_eq!(res.proof.compute_digest().len(), 64);
    assert!(IssueIntakeProof::verify_grounding(temp.path(), &res.proof).is_ok());

    let bad_work = vwl_core::TypedQueueItem::new(
        "Q-BAD-LOOP",
        QueueKind::TriageQueue,
        ObjectKind::WorkUnit,
        "wu:WU-999",
        vwl_core::ObjectProvenance::new(
            OriginType::InternalSpec,
            "spec-writer",
            Some("EX-SPEC-1".to_string()),
            Some("EX-SPEC-1".to_string()),
            "corr-1",
            "WU-999",
        )
        .unwrap(),
        "WU-999",
        1_700_000_050,
    )
    .unwrap();
    assert!(queue_store.enqueue(&bad_work).is_err());

    // 7. Inferred outcomes: security keyword, regression keyword, repro-only READY_FOR_SPEC, and empty field rejection
    assert!(TriageEngine::assess_and_route(
        temp.path(),
        &queue_store,
        &lease_store,
        &proof_store,
        &TriageInput {
            issue_ref: "".to_string(),
            execution_id: "EX-1".to_string(),
            triage_node_id: "N201".to_string(),
            title: "t".to_string(),
            summary: "s".to_string(),
            referenced_files: vec![],
            reproducer_command: None,
            proposed_outcome: None,
            now: 1_700_000_060,
        },
    )
    .is_err());
    assert!(TriageEngine::assess_and_route(
        temp.path(),
        &queue_store,
        &lease_store,
        &proof_store,
        &TriageInput {
            issue_ref: "GH-EMPTY-EXEC".to_string(),
            execution_id: "".to_string(),
            triage_node_id: "N201".to_string(),
            title: "t".to_string(),
            summary: "s".to_string(),
            referenced_files: vec![],
            reproducer_command: None,
            proposed_outcome: None,
            now: 1_700_000_061,
        },
    )
    .is_err());

    let sec = TriageEngine::assess_and_route(
        temp.path(),
        &queue_store,
        &lease_store,
        &proof_store,
        &TriageInput {
            issue_ref: "GH-SEC".to_string(),
            execution_id: "EX-TRIAGE-SEC".to_string(),
            triage_node_id: "N201".to_string(),
            title: "Audit token security check".to_string(),
            summary: "Ensure token is scrubbed".to_string(),
            referenced_files: vec!["src/lib.rs".to_string()],
            reproducer_command: None,
            proposed_outcome: None,
            now: 1_700_000_062,
        },
    )
    .unwrap();
    assert_eq!(sec.proof.outcome, TriageOutcome::NeedsSecurityAnalysis);
    assert_eq!(sec.routed_queue, Some(QueueKind::SpecQueue));

    let reg = TriageEngine::assess_and_route(
        temp.path(),
        &queue_store,
        &lease_store,
        &proof_store,
        &TriageInput {
            issue_ref: "GH-REG".to_string(),
            execution_id: "EX-TRIAGE-REG".to_string(),
            triage_node_id: "N201".to_string(),
            title: "Fix regression in parser".to_string(),
            summary: "Test suite failing after update".to_string(),
            referenced_files: vec!["src/lib.rs".to_string()],
            reproducer_command: None,
            proposed_outcome: None,
            now: 1_700_000_063,
        },
    )
    .unwrap();
    assert_eq!(reg.proof.outcome, TriageOutcome::NeedsRegressionAnalysis);
    assert_eq!(reg.routed_queue, Some(QueueKind::RepairQueue));
    let repair_items = queue_store.list_queue(QueueKind::RepairQueue).unwrap();
    assert_eq!(repair_items.len(), 1);
    assert_eq!(repair_items[0].object_kind, ObjectKind::RepairTask);

    let repro_only = TriageEngine::assess_and_route(
        temp.path(),
        &queue_store,
        &lease_store,
        &proof_store,
        &TriageInput {
            issue_ref: "GH-REPRO".to_string(),
            execution_id: "EX-TRIAGE-REPRO".to_string(),
            triage_node_id: "N201".to_string(),
            title: "Command failure repro".to_string(),
            summary: "Fails deterministically on test command".to_string(),
            referenced_files: vec![],
            reproducer_command: Some("cargo test".to_string()),
            proposed_outcome: None,
            now: 1_700_000_064,
        },
    )
    .unwrap();
    assert_eq!(repro_only.proof.outcome, TriageOutcome::ReadyForSpec);
}
