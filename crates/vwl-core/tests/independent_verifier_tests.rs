use std::fs;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::{
    reconcile_decision, ClaimLease, Decision, DecisionEngine, DecisionOutcome, ExecutionReceipt,
    IndependentVerificationInput, IndependentVerifier, NodeKeypair, Proof, ProofType,
    ReceiptExpectation, RolePlan, RoleStepEntry, RoleWorkLedger, SlotKind, Verdict,
};

fn init_git_repo_with_commit(dir: &std::path::Path) -> String {
    Command::new("git")
        .args(["init"])
        .current_dir(dir)
        .output()
        .expect("git init");
    Command::new("git")
        .args(["config", "user.email", "test@vwl.local"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL Test"])
        .current_dir(dir)
        .output()
        .unwrap();
    fs::write(
        dir.join("lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
    )
    .unwrap();
    Command::new("git")
        .args(["add", "lib.rs"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(dir)
        .output()
        .unwrap();
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn issue_rcpt(
    kp: &NodeKeypair,
    cand: &str,
    cmd: &str,
    exit_code: i32,
    seq: u64,
) -> ExecutionReceipt {
    ExecutionReceipt::issue(
        kp,
        "exec-indep-1",
        "node-dev-1",
        "B3-INDEP-001",
        "developer",
        "sbx-1",
        cmd,
        "base-0",
        cand,
        "tree-digest-ok",
        exit_code,
        b"ok",
        seq,
        1_700_001_000 + seq,
    )
    .unwrap()
}

#[test]
fn test_independent_verifier_golden_cross_test_vectors_and_discrepancy_detection() {
    let temp = tempdir().unwrap();
    let cand_sha = init_git_repo_with_commit(temp.path());
    let kp = NodeKeypair::generate();
    let dev_plan = RolePlan::base_by_id("vwl.developer/v1").unwrap();

    let red = issue_rcpt(&kp, &cand_sha, "cargo test --red", 1, 1);
    let green = issue_rcpt(&kp, &cand_sha, "cargo test --green", 0, 2);
    let precommit = issue_rcpt(&kp, &cand_sha, "vwl verify precommit", 0, 3);
    let valid_receipts = vec![red.clone(), green.clone(), precommit.clone()];

    let exp = ReceiptExpectation {
        execution_id: "exec-indep-1".to_string(),
        node_id: "node-dev-1".to_string(),
        work_unit_id: "B3-INDEP-001".to_string(),
        expected_role: Some("developer".to_string()),
        expected_sandbox_id: Some("sbx-1".to_string()),
        expected_base_commit: Some("base-0".to_string()),
        expected_candidate_commit: cand_sha.clone(),
        expected_tree_digest: Some("tree-digest-ok".to_string()),
        min_ordering_seq: Some(1),
        expected_signer_pubkey: Some(kp.public_key_hex()),
    };

    let valid_ledger = RoleWorkLedger {
        ledger_id: "RWL-INDEP-1".to_string(),
        execution_id: "exec-indep-1".to_string(),
        work_unit_id: "B3-INDEP-001".to_string(),
        candidate_commit: cand_sha.clone(),
        role_plan_id: dev_plan.id.clone(),
        role_plan_digest: dev_plan.plan_digest(),
        docs_only: false,
        step_entries: vec![
            RoleStepEntry {
                step_id: "tdd_red".to_string(),
                receipt_ids: vec![red.receipt_id.clone()],
                artifact_refs: vec![],
            },
            RoleStepEntry {
                step_id: "tdd_green".to_string(),
                receipt_ids: vec![green.receipt_id.clone()],
                artifact_refs: vec![],
            },
            RoleStepEntry {
                step_id: "refactor_precommit".to_string(),
                receipt_ids: vec![precommit.receipt_id.clone()],
                artifact_refs: vec![],
            },
        ],
        waivers: vec![],
        archived_at: None,
    };

    let passing_proofs = vec![Proof::new(
        &cand_sha,
        ProofType::Work,
        Verdict::Pass,
        "cargo test",
        Some("pass".to_string()),
    )
    .unwrap()];

    let valid_lease = ClaimLease {
        slot_id: "B3-INDEP-001".to_string(),
        slot_kind: SlotKind::WorkUnit,
        owner_node_id: "node-dev-1".to_string(),
        execution_id: Some("exec-indep-1".to_string()),
        fencing_token: 5,
        acquired_at: 1_700_000_000,
        expires_at: Some(1_700_005_000),
        released: false,
    };

    // Vector 1: Valid confirmation -> Confirmed + parity == true
    let engine_ok = DecisionEngine::evaluate_with_role_ledger(
        &cand_sha,
        &passing_proofs,
        &[ProofType::Work],
        &dev_plan,
        &valid_ledger,
        &valid_receipts,
        &exp,
        1_700_001_100,
    );
    let indep_ok = IndependentVerifier::recompute(&IndependentVerificationInput {
        repo_root: Some(temp.path()),
        candidate_commit: &cand_sha,
        proofs: &passing_proofs,
        required_proof_types: &[ProofType::Work],
        role_plan: Some(&dev_plan),
        role_ledger: Some(&valid_ledger),
        receipts: &valid_receipts,
        receipt_expectation: Some(&exp),
        claim_lease: Some(&valid_lease),
        expected_fence: Some(5),
        now: 1_700_001_100,
    });
    assert_eq!(indep_ok.outcome, DecisionOutcome::Confirmed);
    assert_eq!(indep_ok.git_tree_digest.as_ref().map(String::len), Some(64));
    assert_eq!(indep_ok.checked_receipt_count, 3);
    assert!(reconcile_decision(&engine_ok, &indep_ok).parity);

    // Vector 2: Result failure (failing tdd_green receipt) -> Rejected + parity == true
    let fail_green = issue_rcpt(&kp, &cand_sha, "cargo test --green", 101, 2);
    let mut fail_ledger = valid_ledger.clone();
    fail_ledger.step_entries[1].receipt_ids = vec![fail_green.receipt_id.clone()];
    let fail_receipts = vec![red.clone(), fail_green, precommit.clone()];
    let engine_fail = DecisionEngine::evaluate_with_role_ledger(
        &cand_sha,
        &passing_proofs,
        &[ProofType::Work],
        &dev_plan,
        &fail_ledger,
        &fail_receipts,
        &exp,
        1_700_001_100,
    );
    let indep_fail = IndependentVerifier::recompute(&IndependentVerificationInput {
        repo_root: Some(temp.path()),
        candidate_commit: &cand_sha,
        proofs: &passing_proofs,
        required_proof_types: &[ProofType::Work],
        role_plan: Some(&dev_plan),
        role_ledger: Some(&fail_ledger),
        receipts: &fail_receipts,
        receipt_expectation: Some(&exp),
        claim_lease: Some(&valid_lease),
        expected_fence: Some(5),
        now: 1_700_001_100,
    });
    assert_eq!(indep_fail.outcome, DecisionOutcome::Rejected);
    assert!(reconcile_decision(&engine_fail, &indep_fail).parity);

    // Vector 3: Missing receipt (incomplete RoleWorkLedger) -> Pending + parity == true
    let mut missing_ledger = valid_ledger.clone();
    missing_ledger.step_entries.pop();
    let engine_missing = DecisionEngine::evaluate_with_role_ledger(
        &cand_sha,
        &passing_proofs,
        &[ProofType::Work],
        &dev_plan,
        &missing_ledger,
        &valid_receipts,
        &exp,
        1_700_001_100,
    );
    let indep_missing = IndependentVerifier::recompute(&IndependentVerificationInput {
        repo_root: Some(temp.path()),
        candidate_commit: &cand_sha,
        proofs: &passing_proofs,
        required_proof_types: &[ProofType::Work],
        role_plan: Some(&dev_plan),
        role_ledger: Some(&missing_ledger),
        receipts: &valid_receipts,
        receipt_expectation: Some(&exp),
        claim_lease: Some(&valid_lease),
        expected_fence: Some(5),
        now: 1_700_001_100,
    });
    assert_eq!(indep_missing.outcome, DecisionOutcome::Pending);
    assert!(reconcile_decision(&engine_missing, &indep_missing).parity);

    // Vector 4: Tampered receipt digest -> Rejected + parity == true
    let mut tampered = precommit.clone();
    tampered.receipt_digest = "0".repeat(64);
    let tampered_receipts = vec![red, green, tampered];
    let engine_tampered = DecisionEngine::evaluate_with_role_ledger(
        &cand_sha,
        &passing_proofs,
        &[ProofType::Work],
        &dev_plan,
        &valid_ledger,
        &tampered_receipts,
        &exp,
        1_700_001_100,
    );
    let indep_tampered = IndependentVerifier::recompute(&IndependentVerificationInput {
        repo_root: Some(temp.path()),
        candidate_commit: &cand_sha,
        proofs: &passing_proofs,
        required_proof_types: &[ProofType::Work],
        role_plan: Some(&dev_plan),
        role_ledger: Some(&valid_ledger),
        receipts: &tampered_receipts,
        receipt_expectation: Some(&exp),
        claim_lease: Some(&valid_lease),
        expected_fence: Some(5),
        now: 1_700_001_100,
    });
    assert_eq!(indep_tampered.outcome, DecisionOutcome::Rejected);
    assert!(reconcile_decision(&engine_tampered, &indep_tampered).parity);

    // Vector 5: Stale ClaimLease fence -> IndependentVerifier rejects even if engine confirmed!
    let mut stale_lease = valid_lease.clone();
    stale_lease.fencing_token = 2;
    let indep_stale_fence = IndependentVerifier::recompute(&IndependentVerificationInput {
        repo_root: Some(temp.path()),
        candidate_commit: &cand_sha,
        proofs: &passing_proofs,
        required_proof_types: &[ProofType::Work],
        role_plan: Some(&dev_plan),
        role_ledger: Some(&valid_ledger),
        receipts: &valid_receipts,
        receipt_expectation: Some(&exp),
        claim_lease: Some(&stale_lease),
        expected_fence: Some(5),
        now: 1_700_001_100,
    });
    assert_eq!(indep_stale_fence.outcome, DecisionOutcome::Rejected);

    // Vector 6: Intentionally injected Decision discrepancy detected by reconcile_decision.
    let spoofed_engine = Decision {
        subject: cand_sha.clone(),
        outcome: DecisionOutcome::Confirmed,
        reason: "Injected buggy confirmation".to_string(),
    };
    let rec = reconcile_decision(&spoofed_engine, &indep_stale_fence);
    assert!(!rec.parity);
    assert!(rec.discrepancy_reason.is_some());
}

#[test]
fn test_independent_verifier_docs_only_waivers_red_exit_zero_and_binding_checks() {
    let temp = tempdir().unwrap();
    let cand_sha = init_git_repo_with_commit(temp.path());
    let kp = NodeKeypair::generate();
    let dev_plan = RolePlan::base_by_id("vwl.developer/v1").unwrap();

    let red_pass_bad = issue_rcpt(&kp, &cand_sha, "cargo test --red", 0, 1);
    let green_ok = issue_rcpt(&kp, &cand_sha, "cargo test --green", 0, 2);
    let precommit_ok = issue_rcpt(&kp, &cand_sha, "vwl verify precommit", 0, 3);
    let exp = ReceiptExpectation {
        execution_id: "exec-indep-1".to_string(),
        node_id: "node-dev-1".to_string(),
        work_unit_id: "B3-INDEP-001".to_string(),
        expected_role: Some("developer".to_string()),
        expected_sandbox_id: Some("sbx-1".to_string()),
        expected_base_commit: Some("base-0".to_string()),
        expected_candidate_commit: cand_sha.clone(),
        expected_tree_digest: Some("tree-digest-ok".to_string()),
        min_ordering_seq: Some(1),
        expected_signer_pubkey: Some(kp.public_key_hex()),
    };
    let proofs = vec![Proof::new(
        &cand_sha,
        ProofType::Work,
        Verdict::Pass,
        "cargo test",
        Some("ok".to_string()),
    )
    .unwrap()];

    // 1. Failing proof on unrelated commit does not reject current candidate; passing proof missing fails Pending.
    let other_fail = vec![
        proofs[0].clone(),
        Proof::new(
            "unrelated_commit",
            ProofType::Work,
            Verdict::Fail,
            "cargo test",
            Some("fail elsewhere".to_string()),
        )
        .unwrap(),
    ];
    let docs_ledger = RoleWorkLedger {
        ledger_id: "RWL-DOCS-1".to_string(),
        execution_id: "exec-indep-1".to_string(),
        work_unit_id: "B3-INDEP-001".to_string(),
        candidate_commit: cand_sha.clone(),
        role_plan_id: dev_plan.id.clone(),
        role_plan_digest: dev_plan.plan_digest(),
        docs_only: true,
        step_entries: vec![RoleStepEntry {
            step_id: "refactor_precommit".to_string(),
            receipt_ids: vec![precommit_ok.receipt_id.clone()],
            artifact_refs: vec![],
        }],
        waivers: vec![],
        archived_at: None,
    };
    let docs_res = IndependentVerifier::recompute(&IndependentVerificationInput {
        repo_root: Some(temp.path()),
        candidate_commit: &cand_sha,
        proofs: &other_fail,
        required_proof_types: &[ProofType::Work],
        role_plan: Some(&dev_plan),
        role_ledger: Some(&docs_ledger),
        receipts: std::slice::from_ref(&precommit_ok),
        receipt_expectation: Some(&exp),
        claim_lease: None,
        expected_fence: None,
        now: 1_700_001_100,
    });
    assert_eq!(docs_res.outcome, DecisionOutcome::Confirmed);
    assert_eq!(docs_res.checked_receipt_count, 1);

    // 2. RED receipt exiting 0 -> Rejected cleanly
    let bad_red_ledger = RoleWorkLedger {
        ledger_id: "RWL-BADRED".to_string(),
        execution_id: "exec-indep-1".to_string(),
        work_unit_id: "B3-INDEP-001".to_string(),
        candidate_commit: cand_sha.clone(),
        role_plan_id: dev_plan.id.clone(),
        role_plan_digest: dev_plan.plan_digest(),
        docs_only: false,
        step_entries: vec![
            RoleStepEntry {
                step_id: "tdd_red".to_string(),
                receipt_ids: vec![red_pass_bad.receipt_id.clone()],
                artifact_refs: vec![],
            },
            RoleStepEntry {
                step_id: "tdd_green".to_string(),
                receipt_ids: vec![green_ok.receipt_id.clone()],
                artifact_refs: vec![],
            },
            RoleStepEntry {
                step_id: "refactor_precommit".to_string(),
                receipt_ids: vec![precommit_ok.receipt_id.clone()],
                artifact_refs: vec![],
            },
        ],
        waivers: vec![],
        archived_at: None,
    };
    let bad_red = IndependentVerifier::recompute(&IndependentVerificationInput {
        repo_root: Some(temp.path()),
        candidate_commit: &cand_sha,
        proofs: &proofs,
        required_proof_types: &[ProofType::Work],
        role_plan: Some(&dev_plan),
        role_ledger: Some(&bad_red_ledger),
        receipts: &[red_pass_bad, green_ok.clone(), precommit_ok.clone()],
        receipt_expectation: Some(&exp),
        claim_lease: None,
        expected_fence: None,
        now: 1_700_001_100,
    });
    assert_eq!(bad_red.outcome, DecisionOutcome::Rejected);

    // 3. Invalid waiver (empty reason) rejected; non-empty valid waiver allowed for waivable step.
    let mut bad_waiver_ledger = docs_ledger.clone();
    bad_waiver_ledger.step_entries.clear();
    bad_waiver_ledger.waivers.push(vwl_core::WaiverRecord {
        step_id: "refactor_precommit".to_string(),
        authorized_by: "human:trifan".to_string(),
        reason: "".to_string(),
        recorded_at: 100,
    });
    assert_eq!(
        IndependentVerifier::recompute(&IndependentVerificationInput {
            repo_root: None,
            candidate_commit: &cand_sha,
            proofs: &proofs,
            required_proof_types: &[ProofType::Work],
            role_plan: Some(&dev_plan),
            role_ledger: Some(&bad_waiver_ledger),
            receipts: &[],
            receipt_expectation: Some(&exp),
            claim_lease: None,
            expected_fence: None,
            now: 1_700_001_100,
        })
        .outcome,
        DecisionOutcome::Rejected
    );

    // 4. Execution/Node binding mismatch on receipt caught by IndependentVerifier.
    let wrong_exec_rcpt = ExecutionReceipt::issue(
        &kp,
        "exec-WRONG",
        "node-dev-1",
        "B3-INDEP-001",
        "developer",
        "sbx-1",
        "vwl verify precommit",
        "base-0",
        &cand_sha,
        "tree-digest-ok",
        0,
        b"ok",
        5,
        1_700_001_005,
    )
    .unwrap();
    let mut wrong_binding_ledger = docs_ledger.clone();
    wrong_binding_ledger.step_entries[0].receipt_ids = vec![wrong_exec_rcpt.receipt_id.clone()];
    assert_eq!(
        IndependentVerifier::recompute(&IndependentVerificationInput {
            repo_root: None,
            candidate_commit: &cand_sha,
            proofs: &proofs,
            required_proof_types: &[ProofType::Work],
            role_plan: Some(&dev_plan),
            role_ledger: Some(&wrong_binding_ledger),
            receipts: &[wrong_exec_rcpt],
            receipt_expectation: Some(&exp),
            claim_lease: None,
            expected_fence: None,
            now: 1_700_001_100,
        })
        .outcome,
        DecisionOutcome::Rejected
    );
}
