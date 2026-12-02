use tempfile::tempdir;
use vwl_core::{
    ChallengeReportStore, ChallengeSubmission, ChallengerEngine, ChallengerOutcome, DecisionEngine,
    DecisionOutcome, ExecutionIdentity, ExecutionReceipt, Mode, NodeKeypair, Proof, ProofType,
    ReceiptExpectation, RolePlan, ValidatorRole, Verdict,
};

fn chal_identity(exec_id: &str) -> ExecutionIdentity {
    ExecutionIdentity {
        execution_id: exec_id.to_string(),
        parent_execution_id: None,
        node_id: "node-chal-1".to_string(),
        mode: Mode::Validator,
        validator_role: Some(ValidatorRole::Challenger),
        project_id: Some("proj-vwl".to_string()),
        started_at: 1_700_000_000,
        signature: "sig-chal".to_string(),
    }
}

fn issue_chal_receipt(
    kp: &NodeKeypair,
    exec_id: &str,
    cand: &str,
    exit_code: i32,
) -> ExecutionReceipt {
    ExecutionReceipt::issue(
        kp,
        exec_id,
        "node-chal-1",
        "B4-CHAL-001",
        "challenger",
        "sbx-chal-1",
        "cargo test --test subtle_overflow",
        "base-1",
        cand,
        "tree-1",
        exit_code,
        b"counterexample output",
        1,
        1_700_000_050,
    )
    .unwrap()
}

#[test]
fn test_challenger_loop_grounded_falsification_cleared_and_fabricated_rejection() {
    let temp = tempdir().unwrap();
    let kp = NodeKeypair::generate();
    let store = ChallengeReportStore::new(temp.path());
    let proofs = vec![Proof::new(
        "cand-subtle",
        ProofType::Work,
        Verdict::Pass,
        "cargo test",
        Some("primary ok".to_string()),
    )
    .unwrap()];

    // 1. Primary passed, but Challenger produces grounded failing ExecutionReceipt exposing subtle bug!
    let repro = issue_chal_receipt(&kp, "EX-CHAL-1", "cand-subtle", 101);
    let exp = ReceiptExpectation {
        execution_id: "EX-CHAL-1".to_string(),
        node_id: "node-chal-1".to_string(),
        work_unit_id: "B4-CHAL-001".to_string(),
        expected_role: Some("challenger".to_string()),
        expected_sandbox_id: Some("sbx-chal-1".to_string()),
        expected_base_commit: Some("base-1".to_string()),
        expected_candidate_commit: "cand-subtle".to_string(),
        expected_tree_digest: Some("tree-1".to_string()),
        min_ordering_seq: Some(1),
        expected_signer_pubkey: Some(kp.public_key_hex()),
    };

    let falsified = ChallengerEngine::evaluate(
        temp.path(),
        &store,
        &ChallengeSubmission {
            candidate_commit: "cand-subtle".to_string(),
            work_unit_id: "B4-CHAL-001".to_string(),
            primary_validator_execution_id: "EX-VAL-PRIMARY".to_string(),
            challenger_execution: chal_identity("EX-CHAL-1"),
            objection_claim: true,
            failing_gate: Some("overflow-probe".to_string()),
            reproducer_receipt: Some(repro),
            reproducer_reason: Some("u64 arithmetic panics on boundary u64::MAX".to_string()),
            counterexample_notes: "Constructed boundary input u64::MAX; test panicked cleanly"
                .to_string(),
            round: 1,
            max_rounds: 2,
            now: 1_700_000_100,
        },
        Some(&exp),
    )
    .expect("grounded falsification recorded");

    assert_eq!(
        falsified.outcome,
        ChallengerOutcome::FalsifiedBlockedForRepair
    );
    assert!(falsified.challenge.is_some());
    assert_eq!(falsified.role_ledger.role_plan_id, "vwl.challenger/v1");
    assert_eq!(
        falsified.role_ledger.role_plan_digest,
        RolePlan::base_by_id("vwl.challenger/v1")
            .unwrap()
            .plan_digest()
    );

    // DecisionEngine blocks Confirmed when Challenger falsifies candidate!
    let dec_blocked = DecisionEngine::evaluate_with_challenger(
        "cand-subtle",
        &proofs,
        &[ProofType::Work],
        &falsified,
    );
    assert_eq!(dec_blocked.outcome, DecisionOutcome::Rejected);

    // 2. Fabricated Challenger objection WITHOUT receipt must fail grounding check!
    let fabricated_no_rcpt = ChallengerEngine::evaluate(
        temp.path(),
        &store,
        &ChallengeSubmission {
            candidate_commit: "cand-subtle".to_string(),
            work_unit_id: "B4-CHAL-001".to_string(),
            primary_validator_execution_id: "EX-VAL-PRIMARY".to_string(),
            challenger_execution: chal_identity("EX-CHAL-2"),
            objection_claim: true,
            failing_gate: Some("vibes".to_string()),
            reproducer_receipt: None,
            reproducer_reason: Some("looks buggy".to_string()),
            counterexample_notes: "no proof".to_string(),
            round: 1,
            max_rounds: 2,
            now: 1_700_000_101,
        },
        None,
    );
    assert!(fabricated_no_rcpt.is_err());

    // 3. Fabricated Challenger objection citing a PASSING receipt (exit_code = 0) is rejected!
    let passing_rcpt = issue_chal_receipt(&kp, "EX-CHAL-3", "cand-subtle", 0);
    assert!(ChallengerEngine::evaluate(
        temp.path(),
        &store,
        &ChallengeSubmission {
            candidate_commit: "cand-subtle".to_string(),
            work_unit_id: "B4-CHAL-001".to_string(),
            primary_validator_execution_id: "EX-VAL-PRIMARY".to_string(),
            challenger_execution: chal_identity("EX-CHAL-3"),
            objection_claim: true,
            failing_gate: Some("gate".to_string()),
            reproducer_receipt: Some(passing_rcpt),
            reproducer_reason: Some("false alarm".to_string()),
            counterexample_notes: "tried".to_string(),
            round: 1,
            max_rounds: 2,
            now: 1_700_000_102,
        },
        None,
    )
    .is_err());

    // 4. Non-independent Challenger (sharing primary execution_id or wrong role) is rejected!
    assert!(ChallengerEngine::evaluate(
        temp.path(),
        &store,
        &ChallengeSubmission {
            candidate_commit: "cand-subtle".to_string(),
            work_unit_id: "B4-CHAL-001".to_string(),
            primary_validator_execution_id: "EX-CHAL-4".to_string(),
            challenger_execution: chal_identity("EX-CHAL-4"),
            objection_claim: false,
            failing_gate: None,
            reproducer_receipt: None,
            reproducer_reason: None,
            counterexample_notes: "attempted self".to_string(),
            round: 1,
            max_rounds: 2,
            now: 1_700_000_103,
        },
        None,
    )
    .is_err());

    // 5. Cleared Challenger allows Confirmed
    let cleared = ChallengerEngine::evaluate(
        temp.path(),
        &store,
        &ChallengeSubmission {
            candidate_commit: "cand-subtle".to_string(),
            work_unit_id: "B4-CHAL-001".to_string(),
            primary_validator_execution_id: "EX-VAL-PRIMARY".to_string(),
            challenger_execution: chal_identity("EX-CHAL-5"),
            objection_claim: false,
            failing_gate: None,
            reproducer_receipt: None,
            reproducer_reason: None,
            counterexample_notes: "Probed boundary inputs and concurrency; no defect reproduced"
                .to_string(),
            round: 1,
            max_rounds: 2,
            now: 1_700_000_104,
        },
        None,
    )
    .expect("cleared challenger");
    assert_eq!(cleared.outcome, ChallengerOutcome::ChallengedCleared);
    assert_eq!(
        DecisionEngine::evaluate_with_challenger(
            "cand-subtle",
            &proofs,
            &[ProofType::Work],
            &cleared
        )
        .outcome,
        DecisionOutcome::Confirmed
    );

    // 6. Exceeding max_rounds triggers bounded EscalatedToHuman (Pending human judgment)
    let repro_r3 = issue_chal_receipt(&kp, "EX-CHAL-6", "cand-subtle", 1);
    let escalated = ChallengerEngine::evaluate(
        temp.path(),
        &store,
        &ChallengeSubmission {
            candidate_commit: "cand-subtle".to_string(),
            work_unit_id: "B4-CHAL-001".to_string(),
            primary_validator_execution_id: "EX-VAL-PRIMARY".to_string(),
            challenger_execution: chal_identity("EX-CHAL-6"),
            objection_claim: true,
            failing_gate: Some("ambiguity".to_string()),
            reproducer_receipt: Some(repro_r3),
            reproducer_reason: Some("Disputed spec behavior across 3 rounds".to_string()),
            counterexample_notes: "Spec conflict requires human tie-break".to_string(),
            round: 3,
            max_rounds: 2,
            now: 1_700_000_105,
        },
        None,
    )
    .expect("bounded escalation");
    assert_eq!(escalated.outcome, ChallengerOutcome::EscalatedToHuman);
    assert_eq!(
        DecisionEngine::evaluate_with_challenger(
            "cand-subtle",
            &proofs,
            &[ProofType::Work],
            &escalated
        )
        .outcome,
        DecisionOutcome::Pending
    );

    assert_eq!(store.list_reports().unwrap().len(), 3);
}
