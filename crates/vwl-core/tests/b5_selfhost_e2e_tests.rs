use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::{
    reconcile_decision, AutonomyMode, CanonicalAdvanceOutcome, Canonicalizer, CanonicalizerStore,
    ChallengeReportStore, ChallengeSubmission, ChallengerEngine, ChallengerOutcome,
    ChangedBehaviorItem, ClaimLeaseRequest, ClaimLeaseStore, CompositionCandidate,
    CompositionEngine, CompositionProofStore, CompositionVerdict, ContextBuilder,
    ContextVisibilityPolicy, DecisionEngine, DecisionOutcome, DoctorEngine, DoctorStatus,
    EncryptionKeypair, ExecutionIdentity, ExecutionSupervisor, GitHubPrincipal,
    GitPublicationPolicy, HeldOutTestCase, IndependentVerificationInput, IndependentVerifier,
    InitOptions, InitPipeline, IssueIntakeProofStore, KeyDomain, KeyEnvelope, LedgerSliceSummary,
    LedgerVerifier, Mode, NodeKeypair, NodeProfile, PdkSession, ProjectDataKey, ProjectionInput,
    Proof, ProofType, ReceiptExpectation, ReceiptVerdictKind, ReceiptVerifier, ReplayEngine,
    RequirementMapping, RolePlan, RoleStepEntry, RoleWorkLedger, SemanticConclusion, SemanticProof,
    SemanticProofGroundingChecker, SlotKind, SupervisorConfig, TriageEngine, TriageInput,
    TriageOutcome, TypedQueueStore, ValidatorRole, Verdict,
};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git command");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_clean_repo(dir: &Path) -> String {
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "b5@vwl.local"]);
    git(dir, &["config", "user.name", "VWL B5 Selfhost"]);
    fs::write(dir.join("README.md"), "# VWL B5 Selfhost Repo\n").unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/lib.rs"),
        "pub fn base_value() -> i32 {\n    41\n}\n",
    )
    .unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-m", "chore: initial main base"]);
    let head = git(dir, &["rev-parse", "HEAD"]);
    git(dir, &["branch", "agent-main", &head]);
    head
}

#[test]
fn test_b5_full_selfhosting_e2e_governed_loop_and_fresh_clone_replay() {
    let temp = tempdir().unwrap();
    let repo_root = temp.path();
    let base_sha = init_clean_repo(repo_root);
    let now = 1_735_000_000u64;

    // 1. InitPipeline + 12-predicate DoctorEngine -> ReadyForGovernedWork (funds_moved = 0)
    let init_res = InitPipeline::run(
        repo_root,
        &InitOptions {
            org_name: Some("horia-ai".to_string()),
            repo_name: Some("vwl-selfhost".to_string()),
            principal: GitHubPrincipal {
                github_user_id: 1,
                login: "horia-maintainer".to_string(),
                role: "ADMIN".to_string(),
                recorded_at: now,
            },
            autonomy_mode: AutonomyMode::Assisted,
            force: false,
            install_hooks: true,
            now,
        },
    )
    .expect("InitPipeline::run");
    assert_eq!(init_res.bindings.economic_profile.funds_moved, 0);

    let doctor = DoctorEngine::check(repo_root, now + 10).expect("DoctorEngine::check");
    assert_eq!(doctor.status, DoctorStatus::ReadyForGovernedWork);
    assert!(
        doctor.predicates.len() >= 12 && doctor.predicates.iter().all(|c| c.passed),
        "All 12 DoctorEngine predicates must pass: {:?}",
        doctor.predicates
    );

    // 2. Intake / Triage -> ReadyForSpec -> SpecQueue
    let queue_store = TypedQueueStore::new(repo_root);
    let lease_store = ClaimLeaseStore::new(repo_root);
    let intake_store = IssueIntakeProofStore::new(repo_root);
    let triage_res = TriageEngine::assess_and_route(
        repo_root,
        &queue_store,
        &lease_store,
        &intake_store,
        &TriageInput {
            issue_ref: "issue#264".to_string(),
            execution_id: "exec-triage-b5".to_string(),
            triage_node_id: "node-triage-1".to_string(),
            title: "Self-hosting governed loop verification".to_string(),
            summary: "Verify src/lib.rs can evolve via RED/GREEN/REFACTOR under VWL".to_string(),
            referenced_files: vec!["src/lib.rs".to_string()],
            reproducer_command: None,
            proposed_outcome: Some(TriageOutcome::ReadyForSpec),
            now: now + 20,
        },
    )
    .expect("TriageEngine::assess_and_route");
    assert_eq!(triage_res.proof.outcome, TriageOutcome::ReadyForSpec);

    // 3. CAS Lease Fencing for WU-A and WU-B
    let lease_a = lease_store
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-B5-A".to_string(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: "node-dev-a".to_string(),
            execution_id: Some("exec-dev-a".to_string()),
            ttl_secs: Some(3600),
            now: now + 30,
        })
        .expect("acquire lease WU-A")
        .lease;
    assert_eq!(lease_a.fencing_token, 1);

    let lease_b = lease_store
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-B5-B".to_string(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: "node-dev-b".to_string(),
            execution_id: Some("exec-dev-b".to_string()),
            ttl_secs: Some(3600),
            now: now + 31,
        })
        .expect("acquire lease WU-B")
        .lease;
    assert_eq!(lease_b.fencing_token, 1);

    // 4. PDK session unwrap & fail-closed ContextBuilder projection
    let pdk = ProjectDataKey::from_raw(&init_res.bindings.project_id, 1, [0x42u8; 32]);
    let dev_enc_kp = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
    let envelope = KeyEnvelope::wrap_pdk(
        &pdk,
        "node-dev-a",
        KeyDomain::NodeEncryption,
        &dev_enc_kp.public_key_hex(),
    )
    .expect("wrap PDK");
    let pdk_session = PdkSession::unwrap_from_envelope(&envelope, &dev_enc_kp, 1, Some(now + 7200))
        .expect("unwrap PDK session");
    assert!(pdk_session.is_active());

    let proj_input = ProjectionInput {
        task_id: "WU-B5-A".to_string(),
        objective: "Add feature_a() returning 42".to_string(),
        acceptance: vec!["src/lib.rs exports feature_a()".to_string()],
        worktree_path: repo_root.to_string_lossy().to_string(),
        allowed_doc_paths: vec!["README.md".to_string()],
        relevant_files: vec!["src/lib.rs".to_string()],
        ledger_entries: vec![LedgerSliceSummary {
            seq: 1,
            event_kind: "WorkUnitClaimed".to_string(),
            summary: "Claimed WU-B5-A".to_string(),
        }],
        held_out_cases: vec![HeldOutTestCase {
            case_id: "HELD-B5".to_string(),
            summary: "Hidden boundary check".to_string(),
            command: Some("false".to_string()),
        }],
        implementer_chat_log: Some("CONFIDENTIAL_IMPLEMENTER_CHAT".to_string()),
        candidate_sha: Some(base_sha.clone()),
        receipt_digests: vec![],
        org_recovery_key_ref: Some("ORG_KEY_SECRET".to_string()),
        other_node_key_refs: vec!["OTHER_NODE_SECRET".to_string()],
    };

    let kp_dev = NodeKeypair::generate();
    let dev_profile = NodeProfile::new(
        &kp_dev,
        dev_enc_kp.public_key_hex(),
        "dev-a",
        Mode::Developer,
        vec![],
        "Dev Node A",
        Some("localhost".to_string()),
        now + 32,
    )
    .expect("dev profile");
    let dev_id = ExecutionIdentity::mint(
        &dev_profile,
        &kp_dev,
        None,
        None,
        Some(init_res.bindings.project_id.clone()),
        now + 35,
    )
    .expect("mint dev id");
    let dev_ctx = ContextBuilder::build_projection(
        Some(&pdk_session),
        &dev_id,
        &proj_input,
        &ContextVisibilityPolicy::default(),
    )
    .expect("build dev projection");
    assert!(dev_ctx.held_out_cases.is_empty());

    let kp_val = NodeKeypair::generate();
    let val_enc_kp = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
    let val_profile = NodeProfile::new(
        &kp_val,
        val_enc_kp.public_key_hex(),
        "val-1",
        Mode::Validator,
        vec![ValidatorRole::Integration, ValidatorRole::Challenger],
        "Validator Node 1",
        Some("localhost".to_string()),
        now + 33,
    )
    .expect("val profile");
    let val_id = ExecutionIdentity::mint(
        &val_profile,
        &kp_val,
        Some(ValidatorRole::Integration),
        None,
        Some(init_res.bindings.project_id.clone()),
        now + 36,
    )
    .expect("mint val id");
    let val_ctx = ContextBuilder::build_projection(
        Some(&pdk_session),
        &val_id,
        &proj_input,
        &ContextVisibilityPolicy::default(),
    )
    .expect("build val projection");
    assert!(!val_ctx.held_out_cases.is_empty());
    assert!(!val_ctx
        .render_markdown()
        .contains("CONFIDENTIAL_IMPLEMENTER_CHAT"));

    // 5. Implement WU-B5-A on branch wu-a and emit real ExecutionSupervisor receipts
    git(repo_root, &["checkout", "-b", "wu-a", &base_sha]);
    fs::write(
        repo_root.join("src/lib.rs"),
        "pub fn base_value() -> i32 {\n    41\n}\n\npub fn feature_a() -> i32 {\n    42\n}\n",
    )
    .unwrap();
    git(repo_root, &["add", "src/lib.rs"]);
    git(repo_root, &["commit", "-m", "feat(wu-a): add feature_a"]);
    let commit_a = git(repo_root, &["rev-parse", "HEAD"]);

    let mut supervisor = ExecutionSupervisor::new(SupervisorConfig {
        repo_root: repo_root.to_path_buf(),
        signing_keypair: kp_dev.clone(),
        execution_id: dev_id.execution_id.clone(),
        node_id: dev_profile.node_id.clone(),
        work_unit_id: "WU-B5-A".to_string(),
        role: "developer".to_string(),
        sandbox_id: "sbx-b5-a".to_string(),
        base_commit: base_sha.clone(),
    });
    let red_rcpt = supervisor
        .run_command("false", repo_root, &commit_a, now + 40)
        .expect("run RED receipt");
    assert_eq!(red_rcpt.exit_code, 1);
    let green_rcpt = supervisor
        .run_command(
            "grep -q feature_a src/lib.rs",
            repo_root,
            &commit_a,
            now + 41,
        )
        .expect("run GREEN receipt");
    assert_eq!(green_rcpt.exit_code, 0);
    let pre_rcpt = supervisor
        .run_command(
            "grep -q base_value src/lib.rs",
            repo_root,
            &commit_a,
            now + 42,
        )
        .expect("run REFACTOR/precommit receipt");
    assert_eq!(pre_rcpt.exit_code, 0);

    let dev_plan = RolePlan::base_by_id("vwl.developer/v1").unwrap();
    let role_ledger = RoleWorkLedger {
        ledger_id: "RWL-B5-A".to_string(),
        execution_id: dev_id.execution_id.clone(),
        work_unit_id: "WU-B5-A".to_string(),
        candidate_commit: commit_a.clone(),
        role_plan_id: dev_plan.id.clone(),
        role_plan_digest: dev_plan.plan_digest(),
        docs_only: false,
        step_entries: vec![
            RoleStepEntry {
                step_id: "tdd_red".to_string(),
                receipt_ids: vec![red_rcpt.receipt_id.clone()],
                artifact_refs: vec![],
            },
            RoleStepEntry {
                step_id: "tdd_green".to_string(),
                receipt_ids: vec![green_rcpt.receipt_id.clone()],
                artifact_refs: vec![],
            },
            RoleStepEntry {
                step_id: "refactor_precommit".to_string(),
                receipt_ids: vec![pre_rcpt.receipt_id.clone()],
                artifact_refs: vec![],
            },
        ],
        waivers: vec![],
        archived_at: None,
    };

    let expectation = ReceiptExpectation {
        execution_id: dev_id.execution_id.clone(),
        node_id: dev_profile.node_id.clone(),
        work_unit_id: "WU-B5-A".to_string(),
        expected_role: Some("developer".to_string()),
        expected_sandbox_id: Some("sbx-b5-a".to_string()),
        expected_base_commit: Some(base_sha.clone()),
        expected_candidate_commit: commit_a.clone(),
        expected_tree_digest: Some(green_rcpt.tree_digest.clone()),
        min_ordering_seq: Some(1),
        expected_signer_pubkey: Some(kp_dev.public_key_hex()),
    };

    let receipts = vec![red_rcpt.clone(), green_rcpt.clone(), pre_rcpt.clone()];
    let mut seen_nonces = BTreeSet::new();
    for rcpt in &receipts {
        let rv = ReceiptVerifier::verify_one(Some(rcpt), &expectation, &seen_nonces, now + 43);
        assert!(
            matches!(
                rv.verdict,
                ReceiptVerdictKind::Valid | ReceiptVerdictKind::ResultFailure
            ),
            "unexpected receipt verdict: {:?}",
            rv
        );
        seen_nonces.insert(rcpt.replay_nonce.clone());
    }

    let lv = LedgerVerifier::verify(&dev_plan, &role_ledger, &receipts, &expectation, now + 44);
    assert!(
        lv.valid,
        "RolePlan ledger verification failed: {:?}",
        lv.reasons
    );

    // 6. Grounded SemanticProof + Challenger cleared + IndependentVerifier parity
    let sem_proof = SemanticProof {
        proof_id: "SEM-B5-A".to_string(),
        task_id: "WU-B5-A".to_string(),
        work_unit_id: "WU-B5-A".to_string(),
        candidate_commit: commit_a.clone(),
        execution_id: val_id.execution_id.clone(),
        bare_assertion: None,
        requirement_map: vec![RequirementMapping {
            acceptance_criterion: "src/lib.rs exports feature_a()".to_string(),
            changed_symbols: vec!["feature_a".to_string()],
            file_paths: vec!["src/lib.rs".to_string()],
            receipt_ids: vec![green_rcpt.receipt_id.clone()],
        }],
        changed_behavior_inventory: vec![ChangedBehaviorItem {
            symbol: "feature_a".to_string(),
            file_path: "src/lib.rs".to_string(),
            summary: "Added feature_a returning 42".to_string(),
        }],
        unexplained_changes: vec![],
        counterexample_attempts: vec!["Checked negative input handling".to_string()],
        conclusion: SemanticConclusion::Pass,
    };
    let sem_report = SemanticProofGroundingChecker::verify(
        Some(repo_root),
        &["src/lib.rs exports feature_a()".to_string()],
        &sem_proof,
        &receipts,
        Some(&expectation),
        now + 46,
    );
    assert!(
        sem_report.grounded,
        "SemanticProof grounding failed: {:?}",
        sem_report.reasons
    );

    let challenge_store = ChallengeReportStore::new(repo_root);
    let chal_id = ExecutionIdentity::mint(
        &val_profile,
        &kp_val,
        Some(ValidatorRole::Challenger),
        None,
        Some(init_res.bindings.project_id.clone()),
        now + 47,
    )
    .unwrap();
    let chal_report = ChallengerEngine::evaluate(
        repo_root,
        &challenge_store,
        &ChallengeSubmission {
            candidate_commit: commit_a.clone(),
            work_unit_id: "WU-B5-A".to_string(),
            primary_validator_execution_id: val_id.execution_id.clone(),
            challenger_execution: chal_id,
            objection_claim: false,
            failing_gate: None,
            reproducer_receipt: None,
            reproducer_reason: None,
            counterexample_notes: "No defects found".to_string(),
            round: 1,
            max_rounds: 2,
            now: now + 48,
        },
        None,
    )
    .expect("challenger evaluation");
    assert_eq!(chal_report.outcome, ChallengerOutcome::ChallengedCleared);

    let work_proofs = vec![Proof::new(
        &commit_a,
        ProofType::Work,
        Verdict::Pass,
        "grep -q feature_a src/lib.rs",
        Some("feature_a verified".to_string()),
    )
    .unwrap()];
    let primary = DecisionEngine::evaluate_with_role_ledger(
        &commit_a,
        &work_proofs,
        &[ProofType::Work],
        &dev_plan,
        &role_ledger,
        &receipts,
        &expectation,
        now + 49,
    );
    assert_eq!(primary.outcome, DecisionOutcome::Confirmed);

    // Align IndependentVerifier lease check with dev_profile node_id + execution_id
    let indep_lease = lease_store
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-B5-A-INDEP".to_string(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: dev_profile.node_id.clone(),
            execution_id: Some(dev_id.execution_id.clone()),
            ttl_secs: Some(3600),
            now: now + 49,
        })
        .unwrap()
        .lease;

    let indep = IndependentVerifier::recompute(&IndependentVerificationInput {
        repo_root: Some(repo_root),
        candidate_commit: &commit_a,
        proofs: &work_proofs,
        required_proof_types: &[ProofType::Work],
        role_plan: Some(&dev_plan),
        role_ledger: Some(&role_ledger),
        receipts: &receipts,
        receipt_expectation: Some(&expectation),
        claim_lease: Some(&indep_lease),
        expected_fence: Some(indep_lease.fencing_token),
        now: now + 50,
    });
    assert!(reconcile_decision(&primary, &indep).parity);

    // 7. Compose WU-A and Canonicalizer advances agent-main -> C101 (commit_a)
    let comp_store = CompositionProofStore::new(repo_root);
    let comp_a = CompositionEngine::compose_batch(
        Some(repo_root),
        &queue_store,
        &lease_store,
        &comp_store,
        &base_sha,
        &[CompositionCandidate {
            work_unit_id: "WU-B5-A".to_string(),
            candidate_commit: commit_a.clone(),
            base_commit: base_sha.clone(),
            decision_outcome: DecisionOutcome::Confirmed,
            touched_files: vec!["src/lib.rs".to_string()],
        }],
        true,
        "node-comp-1",
        now + 55,
    )
    .expect("compose WU-A");

    let canon_store = CanonicalizerStore::new(repo_root);
    let policy = GitPublicationPolicy::default();
    let adv_a = Canonicalizer::advance_canonical_line(
        repo_root,
        &canon_store,
        &policy,
        &base_sha,
        &commit_a,
        vec!["WU-B5-A".to_string()],
        &comp_a.proof.proof_id,
        DecisionOutcome::Confirmed,
        comp_a.proof.verdict,
        now + 60,
    )
    .expect("advance WU-A");
    assert_eq!(adv_a.outcome, CanonicalAdvanceOutcome::Advanced);
    assert_eq!(git(repo_root, &["rev-parse", "agent-main"]), commit_a);

    // 8. Concurrent WU-B started from stale base -> STALE_PARENT -> re-execute onto C101 -> C102
    git(repo_root, &["checkout", "-b", "wu-b-stale", &base_sha]);
    fs::write(
        repo_root.join("src/extra.rs"),
        "pub fn extra() -> i32 { 7 }\n",
    )
    .unwrap();
    git(repo_root, &["add", "src/extra.rs"]);
    git(
        repo_root,
        &["commit", "-m", "feat(wu-b): stale base commit"],
    );
    let stale_commit_b = git(repo_root, &["rev-parse", "HEAD"]);

    let stale_adv = Canonicalizer::advance_canonical_line(
        repo_root,
        &canon_store,
        &policy,
        &base_sha,
        &stale_commit_b,
        vec!["WU-B5-B".to_string()],
        &comp_a.proof.proof_id,
        DecisionOutcome::Confirmed,
        CompositionVerdict::Passed,
        now + 65,
    )
    .expect("stale parent detection");
    assert_eq!(stale_adv.outcome, CanonicalAdvanceOutcome::StaleParent);

    // Re-execute cleanly on top of C101 (agent-main) without rebase
    git(repo_root, &["checkout", "-b", "wu-b-fresh", &commit_a]);
    fs::write(
        repo_root.join("src/extra.rs"),
        "pub fn extra() -> i32 { 7 }\n",
    )
    .unwrap();
    git(repo_root, &["add", "src/extra.rs"]);
    git(
        repo_root,
        &["commit", "-m", "feat(wu-b): fresh commit on C101"],
    );
    let fresh_commit_b = git(repo_root, &["rev-parse", "HEAD"]);

    let comp_b = CompositionEngine::compose_batch(
        Some(repo_root),
        &queue_store,
        &lease_store,
        &comp_store,
        &commit_a,
        &[CompositionCandidate {
            work_unit_id: "WU-B5-B".to_string(),
            candidate_commit: fresh_commit_b.clone(),
            base_commit: commit_a.clone(),
            decision_outcome: DecisionOutcome::Confirmed,
            touched_files: vec!["src/extra.rs".to_string()],
        }],
        true,
        "node-comp-1",
        now + 70,
    )
    .expect("compose WU-B on C101");

    let adv_b = Canonicalizer::advance_canonical_line(
        repo_root,
        &canon_store,
        &policy,
        &commit_a,
        &fresh_commit_b,
        vec!["WU-B5-B".to_string()],
        &comp_b.proof.proof_id,
        DecisionOutcome::Confirmed,
        comp_b.proof.verdict,
        now + 75,
    )
    .expect("advance WU-B -> C102");
    assert_eq!(adv_b.outcome, CanonicalAdvanceOutcome::Advanced);
    assert_eq!(git(repo_root, &["rev-parse", "agent-main"]), fresh_commit_b);
    assert_eq!(git(repo_root, &["rev-parse", "main"]), base_sha);

    // 9. Explicit human /promote -> main advances to C102
    let promo = Canonicalizer::promote(
        repo_root,
        &canon_store,
        &policy,
        true,
        "human-maintainer",
        0,
        now + 80,
    )
    .expect("human promote");
    assert_eq!(promo.to_commit, fresh_commit_b);
    assert_eq!(git(repo_root, &["rev-parse", "main"]), fresh_commit_b);

    // 10. Commit .vwl ledger artifacts and ReplayEngine::replay in a fresh clone
    git(repo_root, &["checkout", "main"]);
    git(repo_root, &["add", ".vwl"]);
    git(
        repo_root,
        &[
            "commit",
            "-m",
            "chore(ledger): record b5 selfhost artifacts",
        ],
    );

    let clone_temp = tempdir().unwrap();
    let clone_path = clone_temp.path().join("fresh-clone");
    let clone_out = Command::new("git")
        .args([
            "clone",
            repo_root.to_str().unwrap(),
            clone_path.to_str().unwrap(),
        ])
        .output()
        .expect("git clone");
    assert!(clone_out.status.success());

    let replay = ReplayEngine::replay(&clone_path).expect("ReplayEngine::replay on fresh clone");
    let clone_doctor = DoctorEngine::check(&clone_path, now + 90).expect("DoctorEngine on clone");
    assert_eq!(clone_doctor.status, DoctorStatus::ReadyForGovernedWork);
    assert!(replay
        .canonical_head
        .as_deref()
        .is_some_and(|h| !h.is_empty()));
}
