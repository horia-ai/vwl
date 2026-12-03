use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::autonomy::{
    AutonomyStore, GithubEventIngress, GithubIntakeEvent, GithubIntakeOutcome, LocalAutonomyMode,
    NodeRunner,
};
use vwl_core::observability::{CustomerPrincipal, CustomerRole, LedgerProjector, LedgerTarget};
use vwl_core::pages::{PagesInstallOptions, PagesInstaller};
use vwl_core::regression::{
    CausalNode, GitWorktreeProbeEvaluator, RegressionAttributionClass, RegressionSearchConfig,
    RegressionStore, RegressionTest, RegressionValidator,
};
use vwl_core::role_plan::{
    LedgerVerifier, RolePlan, RoleStepEntry, RoleWorkLedger, RoleWorkLedgerStore,
};
use vwl_core::triage::{IssueIntakeProofStore, TriageEngine, TriageInput, TriageOutcome};
use vwl_core::{
    AutonomyMode, CanonicalAdvanceOutcome, Canonicalizer, CanonicalizerStore, CapabilityKind,
    CapabilityOutcome, CapabilityUse, CompositionVerdict, CostValue, DecisionEngine,
    DecisionOutcome, DoctorEngine, DoctorStatus, EscalationEngine, EscalationReasonCode,
    EscalationRequest, EscalationStore, ExecutionReceipt, ExecutionRecipe, GitHubPrincipal,
    GitPublicationPolicy,
};
use vwl_core::{
    InitOptions, InitPipeline, LocalLedger, Mode, ObjectKind, ObjectProvenance, OriginType, Proof,
    ProofType, QueueKind, ReceiptExpectation, ReplayEngine, Task, TaskSkeptic, TelemetryProjector,
    TelemetryStore, TelemetryValue, TypedQueueItem, TypedQueueStore, ValidatorRole, Verdict,
    WorkUnit,
};

fn git_run(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(dir);
    for v in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
    ] {
        cmd.env_remove(v);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn test_m0_external_wow_full_lifecycle_and_fresh_clone_replay() {
    let bare_remote = tempdir().unwrap();
    git_run(bare_remote.path(), &["init", "--bare", "-b", "main"]);

    let repo_dir = tempdir().unwrap();
    let dir = repo_dir.path();
    let now = 1_736_000_000u64;

    // 1. Fresh repo + existing customer docs + remote setup + InitPipeline + Doctor READY (zero M1-M6 deps!)
    git_run(dir, &["init", "-b", "main"]);
    git_run(dir, &["config", "user.email", "demo@vwl.local"]);
    git_run(dir, &["config", "user.name", "VWL Demo"]);
    git_run(
        dir,
        &[
            "remote",
            "add",
            "origin",
            &bare_remote.path().to_string_lossy(),
        ],
    );

    fs::create_dir_all(dir.join("docs")).unwrap();
    fs::write(
        dir.join("docs/index.html"),
        "<h1>Existing Customer Portal</h1>\n",
    )
    .unwrap();
    fs::write(dir.join("feature.txt"), "stable=1\n").unwrap();
    git_run(dir, &["add", "."]);
    git_run(dir, &["commit", "-m", "chore: bootstrap customer repo"]);
    let c0_base = git_run(dir, &["rev-parse", "HEAD"]);

    let init_res = InitPipeline::run(
        dir,
        &InitOptions {
            org_name: Some("acme-corp".into()),
            repo_name: Some("acme-app".into()),
            principal: GitHubPrincipal {
                github_user_id: 501,
                login: "acme-owner".into(),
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
    assert_eq!(init_res.bindings.economic_profile.funds_moved, 0);

    let doctor_ready = DoctorEngine::check(dir, now + 1).unwrap();
    assert_eq!(doctor_ready.status, DoctorStatus::ReadyForGovernedWork);
    assert!(doctor_ready.predicates.len() >= 12);

    // Register Triage, Dev-A, Dev-B, Validator Nodes
    let reg = vwl_core::NodeRegistryStore::new(dir);
    let node_triage = reg
        .register_node(
            "TRI-1",
            Mode::Validator,
            vec![ValidatorRole::Triage],
            "Triage Node",
            None,
            now + 2,
        )
        .unwrap();
    let dev_a = reg
        .register_node(
            "DEV-A",
            Mode::Developer,
            vec![],
            "Parallel Dev A",
            None,
            now + 2,
        )
        .unwrap();
    let dev_b = reg
        .register_node(
            "DEV-B",
            Mode::Developer,
            vec![],
            "Parallel Dev B",
            None,
            now + 2,
        )
        .unwrap();
    let node_val = reg
        .register_node(
            "VAL-INT",
            Mode::Validator,
            vec![ValidatorRole::Integration, ValidatorRole::Challenger],
            "Independent Validator",
            None,
            now + 2,
        )
        .unwrap();
    let dev_a_kp = vwl_core::NodeKeypair::generate();

    // 2. Human opens GitHub issue -> Ingress -> Triage -> HumanEscalation -> Human answer resume
    let gh_issue = GithubIntakeEvent {
        delivery_id: "gh-issue-101".into(),
        source: "webhook".into(),
        repo: "acme-corp/acme-app".into(),
        issue_number: 101,
        title: "Add feature_a and feature_b".into(),
        body: "Implement feature_a and feature_b cleanly".into(),
        author: "customer-dev".into(),
        author_is_vwl_bot: false,
        has_vwl_marker: false,
        has_needs_human_label: false,
        derived_intent: false,
        received_at: now + 3,
    };
    assert_eq!(
        GithubEventIngress::process(dir, &gh_issue).unwrap(),
        GithubIntakeOutcome::AcceptedToTriage
    );

    let queues = TypedQueueStore::new(dir);
    let leases = vwl_core::ClaimLeaseStore::new(dir);
    let triage_proofs = IssueIntakeProofStore::new(dir);
    let triage_exec = reg
        .mint_execution(
            &vwl_core::NodeResolutionRequest::new(
                Some(node_triage.node_id.clone()),
                Mode::Validator,
                Some(ValidatorRole::Triage),
            ),
            None,
            None,
            now + 4,
        )
        .unwrap();
    let triage_res = TriageEngine::assess_and_route(
        dir,
        &queues,
        &leases,
        &triage_proofs,
        &TriageInput {
            issue_ref: "GH-101".into(),
            execution_id: triage_exec.execution_id.clone(),
            triage_node_id: node_triage.node_id.clone(),
            title: gh_issue.title.clone(),
            summary: gh_issue.body.clone(),
            referenced_files: vec!["feature.txt".into()],
            reproducer_command: None,
            proposed_outcome: Some(TriageOutcome::NeedsHuman),
            now: now + 4,
        },
    )
    .unwrap();
    assert_eq!(triage_res.routed_queue, Some(QueueKind::HumanQueue));

    let esc_store = EscalationStore::new(dir);
    EscalationEngine::open_escalation(
        &esc_store,
        &queues,
        &EscalationRequest {
            work_unit_id: "GH-101".into(),
            waiting_execution_id: triage_exec.execution_id,
            raised_by_node_id: node_triage.node_id,
            origin_type: OriginType::ExternalHuman,
            reason_code: EscalationReasonCode::AmbiguousIntent,
            question: "Should feature_a pass stable=1?".into(),
            correlation_key: "acme-corp/acme-app#101".into(),
            now: now + 5,
        },
    )
    .unwrap();

    // Human answers via GitHub `vwl:needs-human` comment
    let human_answer = GithubIntakeEvent {
        delivery_id: "gh-comment-101-ans".into(),
        source: "webhook".into(),
        repo: "acme-corp/acme-app".into(),
        issue_number: 101,
        title: "Clarification".into(),
        body: "Yes, preserve stable=1 and write feature_a.txt + feature_b.txt".into(),
        author: "acme-owner".into(),
        author_is_vwl_bot: false,
        has_vwl_marker: false,
        has_needs_human_label: true,
        derived_intent: false,
        received_at: now + 6,
    };
    assert_eq!(
        GithubEventIngress::process(dir, &human_answer).unwrap(),
        GithubIntakeOutcome::EscalationResumed
    );

    // 3. SpecWriter splits into WU-M0-A & WU-M0-B and schedules onto WorkQueue
    let ledger = LocalLedger::new(dir).unwrap();
    for (wu_id, cmd) in [
        ("WU-M0-A", "grep -q ok feature_a.txt"),
        ("WU-M0-B", "grep -q ok feature_b.txt"),
    ] {
        let task = Task::new(
            wu_id,
            format!("Implement {} for #GH-101", wu_id),
            vec![cmd.into()],
            &c0_base,
        )
        .unwrap();
        assert!(TaskSkeptic::review(&task).passed);
        ledger.append_task(&task).unwrap();
        queues
            .enqueue(
                &TypedQueueItem::new(
                    format!("Q-{}", wu_id),
                    QueueKind::WorkQueue,
                    ObjectKind::WorkUnit,
                    format!("dedup-{}", wu_id),
                    ObjectProvenance::new(
                        OriginType::InternalSpec,
                        "spec-writer",
                        None,
                        None,
                        "acme-corp/acme-app#101",
                        wu_id,
                    )
                    .unwrap(),
                    format!(".vwl/ledger/tasks/{}.yaml", wu_id),
                    now + 7,
                )
                .unwrap(),
            )
            .unwrap();
    }

    // Autonomous/Manual node tick claims: DEV-A claims WU-M0-A, DEV-B claims WU-M0-B
    AutonomyStore::set_mode(dir, &dev_a.node_id, LocalAutonomyMode::Manual, now + 8).unwrap();
    AutonomyStore::set_mode(dir, &dev_b.node_id, LocalAutonomyMode::Autonomous, now + 8).unwrap();
    let run_a = NodeRunner::run_tick(dir, "DEV-A", true, now + 9).unwrap();
    let run_b = NodeRunner::run_tick(dir, "DEV-B", false, now + 9).unwrap();
    assert_eq!(run_a.claimed_slot.as_deref(), Some("WU-M0-A"));
    assert_eq!(run_b.claimed_slot.as_deref(), Some("WU-M0-B"));

    // 4. DEV-A submits intentionally BAD candidate -> Independent Validator rejects & blocks self-assertion -> Repair succeeds!
    fs::write(dir.join("feature_a.txt"), "broken\n").unwrap();
    git_run(dir, &["add", "feature_a.txt"]);
    git_run(dir, &["commit", "-m", "wu-a bad candidate"]);
    let bad_a_sha = git_run(dir, &["rev-parse", "HEAD"]);
    let bad_wu_a = WorkUnit::new("WU-M0-A", &bad_a_sha, &c0_base).unwrap();
    ledger.append_work_unit(&bad_wu_a).unwrap();
    let fail_proof = Proof::new(
        &bad_a_sha,
        ProofType::Work,
        Verdict::Fail,
        "grep -q ok feature_a.txt",
        Some("exit 1".into()),
    )
    .unwrap();
    ledger.append_proof(&fail_proof).unwrap();
    let bad_dec = DecisionEngine::evaluate(&bad_a_sha, &[fail_proof], &[ProofType::Work]);
    assert_eq!(bad_dec.outcome, DecisionOutcome::Rejected);
    ledger.append_decision(&bad_dec).unwrap();

    // Roll-forward repair fix for WU-M0-A with RED -> GREEN RoleWorkLedger receipts!
    fs::write(dir.join("feature_a.txt"), "ok\n").unwrap();
    git_run(dir, &["add", "feature_a.txt"]);
    git_run(dir, &["commit", "-m", "wu-a repair ok"]);
    let good_a_sha = git_run(dir, &["rev-parse", "HEAD"]);
    let ex_a_id = run_a.execution_id.clone().unwrap();
    let rcpt_red = ExecutionReceipt::issue(
        &dev_a_kp,
        &ex_a_id,
        &dev_a.node_id,
        "WU-M0-A",
        "developer",
        "sb-a",
        "grep -q ok feature_a.txt",
        &c0_base,
        &good_a_sha,
        "tree-a",
        1,
        b"missing ok",
        1,
        now + 10,
    )
    .unwrap();
    let rcpt_green = ExecutionReceipt::issue(
        &dev_a_kp,
        &ex_a_id,
        &dev_a.node_id,
        "WU-M0-A",
        "developer",
        "sb-a",
        "grep -q ok feature_a.txt",
        &c0_base,
        &good_a_sha,
        "tree-a",
        0,
        b"ok",
        2,
        now + 11,
    )
    .unwrap();
    let rcpt_refactor = ExecutionReceipt::issue(
        &dev_a_kp,
        &ex_a_id,
        &dev_a.node_id,
        "WU-M0-A",
        "developer",
        "sb-a",
        "cargo fmt --check",
        &c0_base,
        &good_a_sha,
        "tree-a",
        0,
        b"fmt ok",
        3,
        now + 11,
    )
    .unwrap();
    let dev_plan = RolePlan::base_plans()
        .into_iter()
        .find(|p| p.mode == Mode::Developer)
        .unwrap();
    let rwl_a = RoleWorkLedger {
        ledger_id: "RWL-DEMO-A".into(),
        execution_id: ex_a_id.clone(),
        work_unit_id: "WU-M0-A".into(),
        candidate_commit: good_a_sha.clone(),
        role_plan_id: dev_plan.id.clone(),
        role_plan_digest: dev_plan.plan_digest(),
        docs_only: false,
        step_entries: vec![
            RoleStepEntry {
                step_id: "tdd_red".into(),
                receipt_ids: vec![rcpt_red.receipt_id.clone()],
                artifact_refs: vec![],
            },
            RoleStepEntry {
                step_id: "tdd_green".into(),
                receipt_ids: vec![rcpt_green.receipt_id.clone()],
                artifact_refs: vec![],
            },
            RoleStepEntry {
                step_id: "refactor_precommit".into(),
                receipt_ids: vec![rcpt_refactor.receipt_id.clone()],
                artifact_refs: vec![],
            },
        ],
        waivers: vec![],
        archived_at: None,
    };
    RoleWorkLedgerStore::new(dir).save_active(&rwl_a).unwrap();
    let exp_a = ReceiptExpectation {
        execution_id: ex_a_id,
        node_id: dev_a.node_id.clone(),
        work_unit_id: "WU-M0-A".into(),
        expected_role: Some("developer".into()),
        expected_sandbox_id: Some("sb-a".into()),
        expected_base_commit: Some(c0_base.clone()),
        expected_candidate_commit: good_a_sha.clone(),
        expected_tree_digest: Some("tree-a".into()),
        min_ordering_seq: Some(1),
        expected_signer_pubkey: Some(dev_a_kp.public_key_hex()),
    };
    let lv_report = LedgerVerifier::verify(
        &dev_plan,
        &rwl_a,
        &[rcpt_red, rcpt_green, rcpt_refactor],
        &exp_a,
        now + 12,
    );
    assert!(
        lv_report.valid,
        "LedgerVerifier reasons: {:?}",
        lv_report.reasons
    );

    let pass_proof_a = Proof::new(
        &good_a_sha,
        ProofType::Work,
        Verdict::Pass,
        "grep -q ok feature_a.txt",
        Some("ok".into()),
    )
    .unwrap();
    ledger
        .append_work_unit(&WorkUnit::new("WU-M0-A", &good_a_sha, &c0_base).unwrap())
        .unwrap();
    ledger.append_proof(&pass_proof_a).unwrap();
    let conf_dec_a = DecisionEngine::evaluate(&good_a_sha, &[pass_proof_a], &[ProofType::Work]);
    assert_eq!(conf_dec_a.outcome, DecisionOutcome::Confirmed);
    ledger.append_decision(&conf_dec_a).unwrap();

    // Advance agent-main linearly via CAS: C0 -> good_a_sha (C1)
    let canon_store = CanonicalizerStore::new(dir);
    let git_policy = GitPublicationPolicy::default();
    let adv_1 = Canonicalizer::advance_canonical_line(
        dir,
        &canon_store,
        &git_policy,
        &c0_base,
        &good_a_sha,
        vec!["WU-M0-A".into()],
        "CP-DEMO-1",
        DecisionOutcome::Confirmed,
        CompositionVerdict::Passed,
        now + 13,
    )
    .unwrap();
    assert_eq!(adv_1.outcome, CanonicalAdvanceOutcome::Advanced);

    // Parallel DEV-B still built against stale C0 -> rejected cleanly as STALE_PARENT, then re-executes onto C1 -> Advances C2!
    let stale_adv = Canonicalizer::advance_canonical_line(
        dir,
        &canon_store,
        &git_policy,
        &c0_base,
        &good_a_sha,
        vec!["WU-M0-B".into()],
        "CP-STALE",
        DecisionOutcome::Confirmed,
        CompositionVerdict::Passed,
        now + 14,
    )
    .unwrap();
    assert_eq!(stale_adv.outcome, CanonicalAdvanceOutcome::StaleParent);

    fs::write(dir.join("feature_b.txt"), "ok\n").unwrap();
    git_run(dir, &["add", "feature_b.txt"]);
    git_run(dir, &["commit", "-m", "wu-b on C1"]);
    let c2_b_sha = git_run(dir, &["rev-parse", "HEAD"]);
    let pass_proof_b = Proof::new(
        &c2_b_sha,
        ProofType::Work,
        Verdict::Pass,
        "grep -q ok feature_b.txt",
        Some("ok".into()),
    )
    .unwrap();
    ledger
        .append_work_unit(&WorkUnit::new("WU-M0-B", &c2_b_sha, &good_a_sha).unwrap())
        .unwrap();
    ledger.append_proof(&pass_proof_b).unwrap();
    ledger
        .append_decision(&DecisionEngine::evaluate(
            &c2_b_sha,
            &[pass_proof_b],
            &[ProofType::Work],
        ))
        .unwrap();
    let adv_2 = Canonicalizer::advance_canonical_line(
        dir,
        &canon_store,
        &git_policy,
        &good_a_sha,
        &c2_b_sha,
        vec!["WU-M0-B".into()],
        "CP-DEMO-2",
        DecisionOutcome::Confirmed,
        CompositionVerdict::Passed,
        now + 15,
    )
    .unwrap();
    assert_eq!(adv_2.outcome, CanonicalAdvanceOutcome::Advanced);

    // 5. Regression Validator prototype locates regression commit in isolated temp worktrees without mutating agent-main
    fs::write(dir.join("feature.txt"), "stable=0\n").unwrap();
    git_run(dir, &["add", "feature.txt"]);
    git_run(dir, &["commit", "-m", "regression on feature.txt"]);
    let reg_bad_sha = git_run(dir, &["rev-parse", "HEAD"]);
    let reg_tree = CausalNode {
        node_id: "ROOT".into(),
        label: "Window".into(),
        work_unit_id: None,
        commit_sha: None,
        dependencies: vec![],
        touched_files: vec![],
        children: vec![
            CausalNode::leaf("WU-M0-B", &c2_b_sha, vec![], vec!["feature_b.txt".into()]),
            CausalNode::leaf(
                "WU-REG-CULPRIT",
                &reg_bad_sha,
                vec![],
                vec!["feature.txt".into()],
            ),
        ],
    };
    let reg_proof = RegressionValidator::analyze(
        dir,
        "R-DEMO-1",
        &c0_base,
        &reg_bad_sha,
        &reg_tree,
        &RegressionTest::new("REG-STABLE", "grep -q 'stable=1' feature.txt", 2),
        &GitWorktreeProbeEvaluator::new(dir),
        &RegressionSearchConfig {
            max_interaction_probes: 4,
            stability_runs: 2,
            now: now + 16,
        },
    )
    .unwrap();
    assert_eq!(
        reg_proof.attribution.class,
        RegressionAttributionClass::Introduced
    );
    assert_eq!(reg_proof.attribution.work_units, vec!["WU-REG-CULPRIT"]);
    assert_eq!(git_run(dir, &["rev-parse", "agent-main"]), c2_b_sha);

    // 6. Telemetry /metrics + /ledger + /why + Additive `/vwl/` Pages parity (existing docs/index.html preserved!)
    let telem = TelemetryStore::new(dir);
    let recipe = ExecutionRecipe::new(
        "RCPT-DEMO-1",
        "EX-DEMO-VAL",
        "WU-M0-B",
        &node_val.node_id,
        "vwl.validator_review/v1",
        "sha256:val-plan",
        "opencode",
        vwl_core::ProviderProvenance::new("anthropic", Some("anthropic".into())),
        vwl_core::ModelProvenance::new("claude-sonnet", Some("claude-sonnet".into()), None),
        vwl_core::ReasoningProvenance::new(Some("high".into()), None, None),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        1500,
        TelemetryValue::Unknown,
        TelemetryValue::Unknown,
        CostValue::Unknown,
        Some(true),
        now + 17,
    )
    .unwrap();
    telem.save_recipe(&recipe).unwrap();
    telem
        .record_use(
            &CapabilityUse::new_redacted(
                "CAP-DEMO-1",
                &recipe.execution_id,
                &recipe.work_unit_id,
                &recipe.node_id,
                &recipe.role_plan_id,
                CapabilityKind::Tool,
                "cargo-test",
                "1.0",
                "sha256:t",
                Some("test".into()),
                &["cargo".into(), "test".into()],
                1500,
                CapabilityOutcome::Succeeded,
                now + 17,
            )
            .unwrap(),
        )
        .unwrap();
    let metrics = TelemetryProjector::project(dir).unwrap();
    assert_eq!(metrics.unknown_cost_recipes, 1);

    let pages_res = PagesInstaller::install(
        dir,
        &PagesInstallOptions {
            docs_dir: "docs".into(),
            namespace: "vwl".into(),
            with_workflow: false,
            force: false,
            now: now + 18,
        },
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("docs/index.html")).unwrap(),
        "<h1>Existing Customer Portal</h1>\n"
    );
    let admin = CustomerPrincipal {
        actor_id: "acme-owner".into(),
        role: CustomerRole::ProjectAdmin,
        assigned_node_ids: vec![],
    };
    let why_proj =
        LedgerProjector::project(dir, &admin, &LedgerTarget::Commit(c2_b_sha.clone())).unwrap();
    assert_eq!(why_proj.why.unwrap().work_units[0].work_unit_id, "WU-M0-B");
    let ledger_proj = LedgerProjector::project(dir, &admin, &LedgerTarget::Overview).unwrap();
    assert_eq!(pages_res.parity_digest, ledger_proj.parity_digest);

    // 7. Commit all ledger artifacts, push to bare remote, wipe cache/original clone, fresh clone + vwl replay!
    git_run(dir, &["add", ".vwl/", "docs/"]);
    git_run(
        dir,
        &["commit", "-m", "chore: persist full M0 WOW demo ledger"],
    );
    let final_main_sha = git_run(dir, &["rev-parse", "HEAD"]);
    git_run(dir, &["push", "origin", "main", "agent-main"]);

    let fresh_clone = tempdir().unwrap();
    git_run(
        fresh_clone.path(),
        &[
            "clone",
            &bare_remote.path().to_string_lossy(),
            "replayed-repo",
        ],
    );
    let replayed_dir = fresh_clone.path().join("replayed-repo");
    let replay_state = ReplayEngine::replay(&replayed_dir).unwrap();
    assert_eq!(replay_state.canonical_head, Some(final_main_sha));
    assert!(replay_state.confirmed_work_units.contains(&good_a_sha));
    assert!(replay_state.confirmed_work_units.contains(&c2_b_sha));
    assert_eq!(RegressionStore::new(&replayed_dir).list().unwrap().len(), 1);
    let replayed_metrics = TelemetryProjector::project(&replayed_dir).unwrap();
    assert_eq!(replayed_metrics.total_recipes, 1);
    let replayed_why =
        LedgerProjector::project(&replayed_dir, &admin, &LedgerTarget::Commit(c2_b_sha)).unwrap();
    assert_eq!(replayed_why.work_units[0].decision_outcome, "CONFIRMED");
}
