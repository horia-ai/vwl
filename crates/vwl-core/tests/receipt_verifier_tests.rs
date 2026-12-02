use tempfile::tempdir;
use vwl_core::{
    ExecutionReceipt, NodeKeypair, ReceiptExpectation, ReceiptQuarantineStore, ReceiptVerdictKind,
    ReceiptVerifier,
};

fn base_expectation(kp: &NodeKeypair) -> ReceiptExpectation {
    ReceiptExpectation {
        execution_id: "exec-1".to_string(),
        node_id: "node-val-1".to_string(),
        work_unit_id: "B3-RCPT-001".to_string(),
        expected_role: Some("validator".to_string()),
        expected_sandbox_id: Some("sbx-ro-1".to_string()),
        expected_base_commit: Some("base111".to_string()),
        expected_candidate_commit: "cand222".to_string(),
        expected_tree_digest: Some("tree-abc".to_string()),
        min_ordering_seq: Some(1),
        expected_signer_pubkey: Some(kp.public_key_hex()),
    }
}

fn issue_rcpt(
    kp: &NodeKeypair,
    wu: &str,
    cand: &str,
    tree: &str,
    exit_code: i32,
    seq: u64,
) -> ExecutionReceipt {
    ExecutionReceipt::issue(
        kp,
        "exec-1",
        "node-val-1",
        wu,
        "validator",
        "sbx-ro-1",
        "cargo test --workspace",
        "base111",
        cand,
        tree,
        exit_code,
        b"output",
        seq,
        1_700_000_000 + seq,
    )
    .expect("issue receipt")
}

#[test]
fn test_receipt_verifier_distinguishes_valid_result_evidence_and_integrity_failures() {
    let temp = tempdir().unwrap();
    let kp = NodeKeypair::generate();
    let exp = base_expectation(&kp);
    let quarantine = ReceiptQuarantineStore::new(temp.path());
    let mut verifier = ReceiptVerifier::new();

    // 1. Valid passing receipt -> Valid
    let passing = issue_rcpt(&kp, "B3-RCPT-001", "cand222", "tree-abc", 0, 1);
    let r_ok = verifier
        .verify_and_quarantine(Some(&passing), &exp, 1_700_000_010, &quarantine)
        .expect("verify passing");
    assert_eq!(r_ok.verdict, ReceiptVerdictKind::Valid);
    assert!(r_ok.is_valid());
    assert!(!r_ok.blocks_authority());
    assert!(!r_ok.quarantined);
    assert!(verifier.seen_nonces().contains(&passing.replay_nonce));
    assert_eq!(verifier.seen_nonces().len(), 1);
    assert!(quarantine.list_events().unwrap().is_empty());

    // 2. Replayed receipt with identical replay_nonce -> IntegrityFailure & quarantined!
    let replayed = verifier
        .verify_and_quarantine(Some(&passing), &exp, 1_700_000_011, &quarantine)
        .expect("verify replay");
    assert_eq!(replayed.verdict, ReceiptVerdictKind::IntegrityFailure);
    assert!(replayed.blocks_authority());
    assert!(replayed.quarantined);
    assert!(replayed.security_event.is_some());
    assert_eq!(quarantine.list_events().unwrap().len(), 1);

    // 3. Valid failing test receipt (exit_code = 101) -> ResultFailure (not quarantined)
    let failing_test = issue_rcpt(&kp, "B3-RCPT-001", "cand222", "tree-abc", 101, 2);
    let r_res = verifier
        .verify_and_quarantine(Some(&failing_test), &exp, 1_700_000_012, &quarantine)
        .expect("verify failing");
    assert_eq!(r_res.verdict, ReceiptVerdictKind::ResultFailure);
    assert!(!r_res.is_valid());
    assert!(!r_res.blocks_authority());
    assert!(!r_res.quarantined);

    // 4. Missing receipt -> EvidenceFailure
    let r_missing = verifier
        .verify_and_quarantine(None, &exp, 1_700_000_013, &quarantine)
        .expect("verify missing");
    assert_eq!(r_missing.verdict, ReceiptVerdictKind::EvidenceFailure);
    assert!(!r_missing.quarantined);

    // 5. Stale / wrong candidate_commit -> EvidenceFailure
    let stale_cand = issue_rcpt(&kp, "B3-RCPT-001", "old_cand_000", "tree-abc", 0, 3);
    let r_stale = verifier
        .verify_and_quarantine(Some(&stale_cand), &exp, 1_700_000_014, &quarantine)
        .expect("verify stale candidate");
    assert_eq!(r_stale.verdict, ReceiptVerdictKind::EvidenceFailure);

    // 6. Mutated workspace tree digest -> EvidenceFailure
    let mutated_tree = issue_rcpt(&kp, "B3-RCPT-001", "cand222", "tree-mutated", 0, 4);
    let r_tree = verifier
        .verify_and_quarantine(Some(&mutated_tree), &exp, 1_700_000_015, &quarantine)
        .expect("verify mutated tree");
    assert_eq!(r_tree.verdict, ReceiptVerdictKind::EvidenceFailure);

    // 7. Ordering sequence below required minimum -> EvidenceFailure
    let out_of_order = issue_rcpt(&kp, "B3-RCPT-001", "cand222", "tree-abc", 0, 0);
    let r_seq = verifier
        .verify_and_quarantine(Some(&out_of_order), &exp, 1_700_000_016, &quarantine)
        .expect("verify out of order");
    assert_eq!(r_seq.verdict, ReceiptVerdictKind::EvidenceFailure);

    // 8. Cross-WorkUnit / cross-execution / cross-node receipt replay -> IntegrityFailure + quarantine
    let cross_wu = issue_rcpt(&kp, "OTHER-WU-999", "cand222", "tree-abc", 0, 5);
    let r_cross = verifier
        .verify_and_quarantine(Some(&cross_wu), &exp, 1_700_000_017, &quarantine)
        .expect("verify cross wu");
    assert_eq!(r_cross.verdict, ReceiptVerdictKind::IntegrityFailure);
    assert!(r_cross.quarantined);

    let wrong_exec = ExecutionReceipt::issue(
        &kp,
        "exec-WRONG",
        "node-val-1",
        "B3-RCPT-001",
        "validator",
        "sbx-ro-1",
        "cargo test",
        "base111",
        "cand222",
        "tree-abc",
        0,
        b"out",
        8,
        1_700_000_008,
    )
    .unwrap();
    assert_eq!(
        verifier
            .verify_and_quarantine(Some(&wrong_exec), &exp, 1_700_000_020, &quarantine)
            .unwrap()
            .verdict,
        ReceiptVerdictKind::IntegrityFailure
    );

    let wrong_node = ExecutionReceipt::issue(
        &kp,
        "exec-1",
        "node-WRONG",
        "B3-RCPT-001",
        "validator",
        "sbx-ro-1",
        "cargo test",
        "base111",
        "cand222",
        "tree-abc",
        0,
        b"out",
        9,
        1_700_000_009,
    )
    .unwrap();
    assert_eq!(
        verifier
            .verify_and_quarantine(Some(&wrong_node), &exp, 1_700_000_021, &quarantine)
            .unwrap()
            .verdict,
        ReceiptVerdictKind::IntegrityFailure
    );
    assert_eq!(quarantine.list_events().unwrap().len(), 4);

    // 9. Cryptographically tampered receipt -> IntegrityFailure + quarantine
    let mut tampered = issue_rcpt(&kp, "B3-RCPT-001", "cand222", "tree-abc", 0, 6);
    tampered.command = "echo spoofed".to_string();
    let r_tamp = verifier
        .verify_and_quarantine(Some(&tampered), &exp, 1_700_000_018, &quarantine)
        .expect("verify tampered");
    assert_eq!(r_tamp.verdict, ReceiptVerdictKind::IntegrityFailure);
    assert!(r_tamp.quarantined);
    assert_eq!(quarantine.list_events().unwrap().len(), 5);

    // 10. Unexpected signer keypair -> IntegrityFailure
    let rogue_kp = NodeKeypair::generate();
    let rogue = issue_rcpt(&rogue_kp, "B3-RCPT-001", "cand222", "tree-abc", 0, 7);
    let r_rogue = verifier
        .verify_and_quarantine(Some(&rogue), &exp, 1_700_000_019, &quarantine)
        .expect("verify rogue signer");
    assert_eq!(r_rogue.verdict, ReceiptVerdictKind::IntegrityFailure);
    assert!(r_rogue.quarantined);
    assert_eq!(quarantine.list_events().unwrap().len(), 6);
}
