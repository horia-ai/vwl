use std::fs;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::observability::{
    CustomerCapability, CustomerPrincipal, CustomerRole, LedgerProjector, LedgerTarget,
    SupportBundler, SupportLevel, SupportScope,
};
use vwl_core::regression::{
    CausalNode, ProbeEvaluator, ProbeOutcome, ProbeResult, RegressionSearchConfig, RegressionTest,
    RegressionValidator,
};
use vwl_core::{
    AutonomyMode, Decision, DecisionOutcome, GitHubPrincipal, InitOptions, InitPipeline,
    LocalLedger, Proof, ProofType, RoleStepEntry, RoleWorkLedger, RoleWorkLedgerStore, Task,
    TaskSkeptic, Verdict, WorkUnit,
};

struct PassBaselineFailBadEvaluator;

impl ProbeEvaluator for PassBaselineFailBadEvaluator {
    fn evaluate_baseline(
        &self,
        commit: &str,
        _test: &RegressionTest,
        _runs: u32,
    ) -> vwl_core::Result<ProbeOutcome> {
        let is_bad = commit.contains("BAD");
        Ok(ProbeOutcome {
            result: if is_bad {
                ProbeResult::Fail
            } else {
                ProbeResult::Pass
            },
            replay_root: format!("root-{}", commit),
            receipt_digest: format!("rcpt-{}", commit),
            deterministic: true,
            detail: "baseline".into(),
        })
    }

    fn evaluate_subset(
        &self,
        known_good: &str,
        nodes: &[&CausalNode],
        _test: &RegressionTest,
        _runs: u32,
    ) -> vwl_core::Result<ProbeOutcome> {
        Ok(ProbeOutcome {
            result: ProbeResult::Fail,
            replay_root: format!("root-{}-{}", known_good, nodes.len()),
            receipt_digest: "rcpt-sub".into(),
            deterministic: true,
            detail: "fail".into(),
        })
    }
}

fn setup_repo(dir: &std::path::Path, now: u64) -> String {
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "obs@vwl.local"][..],
        &["config", "user.name", "VWL Obs"][..],
    ] {
        Command::new("git")
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .current_dir(dir)
            .output()
            .unwrap();
    }
    fs::write(dir.join("lib.rs"), "pub fn val() -> u32 { 42 }\n").unwrap();
    // Simulate a source file containing a credential that MUST be redacted if included in SOURCE support bundle!
    fs::write(
        dir.join("config_example.rs"),
        "pub const TOKEN: &str = \"ghp_1234567890abcdefghijklmnopqrstuvwxyz\";\n",
    )
    .unwrap();
    Command::new("git")
        .args(["add", "."])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();

    InitPipeline::run(
        dir,
        &InitOptions {
            org_name: Some("horia-ai".into()),
            repo_name: Some("vwl-obs".into()),
            principal: GitHubPrincipal {
                github_user_id: 1,
                login: "horia-maintainer".into(),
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
fn test_role_scoped_ledger_projections_cold_archive_and_why_parity() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let now = 1_735_500_000u64;
    let base_sha = setup_repo(dir, now);

    // Seed verified task WU-OBS-1, candidate commit, and verified decision on ledger
    let task = Task::new(
        "WU-OBS-1",
        "Expose deterministic /ledger & /why views (GH-81)",
        vec!["echo ok".into()],
        &base_sha,
    )
    .unwrap();
    let _ = TaskSkeptic::review(&task);
    let ledger = LocalLedger::new(dir).unwrap();
    ledger.append_task(&task).unwrap();

    fs::write(dir.join("lib.rs"), "pub fn val() -> u32 { 99 }\n").unwrap();
    Command::new("git")
        .args(["add", "lib.rs"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "feat: WU-OBS-1"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();
    let cand_sha = String::from_utf8_lossy(
        &Command::new("git")
            .args(["rev-parse", "HEAD"])
            .env_remove("GIT_DIR")
            .current_dir(dir)
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string();

    Command::new("git")
        .args(["branch", "-f", "agent-main", &cand_sha])
        .env_remove("GIT_DIR")
        .current_dir(dir)
        .output()
        .unwrap();

    // Record candidate work_unit + passing proof + Confirmed decision via LocalLedger
    let wu = WorkUnit::new("WU-OBS-1", &cand_sha, &base_sha).unwrap();
    ledger.append_work_unit(&wu).unwrap();
    let proof = Proof::new(
        &cand_sha,
        ProofType::Work,
        Verdict::Pass,
        "echo ok",
        Some("ok".into()),
    )
    .unwrap();
    ledger.append_proof(&proof).unwrap();
    let dec = Decision {
        subject: cand_sha.clone(),
        outcome: DecisionOutcome::Confirmed,
        reason: "All verification proofs passed cleanly".into(),
    };
    ledger.append_decision(&dec).unwrap();

    // Save and archive a RoleWorkLedger (hot -> cold compaction)
    let rw_store = RoleWorkLedgerStore::new(dir);
    rw_store
        .save_active(&RoleWorkLedger {
            ledger_id: "RWL-OBS-1".into(),
            execution_id: "EX-DEV-1".into(),
            work_unit_id: "WU-OBS-1".into(),
            candidate_commit: cand_sha.clone(),
            role_plan_id: "vwl.developer/v1".into(),
            role_plan_digest: "sha256:plan".into(),
            docs_only: false,
            step_entries: vec![RoleStepEntry {
                step_id: "tdd_green".into(),
                receipt_ids: vec!["RCPT-1".into()],
                artifact_refs: vec![],
            }],
            waivers: vec![],
            archived_at: None,
        })
        .unwrap();
    let archived = rw_store.archive_ledger("RWL-OBS-1", now + 10).unwrap();
    assert_eq!(archived.archived_at, Some(now + 10));

    // Role checks: VendorSupport has zero standing capability -> DENIED!
    let vendor = CustomerPrincipal {
        actor_id: "support-agent".into(),
        role: CustomerRole::VendorSupport,
        assigned_node_ids: vec![],
    };
    assert!(vendor.capabilities().is_empty());
    assert!(LedgerProjector::project(dir, &vendor, &LedgerTarget::Overview).is_err());

    // ProjectAdmin sees full /ledger, /why <commit>, /audit, AND archived cold RoleWorkLedger!
    let admin = CustomerPrincipal {
        actor_id: "horia-maintainer".into(),
        role: CustomerRole::ProjectAdmin,
        assigned_node_ids: vec![],
    };
    assert!(admin
        .capabilities()
        .contains(&CustomerCapability::SupportExport));

    let wu_proj =
        LedgerProjector::project(dir, &admin, &LedgerTarget::WorkUnit("WU-OBS-1".into())).unwrap();
    let why_proj =
        LedgerProjector::project(dir, &admin, &LedgerTarget::Commit(cand_sha.clone())).unwrap();
    assert_eq!(wu_proj.work_units.len(), 1);
    assert_eq!(wu_proj.work_units[0].work_unit_id, "WU-OBS-1");
    assert_eq!(wu_proj.work_units[0].decision_outcome, "CONFIRMED");
    assert_eq!(
        wu_proj.work_units[0].archived_role_ledgers,
        vec!["RWL-OBS-1"]
    );
    // Parity invariant: /why and /ledger render identical WorkUnit/Decision state
    assert_eq!(
        why_proj.why.as_ref().unwrap().work_units[0].decision_outcome,
        wu_proj.work_units[0].decision_outcome
    );
    assert!(wu_proj
        .redactions_applied
        .iter()
        .any(|r| r.contains("raw_pdk") || r.contains("private_keys")));

    let audit_proj = LedgerProjector::project(dir, &admin, &LedgerTarget::Audit).unwrap();
    let audit = audit_proj.audit_summary.unwrap();
    assert_eq!(audit.confirmed_decisions, 1);
    assert_eq!(audit.archived_role_ledgers, 1);

    // Node assigned to OTHER-NODE cannot read WU-OBS-1 or project-wide audit
    let other_node = CustomerPrincipal {
        actor_id: "N999".into(),
        role: CustomerRole::Node,
        assigned_node_ids: vec!["N999".into()],
    };
    assert!(LedgerProjector::project(dir, &other_node, &LedgerTarget::Audit).is_err());
    let own_proj = LedgerProjector::project(dir, &other_node, &LedgerTarget::Overview).unwrap();
    assert!(own_proj.work_units.is_empty());
}

#[test]
fn test_zero_backend_support_causal_slice_redaction_and_approval() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let now = 1_735_500_500u64;
    let _base_sha = setup_repo(dir, now);

    // Seed two regressions R-91 and R-92 so `/support R-91` & `LedgerTarget::Regression("R-91")` prove exact filtering
    let tree = CausalNode::leaf("WU-BUG-91", "sha-bug", vec![], vec!["lib.rs".into()]);
    let test = RegressionTest::new("T-91", "echo fail", 2);
    RegressionValidator::analyze(
        dir,
        "R-91",
        "GOOD-1",
        "BAD-2",
        &tree,
        &test,
        &PassBaselineFailBadEvaluator,
        &RegressionSearchConfig {
            max_interaction_probes: 4,
            stability_runs: 2,
            now,
        },
    )
    .unwrap();
    RegressionValidator::analyze(
        dir,
        "R-92",
        "GOOD-1",
        "BAD-2",
        &tree,
        &test,
        &PassBaselineFailBadEvaluator,
        &RegressionSearchConfig {
            max_interaction_probes: 4,
            stability_runs: 2,
            now: now + 1,
        },
    )
    .unwrap();

    let admin = CustomerPrincipal {
        actor_id: "horia-maintainer".into(),
        role: CustomerRole::ProjectAdmin,
        assigned_node_ids: vec![],
    };
    let auditor = CustomerPrincipal {
        actor_id: "auditor-1".into(),
        role: CustomerRole::ProjectAuditor,
        assigned_node_ids: vec![],
    };
    // Auditor lacks SupportExport capability
    assert!(SupportBundler::preview(
        dir,
        &auditor,
        SupportScope::Regression("R-91".into()),
        SupportLevel::Evidence,
        &[],
        now,
    )
    .is_err());

    // Source-level bundle explicitly including `config_example.rs` (with ghp_ token!) MUST redact secrets cleanly
    let preview = SupportBundler::preview(
        dir,
        &admin,
        SupportScope::Regression("R-91".into()),
        SupportLevel::Source,
        &[
            "config_example.rs".into(),
            ".vwl/org/recovery_encryption.key".into(),
        ],
        now + 1,
    )
    .unwrap();
    assert!(preview.redacted_secret_count >= 1);
    assert!(preview
        .excluded_secret_paths
        .iter()
        .any(|p| p.contains("recovery_encryption.key")));
    assert_eq!(preview.scope_label, "regression:R-91");
    assert_eq!(preview.bundle.evidence_regressions.len(), 1);
    assert_eq!(preview.bundle.evidence_regressions[0].regression_id, "R-91");

    // Without explicit customer approval -> export MUST refuse!
    assert!(SupportBundler::export(dir, &preview, false, None).is_err());

    // With customer approval -> exports cleanly with zero raw secrets!
    let out_path = SupportBundler::export(dir, &preview, true, None).unwrap();
    let exported = fs::read_to_string(&out_path).unwrap();
    assert!(!exported.contains("ghp_1234567890abcdefghijklmnopqrstuvwxyz"));
    assert!(exported.contains("[REDACTED]"));
}

#[test]
fn test_observability_filters_scopes_roles_and_mutation_edges() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    let now = 1_735_501_000u64;
    let base_sha = setup_repo(dir, now);

    // Register node & record execution + provenance + assigned work unit
    let reg = vwl_core::NodeRegistryStore::new(dir);
    let node_dev = reg
        .register_node(
            "DEV-9",
            vwl_core::Mode::Developer,
            vec![],
            "Dev 9",
            None,
            now + 1,
        )
        .unwrap();
    let node_other = reg
        .register_node(
            "DEV-10",
            vwl_core::Mode::Developer,
            vec![],
            "Dev 10",
            None,
            now + 1,
        )
        .unwrap();
    let exec = reg
        .mint_execution(
            &vwl_core::NodeResolutionRequest::new(
                Some(node_dev.node_id.clone()),
                vwl_core::Mode::Developer,
                None,
            ),
            Some(base_sha.clone()),
            None,
            now + 2,
        )
        .unwrap();
    let _exec_other = reg
        .mint_execution(
            &vwl_core::NodeResolutionRequest::new(
                Some(node_other.node_id.clone()),
                vwl_core::Mode::Developer,
                None,
            ),
            Some(base_sha.clone()),
            None,
            now + 3,
        )
        .unwrap();

    let ledger = LocalLedger::new(dir).unwrap();
    let task1 = Task::new("WU-1", "Fix #GH-42 auth", vec!["echo 1".into()], &base_sha).unwrap();
    let task2 = Task::new("WU-2", "Unassigned other", vec!["echo 2".into()], &base_sha).unwrap();
    ledger.append_task(&task1).unwrap();
    ledger.append_task(&task2).unwrap();

    // Candidate commit 2 on WU-2 so WorkUnit/Commit/Execution filters distinguish WU-1 vs WU-2
    fs::write(dir.join("wu2.txt"), "wu2\n").unwrap();
    Command::new("git")
        .args(["add", "wu2.txt"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "wu2"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .current_dir(dir)
        .output()
        .unwrap();
    let sha2 = String::from_utf8_lossy(
        &Command::new("git")
            .args(["rev-parse", "HEAD"])
            .env_remove("GIT_DIR")
            .current_dir(dir)
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string();

    let mut wu1 = WorkUnit::new("WU-1", &base_sha, &base_sha).unwrap();
    wu1.candidate = format!("cand-{}", &base_sha[..8]);
    wu1.commits.push(vwl_core::work_unit::CommitEntry {
        sha: base_sha.clone(),
        role: "developer".into(),
        actor: node_dev.node_id.clone(),
    });
    ledger.append_work_unit(&wu1).unwrap();
    let wu2 = WorkUnit::new("WU-2", &sha2, &base_sha).unwrap();
    ledger.append_work_unit(&wu2).unwrap();

    RoleWorkLedgerStore::new(dir)
        .save_active(&RoleWorkLedger {
            ledger_id: "RWL-ACTIVE-1".into(),
            execution_id: exec.execution_id.clone(),
            work_unit_id: "WU-1".into(),
            candidate_commit: wu1.candidate.clone(),
            role_plan_id: "vwl.developer/v1".into(),
            role_plan_digest: "sha256:p".into(),
            docs_only: true,
            step_entries: vec![],
            waivers: vec![],
            archived_at: None,
        })
        .unwrap();

    ledger
        .append_proof(
            &Proof::new(
                &wu1.candidate,
                ProofType::Work,
                Verdict::Fail,
                "echo 1",
                None,
            )
            .unwrap(),
        )
        .unwrap();
    ledger
        .append_proof(&Proof::new(&sha2, ProofType::Work, Verdict::Pass, "echo 2", None).unwrap())
        .unwrap();
    ledger
        .append_decision(&Decision {
            subject: wu1.candidate.clone(),
            outcome: DecisionOutcome::Rejected,
            reason: "failed test".into(),
        })
        .unwrap();

    // NodeOperator assigned ONLY to node_dev sees WU-1 and exec, NOT unassigned WU-2 or exec_other!
    let node_op = CustomerPrincipal {
        actor_id: "op-9".into(),
        role: CustomerRole::NodeOperator,
        assigned_node_ids: vec![node_dev.node_id.clone()],
    };
    let op_proj = LedgerProjector::project(dir, &node_op, &LedgerTarget::Overview).unwrap();
    assert_eq!(op_proj.work_units.len(), 1);
    assert_eq!(op_proj.work_units[0].work_unit_id, "WU-1");
    assert_eq!(op_proj.work_units[0].decision_outcome, "REJECTED");
    assert_eq!(op_proj.work_units[0].passing_proofs, 0);
    assert_eq!(op_proj.work_units[0].failing_proofs, 1);
    assert_eq!(
        op_proj.work_units[0].active_role_ledgers,
        vec!["RWL-ACTIVE-1"]
    );
    assert_eq!(
        op_proj.work_units[0].execution_ids,
        vec![exec.execution_id.clone()]
    );
    assert_eq!(op_proj.executions.len(), 1);

    let ex_proj = LedgerProjector::project(
        dir,
        &node_op,
        &LedgerTarget::Execution(exec.execution_id.clone()),
    )
    .unwrap();
    assert_eq!(ex_proj.executions.len(), 1);
    assert_eq!(ex_proj.executions[0].execution_id, exec.execution_id);

    // Node reading via actor_id match (without assigned_node_ids)
    let self_node = CustomerPrincipal {
        actor_id: node_dev.node_id.clone(),
        role: CustomerRole::Node,
        assigned_node_ids: vec![],
    };
    assert_eq!(
        LedgerProjector::project(dir, &self_node, &LedgerTarget::Overview)
            .unwrap()
            .work_units
            .len(),
        1
    );

    // Filter checks across WorkUnit("WU-1"), Commit(sha2), Issue("GH-42")
    let admin = CustomerPrincipal {
        actor_id: "owner".into(),
        role: CustomerRole::OrgOwner,
        assigned_node_ids: vec![],
    };
    let wu1_only =
        LedgerProjector::project(dir, &admin, &LedgerTarget::WorkUnit("WU-1".into())).unwrap();
    assert_eq!(wu1_only.work_units.len(), 1);
    assert_eq!(wu1_only.work_units[0].work_unit_id, "WU-1");
    let c2_only =
        LedgerProjector::project(dir, &admin, &LedgerTarget::Commit(sha2.clone())).unwrap();
    assert_eq!(c2_only.work_units.len(), 1);
    assert_eq!(c2_only.work_units[0].work_unit_id, "WU-2");
    assert_eq!(c2_only.work_units[0].passing_proofs, 1);
    assert_eq!(c2_only.work_units[0].failing_proofs, 0);

    assert_eq!(
        LedgerProjector::project(dir, &admin, &LedgerTarget::Issue("GH-42".into()))
            .unwrap()
            .work_units
            .len(),
        1
    );
    assert_eq!(
        LedgerProjector::project(dir, &admin, &LedgerTarget::Project)
            .unwrap()
            .work_units
            .len(),
        2
    );
    assert_eq!(
        LedgerProjector::project(dir, &admin, &LedgerTarget::Timeline)
            .unwrap()
            .target,
        "timeline"
    );
    assert_eq!(
        LedgerProjector::project(dir, &admin, &LedgerTarget::Tree)
            .unwrap()
            .target,
        "tree"
    );
    assert!(
        LedgerProjector::project(dir, &admin, &LedgerTarget::Regression("NO-SUCH".into()))
            .unwrap()
            .regressions
            .is_empty()
    );

    // Exercise ALL CustomerRole & SupportLevel & SupportScope parser arms cleanly
    for (raw, expected) in [
        ("org-owner", CustomerRole::OrgOwner),
        ("org-admin", CustomerRole::OrgAdmin),
        ("project-admin", CustomerRole::ProjectAdmin),
        ("project-auditor", CustomerRole::ProjectAuditor),
        ("node-operator", CustomerRole::NodeOperator),
        ("node", CustomerRole::Node),
        ("vendor-support", CustomerRole::VendorSupport),
    ] {
        assert_eq!(CustomerRole::parse(raw).unwrap(), expected);
    }
    assert!(CustomerRole::parse("invalid-role").is_err());
    for (raw, expected) in [
        ("diagnostic", SupportLevel::Diagnostic),
        ("evidence", SupportLevel::Evidence),
        ("source", SupportLevel::Source),
    ] {
        assert_eq!(SupportLevel::parse(raw).unwrap(), expected);
    }
    assert!(SupportLevel::parse("full-repo").is_err());
    assert_eq!(
        SupportScope::parse("project"),
        SupportScope::ProjectDiagnostics
    );
    assert_eq!(
        SupportScope::parse("EX-123"),
        SupportScope::Execution("EX-123".into())
    );
    assert_eq!(
        SupportScope::parse("R-12"),
        SupportScope::Regression("R-12".into())
    );
    assert_eq!(
        SupportScope::parse("GH-88"),
        SupportScope::Issue("GH-88".into())
    );
    assert_eq!(
        SupportScope::parse("abcdef1234"),
        SupportScope::Commit("abcdef1234".into())
    );
    assert_eq!(
        SupportScope::parse("deadbe"),
        SupportScope::WorkUnit("deadbe".into())
    );
    assert_eq!(SupportScope::parse("EX-1").label(), "ex:EX-1");
    assert_eq!(SupportScope::parse("GH-1").label(), "issue:GH-1");
    assert_eq!(SupportScope::parse("abcdef1").label(), "commit:abcdef1");
    assert_eq!(
        SupportScope::parse("project").label(),
        "project:diagnostics"
    );

    // Diagnostic level excludes causal evidence slices & source snippets
    let diag_preview = SupportBundler::preview(
        dir,
        &admin,
        SupportScope::WorkUnit("WU-1".into()),
        SupportLevel::Diagnostic,
        &["config_example.rs".into()],
        now + 5,
    )
    .unwrap();
    assert!(diag_preview.bundle.evidence_work_units.is_empty());
    assert!(diag_preview.bundle.source_snippets.is_empty());

    // Tampered bundle containing raw secret MUST fail secret scan during export!
    let mut dirty = diag_preview;
    dirty
        .bundle
        .diagnostics
        .push("leaked=ghp_1234567890abcdefghijklmnopqrstuvwxyz".into());
    assert!(SupportBundler::export(dir, &dirty, true, None).is_err());
}
