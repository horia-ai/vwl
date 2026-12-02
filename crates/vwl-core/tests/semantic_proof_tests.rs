use std::fs;
use tempfile::tempdir;
use vwl_core::{
    ChangedBehaviorItem, DecisionEngine, DecisionOutcome, ExecutionReceipt, GroundingOutcome,
    NodeKeypair, Proof, ProofType, ReceiptExpectation, RequirementMapping, SemanticConclusion,
    SemanticProof, SemanticProofGroundingChecker, SemanticProofStore, Verdict,
};

fn issue_valid_receipt(kp: &NodeKeypair) -> ExecutionReceipt {
    ExecutionReceipt::issue(
        kp,
        "exec-sem-1",
        "node-val-1",
        "B4-SEM-001",
        "validator",
        "sbx-ro-1",
        "cargo test --workspace",
        "base-1",
        "cand-1",
        "tree-1",
        0,
        b"all ok",
        1,
        1_700_000_001,
    )
    .unwrap()
}

#[test]
fn test_semantic_proof_grounding_checker_and_decision_engine() {
    let temp = tempdir().unwrap();
    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::write(temp.path().join("src/parser.rs"), "pub fn parse() {}\n").unwrap();

    let kp = NodeKeypair::generate();
    let rcpt = issue_valid_receipt(&kp);
    let exp = ReceiptExpectation {
        execution_id: "exec-sem-1".to_string(),
        node_id: "node-val-1".to_string(),
        work_unit_id: "B4-SEM-001".to_string(),
        expected_role: Some("validator".to_string()),
        expected_sandbox_id: Some("sbx-ro-1".to_string()),
        expected_base_commit: Some("base-1".to_string()),
        expected_candidate_commit: "cand-1".to_string(),
        expected_tree_digest: Some("tree-1".to_string()),
        min_ordering_seq: Some(1),
        expected_signer_pubkey: Some(kp.public_key_hex()),
    };
    let acceptance = vec!["Parser handles empty input cleanly".to_string()];

    let grounded_proof = SemanticProof {
        proof_id: "SEM-001".to_string(),
        task_id: "T-SEM-1".to_string(),
        work_unit_id: "B4-SEM-001".to_string(),
        candidate_commit: "cand-1".to_string(),
        execution_id: "exec-sem-1".to_string(),
        bare_assertion: None,
        requirement_map: vec![RequirementMapping {
            acceptance_criterion: acceptance[0].clone(),
            changed_symbols: vec!["parse".to_string()],
            file_paths: vec!["src/parser.rs".to_string()],
            receipt_ids: vec![rcpt.receipt_id.clone()],
        }],
        changed_behavior_inventory: vec![ChangedBehaviorItem {
            symbol: "parse".to_string(),
            file_path: "src/parser.rs".to_string(),
            summary: "Returns empty slice on blank input".to_string(),
        }],
        unexplained_changes: vec![],
        counterexample_attempts: vec![
            "Tested empty UTF-8 buffer and null bytes; no crash".to_string()
        ],
        conclusion: SemanticConclusion::Pass,
    };

    // 1. Fully grounded SemanticProof -> Grounded + DecisionEngine Confirmed
    let rep_ok = SemanticProofGroundingChecker::verify(
        Some(temp.path()),
        &acceptance,
        &grounded_proof,
        std::slice::from_ref(&rcpt),
        Some(&exp),
        1_700_000_100,
    );
    assert_eq!(rep_ok.outcome, GroundingOutcome::Grounded);
    assert!(rep_ok.grounded);

    let proofs = vec![Proof::new(
        "cand-1",
        ProofType::Work,
        Verdict::Pass,
        "cargo test",
        Some("ok".to_string()),
    )
    .unwrap()];
    let dec_ok = DecisionEngine::evaluate_with_semantic_proof(
        "cand-1",
        &proofs,
        &[ProofType::Work],
        Some(temp.path()),
        &acceptance,
        &grounded_proof,
        std::slice::from_ref(&rcpt),
        Some(&exp),
        1_700_000_100,
    );
    assert_eq!(dec_ok.outcome, DecisionOutcome::Confirmed);

    // 2. Bare "PASS" semantic claim with no grounding -> EvidenceFailure / Rejected
    let bare_pass = SemanticProof {
        proof_id: "SEM-BARE".to_string(),
        task_id: "T-SEM-1".to_string(),
        work_unit_id: "B4-SEM-001".to_string(),
        candidate_commit: "cand-1".to_string(),
        execution_id: "exec-sem-1".to_string(),
        bare_assertion: Some("PASS".to_string()),
        requirement_map: vec![],
        changed_behavior_inventory: vec![],
        unexplained_changes: vec![],
        counterexample_attempts: vec![],
        conclusion: SemanticConclusion::Pass,
    };
    let rep_bare = SemanticProofGroundingChecker::verify(
        Some(temp.path()),
        &acceptance,
        &bare_pass,
        std::slice::from_ref(&rcpt),
        Some(&exp),
        1_700_000_100,
    );
    assert_eq!(rep_bare.outcome, GroundingOutcome::EvidenceFailure);
    assert!(!rep_bare.grounded);
    let dec_bare = DecisionEngine::evaluate_with_semantic_proof(
        "cand-1",
        &proofs,
        &[ProofType::Work],
        Some(temp.path()),
        &acceptance,
        &bare_pass,
        std::slice::from_ref(&rcpt),
        Some(&exp),
        1_700_000_100,
    );
    assert_eq!(dec_bare.outcome, DecisionOutcome::Rejected);

    // 3. Citing nonexistent file -> EvidenceFailure
    let mut bad_file = grounded_proof.clone();
    bad_file.requirement_map[0].file_paths = vec!["src/nonexistent.rs".to_string()];
    assert_eq!(
        SemanticProofGroundingChecker::verify(
            Some(temp.path()),
            &acceptance,
            &bad_file,
            std::slice::from_ref(&rcpt),
            Some(&exp),
            1_700_000_100,
        )
        .outcome,
        GroundingOutcome::EvidenceFailure
    );

    // 4. Citing missing or invalid receipt ID -> EvidenceFailure
    let mut bad_rcpt = grounded_proof.clone();
    bad_rcpt.requirement_map[0].receipt_ids = vec!["RCPT-NONEXISTENT".to_string()];
    assert_eq!(
        SemanticProofGroundingChecker::verify(
            Some(temp.path()),
            &acceptance,
            &bad_rcpt,
            std::slice::from_ref(&rcpt),
            Some(&exp),
            1_700_000_100,
        )
        .outcome,
        GroundingOutcome::EvidenceFailure
    );

    // 5. Missing counterexample attempts or unmapped acceptance criteria or unexplained changes -> EvidenceFailure
    let mut no_counter = grounded_proof.clone();
    no_counter.counterexample_attempts.clear();
    assert!(
        !SemanticProofGroundingChecker::verify(
            Some(temp.path()),
            &acceptance,
            &no_counter,
            std::slice::from_ref(&rcpt),
            Some(&exp),
            1_700_000_100,
        )
        .grounded
    );

    let mut unmapped = grounded_proof.clone();
    let two_criteria = vec![
        acceptance[0].clone(),
        "Second unmapped criterion".to_string(),
    ];
    assert!(
        !SemanticProofGroundingChecker::verify(
            Some(temp.path()),
            &two_criteria,
            &unmapped,
            std::slice::from_ref(&rcpt),
            Some(&exp),
            1_700_000_100,
        )
        .grounded
    );

    unmapped.unexplained_changes = vec!["Touched auth.rs unexpectedly".to_string()];
    assert!(
        !SemanticProofGroundingChecker::verify(
            Some(temp.path()),
            &acceptance,
            &unmapped,
            std::slice::from_ref(&rcpt),
            Some(&exp),
            1_700_000_100,
        )
        .grounded
    );

    // 6. Store persistence & digest
    let store = SemanticProofStore::new(temp.path());
    store.save_proof(&grounded_proof).unwrap();
    let loaded = store.list_proofs().unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(grounded_proof.compute_digest().len(), 64);
}

#[test]
fn test_semantic_proof_expectation_none_fallback_and_field_checks() {
    let temp = tempdir().unwrap();
    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::write(temp.path().join("src/parser.rs"), "pub fn parse() {}\n").unwrap();

    let kp = NodeKeypair::generate();
    let valid_rcpt = issue_valid_receipt(&kp);
    let fail_rcpt = ExecutionReceipt::issue(
        &kp,
        "exec-sem-1",
        "node-val-1",
        "B4-SEM-001",
        "validator",
        "sbx-ro-1",
        "cargo test",
        "base-1",
        "cand-1",
        "tree-1",
        1,
        b"failed",
        2,
        1_700_000_002,
    )
    .unwrap();
    let wrong_cand_rcpt = ExecutionReceipt::issue(
        &kp,
        "exec-sem-1",
        "node-val-1",
        "B4-SEM-001",
        "validator",
        "sbx-ro-1",
        "cargo test",
        "base-1",
        "cand-OTHER",
        "tree-1",
        0,
        b"ok",
        3,
        1_700_000_003,
    )
    .unwrap();
    let mut tampered_rcpt = valid_rcpt.clone();
    tampered_rcpt.command = "tampered".to_string();

    let acceptance = vec!["Parser handles empty input cleanly".to_string()];
    let mut base = SemanticProof {
        proof_id: "SEM-FALLBACK".to_string(),
        task_id: "T-SEM-1".to_string(),
        work_unit_id: "B4-SEM-001".to_string(),
        candidate_commit: "cand-1".to_string(),
        execution_id: "exec-sem-1".to_string(),
        bare_assertion: None,
        requirement_map: vec![RequirementMapping {
            acceptance_criterion: acceptance[0].clone(),
            changed_symbols: vec!["parse".to_string()],
            file_paths: vec!["src/parser.rs".to_string()],
            receipt_ids: vec![valid_rcpt.receipt_id.clone()],
        }],
        changed_behavior_inventory: vec![ChangedBehaviorItem {
            symbol: "parse".to_string(),
            file_path: "src/parser.rs".to_string(),
            summary: "Handles empty buffer".to_string(),
        }],
        unexplained_changes: vec!["none".to_string()],
        counterexample_attempts: vec!["Checked empty input".to_string()],
        conclusion: SemanticConclusion::Pass,
    };

    // Valid fallback without expectation + explicit "none" unexplained_changes passes
    assert!(
        SemanticProofGroundingChecker::verify(
            Some(temp.path()),
            &acceptance,
            &base,
            std::slice::from_ref(&valid_rcpt),
            None,
            1_700_000_100,
        )
        .grounded
    );

    // Fallback rejects failing exit code, wrong candidate, or tampered receipt
    base.requirement_map[0].receipt_ids = vec![fail_rcpt.receipt_id.clone()];
    assert!(
        !SemanticProofGroundingChecker::verify(
            None,
            &acceptance,
            &base,
            &[fail_rcpt],
            None,
            1_700_000_100,
        )
        .grounded
    );

    base.requirement_map[0].receipt_ids = vec![wrong_cand_rcpt.receipt_id.clone()];
    assert!(
        !SemanticProofGroundingChecker::verify(
            None,
            &acceptance,
            &base,
            &[wrong_cand_rcpt],
            None,
            1_700_000_100,
        )
        .grounded
    );

    base.requirement_map[0].receipt_ids = vec![tampered_rcpt.receipt_id.clone()];
    assert!(
        !SemanticProofGroundingChecker::verify(
            None,
            &acceptance,
            &base,
            &[tampered_rcpt],
            None,
            1_700_000_100,
        )
        .grounded
    );

    // Restore valid receipt and test path traversal, empty summary, and empty file_paths
    base.requirement_map[0].receipt_ids = vec![valid_rcpt.receipt_id.clone()];
    base.requirement_map[0].file_paths = vec!["../escape.rs".to_string()];
    assert!(
        !SemanticProofGroundingChecker::verify(
            None,
            &acceptance,
            &base,
            std::slice::from_ref(&valid_rcpt),
            None,
            1_700_000_100,
        )
        .grounded
    );

    base.requirement_map[0].file_paths = vec![];
    assert!(
        !SemanticProofGroundingChecker::verify(
            None,
            &acceptance,
            &base,
            std::slice::from_ref(&valid_rcpt),
            None,
            1_700_000_100,
        )
        .grounded
    );

    base.requirement_map[0].file_paths = vec!["src/parser.rs".to_string()];
    base.changed_behavior_inventory[0].summary = "".to_string();
    assert!(
        !SemanticProofGroundingChecker::verify(
            None,
            &acceptance,
            &base,
            std::slice::from_ref(&valid_rcpt),
            None,
            1_700_000_100,
        )
        .grounded
    );
}
