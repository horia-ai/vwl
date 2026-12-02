use tempfile::tempdir;
use vwl_core::{
    DecisionEngine, DecisionOutcome, EvidenceClass, ExecutionReceipt, LedgerVerifier, NodeKeypair,
    Proof, ProofType, ReceiptExpectation, RolePlan, RolePlanExtension, RoleStep, RoleStepEntry,
    RoleWorkLedger, RoleWorkLedgerStore, StepRequirement, Verdict, WaiverRecord,
};

fn sample_receipt(
    kp: &NodeKeypair,
    role: &str,
    command: &str,
    exit_code: i32,
    ordering_seq: u64,
) -> ExecutionReceipt {
    ExecutionReceipt::issue(
        kp,
        "exec-dev-plan-1",
        "node-dev-1",
        "B3-PLAN-001",
        role,
        "sbx-wt-1",
        command,
        "base111",
        "cand222",
        "tree-hash-1",
        exit_code,
        b"test output",
        ordering_seq,
        1_700_000_000 + ordering_seq,
    )
    .expect("issue receipt")
}

fn sample_expectation(kp: &NodeKeypair, role: &str) -> ReceiptExpectation {
    ReceiptExpectation {
        execution_id: "exec-dev-plan-1".to_string(),
        node_id: "node-dev-1".to_string(),
        work_unit_id: "B3-PLAN-001".to_string(),
        expected_role: Some(role.to_string()),
        expected_sandbox_id: Some("sbx-wt-1".to_string()),
        expected_base_commit: Some("base111".to_string()),
        expected_candidate_commit: "cand222".to_string(),
        expected_tree_digest: Some("tree-hash-1".to_string()),
        min_ordering_seq: Some(1),
        expected_signer_pubkey: Some(kp.public_key_hex()),
    }
}

fn passing_proof(subject: &str) -> Proof {
    Proof::new(
        subject,
        ProofType::Work,
        Verdict::Pass,
        "cargo test --workspace",
        Some("ok".to_string()),
    )
    .expect("create passing proof")
}

#[test]
fn test_shipped_base_role_plans_and_monotonic_extension_rules() {
    let plans = RolePlan::base_plans();
    assert_eq!(plans.len(), 8);

    for expected_id in [
        "vwl.triage/v1",
        "vwl.spec/v1",
        "vwl.developer/v1",
        "vwl.validator_review/v1",
        "vwl.challenger/v1",
        "vwl.regression/v1",
        "vwl.integration/v1",
        "vwl.security/v1",
    ] {
        assert!(
            RolePlan::base_by_id(expected_id).is_some(),
            "Missing shipped base RolePlan '{}'",
            expected_id
        );
    }

    // Legacy @v1 aliases resolve cleanly to the exact same canonical digest.
    let dev = RolePlan::base_by_id("vwl.developer/v1").unwrap();
    let dev_alias = RolePlan::base_by_id("vwl.developer/base@v1").unwrap();
    assert_eq!(dev.plan_digest(), dev_alias.plan_digest());
    assert!(RolePlan::base_by_id("vwl.triage/base@v1").is_some());
    assert!(RolePlan::base_by_id("vwl.spec/base@v1").is_some());
    assert!(RolePlan::base_by_id("vwl.validator/base@v1").is_some());

    // Monotonic extension adds a new Required step cleanly.
    let extended = dev
        .extend_strict(&RolePlanExtension {
            extension_id: "org-strict-security".to_string(),
            added_steps: vec![RoleStep {
                id: "security_scan".to_string(),
                title: "Run gitleaks".to_string(),
                requirement: StepRequirement::Required,
                evidence_class: EvidenceClass::PassingReceipt,
                non_waivable: false,
            }],
            tighten_steps: vec![],
        })
        .expect("monotonic extension succeeds");
    assert_eq!(extended.steps.len(), dev.steps.len() + 1);
    assert_ne!(extended.plan_digest(), dev.plan_digest());

    // Weakening a Required base step to Optional must fail.
    let weaken_attempt = dev.extend_strict(&RolePlanExtension {
        extension_id: "bad-weaken".to_string(),
        added_steps: vec![],
        tighten_steps: vec![("tdd_red".to_string(), StepRequirement::Optional)],
    });
    assert!(weaken_attempt.is_err());

    // Tightening an Optional step to Required succeeds, and idempotent Required -> Required stays valid.
    let val = RolePlan::base_by_id("vwl.validator_review/v1").unwrap();
    let tightened = val
        .extend_strict(&RolePlanExtension {
            extension_id: "require-optional-step".to_string(),
            added_steps: vec![],
            tighten_steps: vec![
                ("mutation_check".to_string(), StepRequirement::Required),
                ("static_gates".to_string(), StepRequirement::Required),
            ],
        })
        .expect("tighten Optional -> Required succeeds");
    assert!(tightened
        .steps
        .iter()
        .any(|s| s.id == "mutation_check" && s.requirement == StepRequirement::Required));
}

#[test]
fn test_role_work_ledger_verifier_tdd_steps_waivers_docs_exception_and_decision_engine() {
    let temp = tempdir().unwrap();
    let kp = NodeKeypair::generate();
    let dev_plan = RolePlan::base_by_id("vwl.developer/v1").unwrap();
    let exp = sample_expectation(&kp, "developer");

    let red = sample_receipt(&kp, "developer", "cargo test --test new_feat", 101, 1);
    let green = sample_receipt(&kp, "developer", "cargo test --test new_feat", 0, 2);
    let refactor = sample_receipt(&kp, "developer", "vwl verify precommit", 0, 3);

    // 1. Valid TDD RED -> GREEN -> REFACTOR RoleWorkLedger passes LedgerVerifier and DecisionEngine.
    let valid_ledger = RoleWorkLedger {
        ledger_id: "RWL-001".to_string(),
        execution_id: "exec-dev-plan-1".to_string(),
        work_unit_id: "B3-PLAN-001".to_string(),
        candidate_commit: "cand222".to_string(),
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
                receipt_ids: vec![refactor.receipt_id.clone()],
                artifact_refs: vec![],
            },
        ],
        waivers: vec![],
        archived_at: None,
    };

    let receipts = vec![red.clone(), green.clone(), refactor.clone()];
    let report = LedgerVerifier::verify(&dev_plan, &valid_ledger, &receipts, &exp, 1_700_000_100);
    assert!(report.valid, "Expected valid report, got: {:?}", report);
    assert!(!report.integrity_failure);

    let proofs = vec![passing_proof("cand222")];
    let dec = DecisionEngine::evaluate_with_role_ledger(
        "cand222",
        &proofs,
        &[ProofType::Work],
        &dev_plan,
        &valid_ledger,
        &receipts,
        &exp,
        1_700_000_100,
    );
    assert_eq!(dec.outcome, DecisionOutcome::Confirmed);

    // 2. Incomplete RoleWorkLedger (missing refactor_precommit) cannot confirm in DecisionEngine.
    let mut incomplete = valid_ledger.clone();
    incomplete.step_entries.pop();
    let dec_inc = DecisionEngine::evaluate_with_role_ledger(
        "cand222",
        &proofs,
        &[ProofType::Work],
        &dev_plan,
        &incomplete,
        &receipts,
        &exp,
        1_700_000_101,
    );
    assert_eq!(dec_inc.outcome, DecisionOutcome::Pending);

    // 3. Out-of-order TDD receipts (GREEN before RED) rejected deterministically.
    let bad_order_green = sample_receipt(&kp, "developer", "cargo test", 0, 1);
    let bad_order_red = sample_receipt(&kp, "developer", "cargo test", 1, 2);
    let mut out_of_order = valid_ledger.clone();
    out_of_order.step_entries[0].receipt_ids = vec![bad_order_red.receipt_id.clone()];
    out_of_order.step_entries[1].receipt_ids = vec![bad_order_green.receipt_id.clone()];
    let order_rep = LedgerVerifier::verify(
        &dev_plan,
        &out_of_order,
        &[bad_order_green, bad_order_red, refactor.clone()],
        &exp,
        1_700_000_102,
    );
    assert!(!order_rep.valid);

    // 4. docs_only = true waives TDD RED cleanly while still enforcing refactor_precommit.
    let docs_ledger = RoleWorkLedger {
        ledger_id: "RWL-DOCS".to_string(),
        execution_id: "exec-dev-plan-1".to_string(),
        work_unit_id: "B3-PLAN-001".to_string(),
        candidate_commit: "cand222".to_string(),
        role_plan_id: dev_plan.id.clone(),
        role_plan_digest: dev_plan.plan_digest(),
        docs_only: true,
        step_entries: vec![RoleStepEntry {
            step_id: "refactor_precommit".to_string(),
            receipt_ids: vec![refactor.receipt_id.clone()],
            artifact_refs: vec!["docs/README.md".to_string()],
        }],
        waivers: vec![],
        archived_at: None,
    };
    let docs_rep = LedgerVerifier::verify(
        &dev_plan,
        &docs_ledger,
        std::slice::from_ref(&refactor),
        &exp,
        1_700_000_103,
    );
    assert!(
        docs_rep.valid,
        "Expected docs_only ledger to pass: {:?}",
        docs_rep
    );

    // 5. Waiver requires non-empty authority & substantive reason; empty reason fails, valid waiver passes.
    let mut bad_waiver_ledger = incomplete.clone();
    bad_waiver_ledger.waivers.push(WaiverRecord {
        step_id: "refactor_precommit".to_string(),
        authorized_by: "".to_string(),
        reason: "".to_string(),
        recorded_at: 1_700_000_104,
    });
    assert!(
        !LedgerVerifier::verify(
            &dev_plan,
            &bad_waiver_ledger,
            &receipts,
            &exp,
            1_700_000_104,
        )
        .valid
    );

    let mut ok_waiver_ledger = incomplete.clone();
    ok_waiver_ledger.waivers.push(WaiverRecord {
        step_id: "refactor_precommit".to_string(),
        authorized_by: "human:trifan".to_string(),
        reason: "Emergency hotfix verified by dedicated follow-up incident repair".to_string(),
        recorded_at: 1_700_000_105,
    });
    assert!(
        LedgerVerifier::verify(&dev_plan, &ok_waiver_ledger, &receipts, &exp, 1_700_000_105,).valid
    );

    // 6. Tampered receipt triggers IntegrityFailure and DecisionOutcome::Rejected.
    let mut tampered = refactor.clone();
    tampered.command = "rm -rf /".to_string();
    let tampered_receipts = vec![red.clone(), green.clone(), tampered];
    let dec_tamp = DecisionEngine::evaluate_with_role_ledger(
        "cand222",
        &proofs,
        &[ProofType::Work],
        &dev_plan,
        &valid_ledger,
        &tampered_receipts,
        &exp,
        1_700_000_106,
    );
    assert_eq!(dec_tamp.outcome, DecisionOutcome::Rejected);

    // 6b. Plan digest / binding mismatches and empty artifact refs are rejected deterministically.
    let mut bad_digest = valid_ledger.clone();
    bad_digest.role_plan_digest = "tampered-digest".to_string();
    assert!(
        !LedgerVerifier::verify(
            &dev_plan,
            &bad_digest,
            &[red.clone(), green.clone(), refactor.clone()],
            &exp,
            1_700_000_106,
        )
        .valid
    );

    let mut bad_exec = valid_ledger.clone();
    bad_exec.execution_id = "wrong-exec".to_string();
    assert!(
        !LedgerVerifier::verify(
            &dev_plan,
            &bad_exec,
            &[red.clone(), green.clone(), refactor.clone()],
            &exp,
            1_700_000_106,
        )
        .valid
    );

    let mut bad_cand = valid_ledger.clone();
    bad_cand.candidate_commit = "wrong-cand".to_string();
    assert!(
        !LedgerVerifier::verify(
            &dev_plan,
            &bad_cand,
            &[red.clone(), green.clone(), refactor.clone()],
            &exp,
            1_700_000_106,
        )
        .valid
    );

    let spec_plan = RolePlan::base_by_id("vwl.spec/v1").unwrap();
    let bad_spec_ledger = RoleWorkLedger {
        ledger_id: "RWL-SPEC-BAD".to_string(),
        execution_id: "exec-dev-plan-1".to_string(),
        work_unit_id: "B3-PLAN-001".to_string(),
        candidate_commit: "cand222".to_string(),
        role_plan_id: spec_plan.id.clone(),
        role_plan_digest: spec_plan.plan_digest(),
        docs_only: false,
        step_entries: vec![
            RoleStepEntry {
                step_id: "spec_draft_validation".to_string(),
                receipt_ids: vec![],
                artifact_refs: vec!["   ".to_string()],
            },
            RoleStepEntry {
                step_id: "skeptic_self_review".to_string(),
                receipt_ids: vec![],
                artifact_refs: vec!["skeptic:pass".to_string()],
            },
        ],
        waivers: vec![],
        archived_at: None,
    };
    assert!(!LedgerVerifier::verify(&spec_plan, &bad_spec_ledger, &[], &exp, 1_700_000_106).valid);

    // 7. Hot -> Cold storage archive lifecycle.
    let store = RoleWorkLedgerStore::new(temp.path());
    store.save_active(&valid_ledger).unwrap();
    assert_eq!(store.list_active().unwrap().len(), 1);
    assert!(store.list_archived().unwrap().is_empty());
    store
        .archive_ledger(&valid_ledger.ledger_id, 1_700_000_200)
        .unwrap();
    assert!(store.list_active().unwrap().is_empty());
    let archived = store.list_archived().unwrap();
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0].archived_at, Some(1_700_000_200));
}
