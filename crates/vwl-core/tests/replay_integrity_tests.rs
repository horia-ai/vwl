use std::fs;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::{
    ledger::LedgerChainEntry,
    proof::{Proof, ProofType, Verdict},
    replay::ReplayEngine,
    runtime_crypto::ProjectDataKey,
    runtime_ledger::{RuntimeLedgerStore, SegmentEventInput},
    task::Task,
    work_unit::WorkUnit,
    LocalLedger,
};

fn init_git_repo(dir: &std::path::Path) {
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@vwl.local"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(dir)
        .output()
        .unwrap();
    fs::write(dir.join("README.md"), "# Test").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(dir)
        .output()
        .unwrap();
}

#[test]
fn test_replay_detects_tampered_record() {
    let dir = tempdir().unwrap();
    init_git_repo(dir.path());

    let ledger = LocalLedger::new(dir.path()).unwrap();
    let task = Task::new(
        "TASK-INT-1",
        "Check primitive integrity verification",
        vec!["cargo test".to_string()],
        "HEAD",
    )
    .unwrap();
    ledger.append_task(&task).unwrap();

    let proof = Proof::new("cand-1", ProofType::Work, Verdict::Pass, "cargo test", None).unwrap();
    ledger.append_proof(&proof).unwrap();

    let wu = WorkUnit::new("TASK-INT-1", "cand-1", "base-1").unwrap();
    ledger.append_work_unit(&wu).unwrap();

    // Clean ledger replays without error and passes integrity
    // Also place a human-readable alias task file (non-hex64 stem) and non-yaml file to verify filtering
    fs::write(
        dir.path().join(".vwl/ledger/tasks/TASK-INT-1.yaml"),
        task.to_yaml().unwrap(),
    )
    .unwrap();
    fs::write(
        dir.path()
            .join(format!(".vwl/ledger/tasks/{}.yaml", "z".repeat(64))),
        task.to_yaml().unwrap(),
    )
    .unwrap();
    fs::write(dir.path().join(".vwl/ledger/tasks/README.txt"), "notes").unwrap();
    fs::write(dir.path().join(".vwl/ledger/proofs/README.txt"), "notes").unwrap();

    let state = ReplayEngine::replay(dir.path()).unwrap();
    assert_eq!(state.total_tasks, 1);
    assert!(dir.path().join(".vwl/ledger/chain.jsonl").exists());

    // Direct LedgerChainEntry::compute_digest unit invariants
    let ce = LedgerChainEntry {
        seq: 1,
        kind: "task".to_string(),
        object_id: "obj".to_string(),
        record_digest: "rec".to_string(),
        prev_chain_digest: "GENESIS".to_string(),
        entry_digest: String::new(),
    };
    assert_eq!(ce.compute_digest().len(), 64);
    let mut ce2 = ce.clone();
    ce2.seq = 2;
    assert_ne!(ce.compute_digest(), ce2.compute_digest());

    // 1. Tamper Task YAML objective while keeping filename
    let task_file = dir
        .path()
        .join(format!(".vwl/ledger/tasks/{}.yaml", task.compute_digest()));
    let orig_task = fs::read_to_string(&task_file).unwrap();
    let bad_task = orig_task.replace("Check primitive integrity verification", "TAMPERED");
    fs::write(&task_file, bad_task).unwrap();
    assert!(
        ReplayEngine::replay(dir.path()).is_err(),
        "Replay must fail when task YAML is tampered"
    );
    // Restore task
    fs::write(&task_file, &orig_task).unwrap();
    assert!(ReplayEngine::replay(dir.path()).is_ok());

    // 2. Tamper Proof YAML verdict (Fail instead of Pass)
    let proof_file = dir.path().join(format!(
        ".vwl/ledger/proofs/{}.yaml",
        proof.compute_digest()
    ));
    let orig_proof = fs::read_to_string(&proof_file).unwrap();
    let bad_proof = orig_proof.replace("verdict: pass", "verdict: fail");
    fs::write(&proof_file, bad_proof).unwrap();
    assert!(
        ReplayEngine::replay(dir.path()).is_err(),
        "Replay must fail when proof YAML is tampered"
    );
    fs::write(&proof_file, &orig_proof).unwrap();
    assert!(ReplayEngine::replay(dir.path()).is_ok());

    // 3. Tamper WorkUnit YAML while keeping chain.jsonl intact
    let wu_file = dir.path().join(".vwl/ledger/work_units/cand-1.yaml");
    let orig_wu = fs::read_to_string(&wu_file).unwrap();
    let bad_wu = orig_wu.replace("base: base-1", "base: forged-base");
    fs::write(&wu_file, bad_wu).unwrap();
    assert!(
        ReplayEngine::replay(dir.path()).is_err(),
        "Replay must fail when WorkUnit YAML diverges from authenticated chain"
    );
    fs::write(&wu_file, orig_wu).unwrap();
    assert!(ReplayEngine::replay(dir.path()).is_ok());

    // 4. Tamper chain.jsonl: test entry_digest mismatch, seq mismatch (recomputed digest), and chained file removal
    let chain_file = dir.path().join(".vwl/ledger/chain.jsonl");
    let orig_chain = fs::read_to_string(&chain_file).unwrap();
    let mut lines: Vec<LedgerChainEntry> = orig_chain
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();

    // Mutate only entry_digest on last entry
    let orig_last_digest = lines.last().unwrap().entry_digest.clone();
    lines.last_mut().unwrap().entry_digest = "0".repeat(64);
    let bad_dig_chain = lines
        .iter()
        .map(|e| serde_json::to_string(e).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    fs::write(&chain_file, bad_dig_chain).unwrap();
    assert!(
        ReplayEngine::replay(dir.path()).is_err(),
        "Replay must fail when entry_digest mismatches"
    );

    // Mutate seq on first entry and recompute its entry_digest while keeping prev_chain_digest = GENESIS
    lines.last_mut().unwrap().entry_digest = orig_last_digest;
    lines[0].seq = 99;
    lines[0].entry_digest = lines[0].compute_digest();
    let bad_seq_chain = lines
        .iter()
        .map(|e| serde_json::to_string(e).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    fs::write(&chain_file, bad_seq_chain).unwrap();
    assert!(
        ReplayEngine::replay(dir.path()).is_err(),
        "Replay must fail on chain seq break even if entry_digest recomputed"
    );
    fs::write(&chain_file, &orig_chain).unwrap();
    assert!(ReplayEngine::replay(dir.path()).is_ok());

    // Whitespace edit on chained task & proof YAML keeps YAML content valid (same Task/Proof digest)
    // so only the chained SHA-256 verification catches it!
    fs::write(&task_file, format!("{}\n# subtle comment\n", orig_task)).unwrap();
    assert!(
        ReplayEngine::replay(dir.path()).is_err(),
        "Chain must catch non-semantic file tampering on task YAML"
    );
    fs::write(&task_file, &orig_task).unwrap();

    fs::write(&proof_file, format!("{}\n# subtle comment\n", orig_proof)).unwrap();
    assert!(
        ReplayEngine::replay(dir.path()).is_err(),
        "Chain must catch non-semantic file tampering on proof YAML"
    );
    fs::write(&proof_file, &orig_proof).unwrap();
    assert!(ReplayEngine::replay(dir.path()).is_ok());

    // 5. Runtime encrypted segment tampering detected even during plain ReplayEngine::replay
    let pdk = ProjectDataKey::generate("proj-r", 1);
    let rstore = RuntimeLedgerStore::new(dir.path(), "proj-r", "prof").unwrap();
    let seg = rstore
        .append_segment(
            &pdk,
            None,
            SegmentEventInput {
                slot_id: "TASK-INT-1".to_string(),
                claim_fence: 1,
                writer_node: "N1".to_string(),
                execution_id: "EX1".to_string(),
                checkpoint_ref: None,
                plaintext_bytes: b"seg-data".to_vec(),
                compress_threshold: 1024,
            },
        )
        .unwrap();
    assert!(ReplayEngine::replay(dir.path()).is_ok());

    let seg_path = dir.path().join(format!(
        ".vwl/runtime_ledger/segments/{:08}_{}.seg.yaml",
        seg.seq, seg.segment_id
    ));
    let mut forged_seg = seg.clone();
    forged_seg.seq = 9;
    forged_seg.segment_digest = forged_seg.compute_digest();
    fs::write(&seg_path, serde_yaml::to_string(&forged_seg).unwrap()).unwrap();
    assert!(
        ReplayEngine::replay(dir.path()).is_err(),
        "Replay must detect runtime segment seq break"
    );
}
