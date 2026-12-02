use std::fs;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::supervisor::{
    evaluate_receipt_claims, ExecutionReceipt, ExecutionSupervisor, ReceiptStore, SupervisorConfig,
};
use vwl_core::NodeKeypair;

fn init_git_repo(dir: &std::path::Path) -> String {
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "sup@vwl.network"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Supervisor Test"])
        .current_dir(dir)
        .output()
        .unwrap();
    fs::write(
        dir.join("lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
    )
    .unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "base"])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(
        &Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(dir)
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string()
}

#[test]
fn test_supervisor_captures_passing_and_failing_commands_as_signed_receipts() {
    let dir = tempdir().unwrap();
    let head = init_git_repo(dir.path());
    let keypair = NodeKeypair::generate();

    let mut supervisor = ExecutionSupervisor::new(SupervisorConfig {
        repo_root: dir.path().to_path_buf(),
        signing_keypair: keypair.clone(),
        execution_id: "EX-SUP-001".to_string(),
        node_id: "node-N101".to_string(),
        work_unit_id: "WU-SUP-1".to_string(),
        role: "developer".to_string(),
        sandbox_id: "SBX-1".to_string(),
        base_commit: head.clone(),
    });

    // 1. Passing command emits valid signed receipt with seq=1
    let pass_rcpt = supervisor
        .run_command("echo tests_ok", dir.path(), &head, 1700002000)
        .unwrap();
    assert!(pass_rcpt.receipt_id.starts_with("RCPT-"));
    assert_eq!(pass_rcpt.schema_version, 1);
    assert_eq!(pass_rcpt.ordering_seq, 1);
    assert_eq!(pass_rcpt.exit_code, 0);
    assert_eq!(pass_rcpt.execution_id, "EX-SUP-001");
    assert_eq!(pass_rcpt.work_unit_id, "WU-SUP-1");
    assert_eq!(pass_rcpt.candidate_commit, head);
    assert!(!pass_rcpt.tree_digest.is_empty());
    assert!(pass_rcpt.verify_integrity().unwrap());

    // 2. Failing command MUST ALSO be recorded (RESULT_FAILURE preservation) with seq=2
    let fail_rcpt = supervisor
        .run_command(
            "echo failing_out >&2 && exit 1",
            dir.path(),
            &head,
            1700002005,
        )
        .unwrap();
    assert_eq!(fail_rcpt.ordering_seq, 2);
    assert_eq!(fail_rcpt.exit_code, 1);
    assert_ne!(fail_rcpt.receipt_id, pass_rcpt.receipt_id);
    assert_ne!(fail_rcpt.replay_nonce, pass_rcpt.replay_nonce);
    assert!(fail_rcpt.verify_integrity().unwrap());

    // 3. Store loads all persisted receipts
    let store = ReceiptStore::new(dir.path());
    let loaded = store.list_receipts().unwrap();
    assert_eq!(loaded.len(), 2);

    // 4. Tampering exit_code or tree_digest breaks integrity verification
    let mut tampered = pass_rcpt.clone();
    tampered.exit_code = 42;
    assert!(!tampered.verify_integrity().unwrap());

    let mut tampered_tree = pass_rcpt.clone();
    tampered_tree.tree_digest = "0000deadbeef".to_string();
    assert!(!tampered_tree.verify_integrity().unwrap());

    let mut tampered_ver = pass_rcpt.clone();
    tampered_ver.schema_version = 99;
    assert!(!tampered_ver.verify_integrity().unwrap());

    let mut tampered_id = pass_rcpt.clone();
    tampered_id.receipt_id = "BAD-ID".to_string();
    assert!(!tampered_id.verify_integrity().unwrap());

    // Resuming supervisor continues ordering_seq = 3 and subdirectory changes alter tree_digest
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/mod.rs"), "pub fn x() -> u8 { 1 }\n").unwrap();
    let mut resumed_sup = ExecutionSupervisor::new(SupervisorConfig {
        repo_root: dir.path().to_path_buf(),
        signing_keypair: keypair.clone(),
        execution_id: "EX-SUP-001".to_string(),
        node_id: "node-N101".to_string(),
        work_unit_id: "WU-SUP-1".to_string(),
        role: "developer".to_string(),
        sandbox_id: "SBX-1".to_string(),
        base_commit: head.clone(),
    });
    let third = resumed_sup
        .run_command("echo resumed", dir.path(), &head, 1700002010)
        .unwrap();
    assert_eq!(third.ordering_seq, 3);
    assert_ne!(third.tree_digest, pass_rcpt.tree_digest);

    // Passing receipt satisfies claim evaluation; empty fields rejected
    let eval_ok = evaluate_receipt_claims("tests passed", &[third], "WU-SUP-1", &head);
    assert!(eval_ok.satisfied);
    assert_eq!(eval_ok.valid_passing_receipts, 1);
    assert_eq!(store.list_for_work_unit("WU-SUP-1").unwrap().len(), 3);
    assert_eq!(store.list_for_work_unit("OTHER").unwrap().len(), 0);
    assert!(ExecutionReceipt::issue(
        &keypair, "", "N", "W", "r", "s", "cmd", "b", "c", "t", 0, b"", 1, 1
    )
    .is_err());
    assert!(ExecutionReceipt::issue(
        &keypair, "E", "", "W", "r", "s", "cmd", "b", "c", "t", 0, b"", 1, 1
    )
    .is_err());
    assert!(ExecutionReceipt::issue(
        &keypair, "E", "N", "", "r", "s", "cmd", "b", "c", "t", 0, b"", 1, 1
    )
    .is_err());
    assert!(ExecutionReceipt::issue(
        &keypair, "E", "N", "W", "r", "s", "", "b", "c", "t", 0, b"", 1, 1
    )
    .is_err());
}

#[test]
fn test_bare_ai_text_without_supervisor_receipt_satisfies_zero_predicates() {
    let ai_claim_text = "All unit tests passed and clippy has 0 warnings!";
    let empty_receipts: Vec<ExecutionReceipt> = Vec::new();
    let eval = evaluate_receipt_claims(ai_claim_text, &empty_receipts, "WU-1", "cand-1");
    assert!(!eval.satisfied);
    assert_eq!(eval.valid_passing_receipts, 0);
    assert!(eval.reason.contains("No authentic ExecutionReceipt"));

    // Only a non-passing receipt also satisfies 0 passing predicates
    let dir = tempdir().unwrap();
    let head = init_git_repo(dir.path());
    let mut sup = ExecutionSupervisor::new(SupervisorConfig {
        repo_root: dir.path().to_path_buf(),
        signing_keypair: NodeKeypair::generate(),
        execution_id: "EX-2".to_string(),
        node_id: "N1".to_string(),
        work_unit_id: "WU-1".to_string(),
        role: "developer".to_string(),
        sandbox_id: "SBX-2".to_string(),
        base_commit: head.clone(),
    });
    let failed = sup
        .run_command("exit 2", dir.path(), &head, 1700002010)
        .unwrap();
    let eval_fail = evaluate_receipt_claims(ai_claim_text, &[failed], "WU-1", &head);
    assert!(!eval_fail.satisfied);
    assert_eq!(eval_fail.valid_passing_receipts, 0);
}
