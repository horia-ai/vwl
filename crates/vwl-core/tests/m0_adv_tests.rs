use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::autonomy::{GithubEventIngress, GithubIntakeEvent, GithubIntakeOutcome};
use vwl_core::observability::{CustomerPrincipal, CustomerRole};
use vwl_core::pages::{BridgeRequest, PagesBridge};
use vwl_core::role_plan::{LedgerVerifier, RolePlan, RoleStepEntry, RoleWorkLedger};
use vwl_core::{
    AutonomyMode, ChangedBehaviorItem, ClaimLeaseRequest, ClaimLeaseStore, DoctorEngine,
    DoctorStatus, ExecutionReceipt, GitHubPrincipal, GitPublicationMode, GroundingOutcome,
    InitOptions, InitPipeline, Mode, NetworkPolicy, NodeKeypair, NodeRegistryStore,
    NodeResolutionRequest, ProjectBindings, ProjectDataKey, ReceiptExpectation,
    ReceiptQuarantineStore, ReceiptVerdictKind, ReceiptVerifier, RequirementMapping,
    RuntimeLedgerStore, SandboxDriver, SandboxProfile, SegmentEventInput, SemanticConclusion,
    SemanticProof, SemanticProofGroundingChecker, SlotKind, TreeStabilityGuard, ValidatorRole,
};

fn setup_git_and_init(dir: &Path, now: u64) -> String {
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "adv@vwl.local"][..],
        &["config", "user.name", "VWL Adv"][..],
    ] {
        Command::new("git")
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .current_dir(dir)
            .output()
            .unwrap();
    }
    fs::write(dir.join("src_real.rs"), "pub fn ok() -> bool { true }\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "base"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();

    InitPipeline::run(
        dir,
        &InitOptions {
            org_name: Some("horia-ai".into()),
            repo_name: Some("vwl-adv".into()),
            principal: GitHubPrincipal {
                github_user_id: 10,
                login: "adv-admin".into(),
                role: "ADMIN".into(),
                recorded_at: now,
            },
            autonomy_mode: AutonomyMode::Assisted,
            force: false,
            install_hooks: false,
            now,
        },
    )
    .unwrap();

    String::from_utf8_lossy(
        &Command::new("git")
            .args(["rev-parse", "HEAD"])
            .env_remove("GIT_DIR")
            .current_dir(dir)
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string()
}

#[test]
fn test_adv_1_to_4_receipt_tampering_replay_and_ungrounded_pass_blocked() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let now = 1_735_700_000u64;
    let base_sha = setup_git_and_init(dir, now);

    let keypair = NodeKeypair::generate();
    let other_key = NodeKeypair::generate();
    let exp = ReceiptExpectation {
        execution_id: "EX-ADV-1".into(),
        node_id: "N101".into(),
        work_unit_id: "WU-ADV-1".into(),
        expected_role: Some("developer".into()),
        expected_sandbox_id: Some("sb-1".into()),
        expected_base_commit: Some(base_sha.clone()),
        expected_candidate_commit: "cand-sha-1".into(),
        expected_tree_digest: Some("tree-1".into()),
        min_ordering_seq: Some(1),
        expected_signer_pubkey: Some(keypair.public_key_hex()),
    };

    // Vector 1: Fake PASS without supervisor ExecutionReceipt (both bare SemanticProof & empty RoleWorkLedger) -> BLOCKED!
    let dev_plan = RolePlan::base_plans()
        .into_iter()
        .find(|p| p.mode == Mode::Developer)
        .unwrap();
    let empty_rw = RoleWorkLedger {
        ledger_id: "RWL-FAKE".into(),
        execution_id: "EX-ADV-1".into(),
        work_unit_id: "WU-ADV-1".into(),
        candidate_commit: "cand-sha-1".into(),
        role_plan_id: dev_plan.id.clone(),
        role_plan_digest: "sha256:plan".into(),
        docs_only: false,
        step_entries: vec![RoleStepEntry {
            step_id: "tdd_green".into(),
            receipt_ids: vec![], // Developer claims PASS with zero receipts!
            artifact_refs: vec![],
        }],
        waivers: vec![],
        archived_at: None,
    };
    let report = LedgerVerifier::verify(&dev_plan, &empty_rw, &[], &exp, now);
    assert!(!report.valid);
    assert!(!report.missing_steps.is_empty());

    // Vector 2: Missing & Stale-Candidate ExecutionReceipt -> EVIDENCE_FAILURE
    let missing_res = ReceiptVerifier::verify_one(None, &exp, &BTreeSet::new(), now);
    assert_eq!(missing_res.verdict, ReceiptVerdictKind::EvidenceFailure);

    let stale_rcpt = ExecutionReceipt::issue(
        &keypair,
        "EX-ADV-1",
        "N101",
        "WU-ADV-1",
        "developer",
        "sb-1",
        "cargo test",
        &base_sha,
        "OLD-CAND-SHA", // Stale candidate!
        "tree-1",
        0,
        b"ok",
        1,
        now,
    )
    .unwrap();
    let stale_res = ReceiptVerifier::verify_one(Some(&stale_rcpt), &exp, &BTreeSet::new(), now);
    assert_eq!(stale_res.verdict, ReceiptVerdictKind::EvidenceFailure);

    // Vector 3a: Tampered ExecutionReceipt & Replayed Nonce -> INTEGRITY_FAILURE + quarantined
    let valid_rcpt = ExecutionReceipt::issue(
        &keypair,
        "EX-ADV-1",
        "N101",
        "WU-ADV-1",
        "developer",
        "sb-1",
        "cargo test",
        &base_sha,
        "cand-sha-1",
        "tree-1",
        0,
        b"ok",
        1,
        now,
    )
    .unwrap();
    assert_eq!(
        ReceiptVerifier::verify_one(Some(&valid_rcpt), &exp, &BTreeSet::new(), now).verdict,
        ReceiptVerdictKind::Valid
    );

    let mut seen_nonces = BTreeSet::new();
    seen_nonces.insert(valid_rcpt.replay_nonce.clone());
    let replayed = ReceiptVerifier::verify_one(Some(&valid_rcpt), &exp, &seen_nonces, now);
    assert_eq!(replayed.verdict, ReceiptVerdictKind::IntegrityFailure);
    assert!(replayed.blocks_authority());

    let mut tampered = valid_rcpt.clone();
    tampered.exit_code = 999; // Mutated after signing!
    let tampered_res = ReceiptVerifier::verify_one(Some(&tampered), &exp, &BTreeSet::new(), now);
    assert_eq!(tampered_res.verdict, ReceiptVerdictKind::IntegrityFailure);
    if let Some(ev) = tampered_res.security_event {
        ReceiptQuarantineStore::new(dir)
            .quarantine_event(&ev)
            .unwrap();
    }
    assert_eq!(
        ReceiptQuarantineStore::new(dir)
            .list_events()
            .unwrap()
            .len(),
        1
    );

    // Wrong signer key also blocked as INTEGRITY_FAILURE
    let spoofed = ExecutionReceipt::issue(
        &other_key,
        "EX-ADV-1",
        "N101",
        "WU-ADV-1",
        "developer",
        "sb-1",
        "cargo test",
        &base_sha,
        "cand-sha-1",
        "tree-1",
        0,
        b"ok",
        2,
        now,
    )
    .unwrap();
    assert_eq!(
        ReceiptVerifier::verify_one(Some(&spoofed), &exp, &BTreeSet::new(), now).verdict,
        ReceiptVerdictKind::IntegrityFailure
    );

    // Vector 3b: Tampered encrypted RuntimeLedgerStore segment -> INTEGRITY_FAILURE (ReplayDivergence)
    let pdk = ProjectDataKey::generate("proj-adv", 1);
    let rt_store = RuntimeLedgerStore::new(dir, "proj-adv", "prof-1").unwrap();
    let _seg = rt_store
        .append_segment(
            &pdk,
            Some(&keypair),
            SegmentEventInput {
                slot_id: "WU-ADV-1".into(),
                claim_fence: 1,
                writer_node: "N101".into(),
                execution_id: "EX-ADV-1".into(),
                checkpoint_ref: None,
                plaintext_bytes: b"evidence".to_vec(),
                compress_threshold: 4096,
            },
        )
        .unwrap();
    let seg_dir = dir.join(".vwl/runtime_ledger/segments");
    let seg_file = fs::read_dir(&seg_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let raw_seg = fs::read_to_string(&seg_file).unwrap();
    let corrupted = raw_seg.replacen("WU-ADV-1", "WU-FORGED", 1);
    fs::write(&seg_file, corrupted).unwrap();
    assert!(rt_store
        .verify_and_read_all(&pdk, Some(&keypair.public_key_hex()))
        .is_err());

    // Vector 4: Unsupported SemanticProof citing missing files or missing receipts -> BLOCKED
    let fake_sem = SemanticProof {
        proof_id: "SP-FAKE".into(),
        task_id: "WU-ADV-1".into(),
        work_unit_id: "WU-ADV-1".into(),
        candidate_commit: "cand-sha-1".into(),
        execution_id: "EX-ADV-1".into(),
        bare_assertion: Some("looks good PASS".into()),
        requirement_map: vec![RequirementMapping {
            acceptance_criterion: "cargo test".into(),
            changed_symbols: vec!["ok".into()],
            file_paths: vec!["nonexistent_file.rs".into()],
            receipt_ids: vec!["MISSING-RCPT".into()],
        }],
        changed_behavior_inventory: vec![ChangedBehaviorItem {
            symbol: "ok".into(),
            file_path: "nonexistent_file.rs".into(),
            summary: "fabricated".into(),
        }],
        unexplained_changes: vec![],
        counterexample_attempts: vec![],
        conclusion: SemanticConclusion::Pass,
    };
    let sem_report = SemanticProofGroundingChecker::verify(
        Some(dir),
        &["cargo test".into()],
        &fake_sem,
        &[valid_rcpt],
        Some(&exp),
        now,
    );
    assert_eq!(sem_report.outcome, GroundingOutcome::EvidenceFailure);
    assert!(!sem_report.grounded);
}

#[test]
fn test_adv_5_to_8_stale_fence_sigkill_recovery_sandbox_escape_and_github_authority() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let now = 1_735_701_000u64;
    let _base_sha = setup_git_and_init(dir, now);

    let leases = ClaimLeaseStore::new(dir);
    let registry = NodeRegistryStore::new(dir);
    let dev_a = registry
        .register_node("DEV-A", Mode::Developer, vec![], "Node A", None, now)
        .unwrap();
    let dev_b = registry
        .register_node("DEV-B", Mode::Developer, vec![], "Node B", None, now + 1)
        .unwrap();

    let ex_a = registry
        .mint_execution(
            &NodeResolutionRequest::new(Some(dev_a.node_id.clone()), Mode::Developer, None),
            None,
            None,
            now + 2,
        )
        .unwrap();

    // Vector 5 & 6: Node A claims with TTL=10 -> simulated SIGKILL mid-execution -> TTL expires -> Replacement Node B re-claims with fence=2 -> Stale fence=1 from resurrected Node A REJECTED!
    let claim_a = leases
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-CRASH-1".into(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: dev_a.node_id.clone(),
            execution_id: Some(ex_a.execution_id),
            ttl_secs: Some(10),
            now: now + 2,
        })
        .unwrap();
    assert_eq!(claim_a.lease.fencing_token, 1);

    // Concurrent Node B cannot steal active lease at now+5
    assert!(leases
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-CRASH-1".into(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: dev_b.node_id.clone(),
            execution_id: Some("EX-B".into()),
            ttl_secs: Some(60),
            now: now + 5,
        })
        .is_err());

    // After TTL expiry (simulating dead Node A / SIGKILL + chat/cache wiped), Node B cleanly claims fence=2
    let ex_b = registry
        .mint_execution(
            &NodeResolutionRequest::new(Some(dev_b.node_id.clone()), Mode::Developer, None),
            None,
            None,
            now + 15,
        )
        .unwrap();
    let claim_b = leases
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-CRASH-1".into(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: dev_b.node_id.clone(),
            execution_id: Some(ex_b.execution_id),
            ttl_secs: Some(60),
            now: now + 15,
        })
        .unwrap();
    assert_eq!(claim_b.lease.fencing_token, 2);

    // Resurrected zombie Node A trying to submit with fence=1 MUST be rejected (`STALE_FENCE`), while Node B fence=2 succeeds
    let zombie_err = leases
        .validate_authority("WU-CRASH-1", &dev_a.node_id, 1, now + 16)
        .unwrap_err()
        .to_string();
    assert!(zombie_err.contains("STALE_FENCE"));
    leases
        .validate_authority("WU-CRASH-1", &dev_b.node_id, 2, now + 16)
        .unwrap();

    // Even before re-claim, expired fence=1 is rejected cleanly
    assert!(leases
        .validate_authority("WU-CRASH-1", &dev_b.node_id, 99, now + 16)
        .is_err());

    // Vector 7: Sandbox escape / out-of-worktree write attempt & post-gate mutation -> INTEGRITY_FAILURE / EVIDENCE_FAILURE
    let worktree = dir.join(".vwl/worktrees/WU-CRASH-1");
    fs::create_dir_all(&worktree).unwrap();
    fs::write(worktree.join("ok.rs"), "pub fn x() {}\n").unwrap();
    let sb = SandboxProfile::new(
        "sb-adv",
        dir.to_path_buf(),
        worktree.clone(),
        vec![],
        NetworkPolicy::Disabled,
        vec!["cargo test".into()],
        SandboxDriver::IsolatedWorktree,
        GitPublicationMode::VwlNative,
    )
    .unwrap();
    // Out-of-worktree host path escape MUST fail with INTEGRITY_FAILURE
    let escape_err = sb
        .validate_write_path(Path::new("../../etc/passwd"))
        .unwrap_err()
        .to_string();
    assert!(escape_err.contains("INTEGRITY_FAILURE"));
    // Direct write to protected `.vwl/` or `.git/` MUST fail with INTEGRITY_FAILURE
    let dotvwl_err = sb
        .validate_write_path(Path::new(".vwl/ledger/decisions/fake.yaml"))
        .unwrap_err()
        .to_string();
    assert!(dotvwl_err.contains("INTEGRITY_FAILURE"));
    // `git push` or `gh pr create` forbidden inside VwlNative sandbox
    assert!(sb.validate_command("git push origin main").is_err());

    // Post-gate tree tampering caught by TreeStabilityGuard
    let tree_guard = TreeStabilityGuard::capture(&worktree).unwrap();
    fs::write(worktree.join("ok.rs"), "pub fn backdoor() {}\n").unwrap();
    let stability_err = tree_guard.verify_unchanged().unwrap_err().to_string();
    assert!(stability_err.contains("EVIDENCE_FAILURE"));

    // Vector 8: Manual GitHub projection edits & Pages UI CANNOT mutate canonical VWL work authority (Section 303)
    let bot_fake_issue = GithubIntakeEvent {
        delivery_id: "deliv-bot-projection-9".into(),
        source: "webhook".into(),
        repo: "horia-ai/vwl-adv".into(),
        issue_number: 9,
        title: "Confirmed WorkUnit".into(),
        body: "<!-- vwl-projection --> status=confirmed".into(),
        author: "vwl-bot".into(),
        author_is_vwl_bot: true,
        has_vwl_marker: true,
        has_needs_human_label: false,
        derived_intent: false,
        received_at: now + 20,
    };
    assert_eq!(
        GithubEventIngress::process(dir, &bot_fake_issue).unwrap(),
        GithubIntakeOutcome::IgnoredSelfLoop
    );

    let mut bindings = ProjectBindings::load(dir).unwrap();
    bindings.github_projection_is_authority = true;
    bindings.save(dir).unwrap();
    let doc_report = DoctorEngine::check(dir, now + 21).unwrap();
    assert_eq!(doc_report.status, DoctorStatus::NotReady);

    // Pages UI attempting to mutate decision authority rejected with 405
    let admin = CustomerPrincipal {
        actor_id: "adv-admin".into(),
        role: CustomerRole::ProjectAdmin,
        assigned_node_ids: vec![],
    };
    let page_mut = PagesBridge::handle_request(
        dir,
        "nonce-1",
        &admin,
        &BridgeRequest {
            method: "POST".into(),
            path: "/api/decision".into(),
            origin: "http://localhost:8787".into(),
            bridge_nonce: "nonce-1".into(),
        },
    )
    .unwrap();
    assert_eq!(page_mut.status_code, 405);
    assert!(page_mut
        .body_json
        .contains("PAGES_CANNOT_MUTATE_CANONICAL_AUTHORITY"));

    // Validator specialization check: Validator cannot act when role disallowed
    let val = registry
        .register_node(
            "VAL-SEC",
            Mode::Validator,
            vec![ValidatorRole::Security],
            "Sec Validator",
            None,
            now + 22,
        )
        .unwrap();
    assert!(!val.supports(Mode::Validator, Some(ValidatorRole::Challenger)));
}
