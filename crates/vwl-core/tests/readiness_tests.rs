use std::fs;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::{
    AutonomyMode, CapabilityScope, DoctorEngine, DoctorStatus, GitHubPrincipal, InitOptions,
    InitPipeline, KeyDomain, KeyEnvelope,
};

fn init_clean_rust_repo(dir: &std::path::Path) {
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "t@vwl.local"])
        .current_dir(dir)
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL"])
        .current_dir(dir)
        .output()
        .unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/lib.rs"), "pub fn ok() -> bool { true }\n").unwrap();
    Command::new("git")
        .args(["add", "."])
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
fn test_init_pipeline_idempotency_v63_bindings_zero_funds_and_doctor_12_predicates() {
    let temp = tempdir().unwrap();
    init_clean_rust_repo(temp.path());

    let opts = InitOptions {
        org_name: Some("horia-ai".to_string()),
        repo_name: Some("demo".to_string()),
        principal: GitHubPrincipal {
            github_user_id: 1001,
            login: "trifan".to_string(),
            role: "owner".to_string(),
            recorded_at: 1_700_000_000,
        },
        autonomy_mode: AutonomyMode::Assisted,
        force: false,
        install_hooks: false,
        now: 1_700_000_010,
    };

    // 1. Run /init pipeline -> leaves crypto envelopes, queues, bindings, IAC, zero financial side effects
    let init1 = InitPipeline::run(temp.path(), &opts).expect("init pipeline succeeds");
    assert_eq!(init1.bindings.org_id, "org:horia-ai");
    assert_eq!(init1.bindings.repo_id, "repo:horia-ai/demo");
    assert!(!init1.bindings.github_projection_is_authority);
    assert_eq!(init1.bindings.economic_profile.funds_moved, 0);
    assert_eq!(init1.bindings.autonomy_mode, AutonomyMode::Assisted);
    assert!(init1.bindings.node_eligible);
    assert!(init1
        .bindings
        .capability_scopes
        .contains(&CapabilityScope::ProjectWork));

    let envs = KeyEnvelope::load_for_project(temp.path(), &init1.bindings.project_id).unwrap();
    assert!(envs
        .iter()
        .any(|e| e.recipient_domain == KeyDomain::OrgRecovery));
    assert!(envs
        .iter()
        .any(|e| e.recipient_domain == KeyDomain::NodeEncryption));

    // Zero plaintext PDK stored in .vwl
    assert!(!temp.path().join(".vwl/pdk.key").exists());
    assert!(temp.path().join(".vwl/github_iac_plan.yaml").exists());

    // 2. Re-running /init is idempotent (preserves project_id & recovery envelope!)
    let init2 = InitPipeline::run(temp.path(), &opts).expect("idempotent re-init");
    assert_eq!(init2.bindings.project_id, init1.bindings.project_id);

    // 3. `/doctor` checks all 12 readiness predicates -> READY_FOR_GOVERNED_WORK
    let report = DoctorEngine::check(temp.path(), 1_700_000_050).expect("doctor run");
    assert_eq!(report.status, DoctorStatus::ReadyForGovernedWork);
    assert_eq!(report.status.label(), "READY_FOR_GOVERNED_WORK");
    assert_eq!(report.predicates.len(), 12);
    assert!(report.predicates.iter().all(|p| p.passed));

    // 4. Plaintext pdk.key leak fails CryptoSuite/PDK; missing IaC plan fails GitHub required checks;
    //    re-init restores IaC plan without overwriting existing project/keys.
    fs::write(temp.path().join(".vwl/pdk.key"), "plaintext-leak").unwrap();
    fs::remove_file(temp.path().join(".vwl/github_iac_plan.yaml")).unwrap();
    let degraded = DoctorEngine::check(temp.path(), 1_700_000_060).unwrap();
    assert_eq!(degraded.status, DoctorStatus::NotReady);
    assert!(
        !degraded
            .predicates
            .iter()
            .find(|p| p.name == "CryptoSuite/PDK")
            .unwrap()
            .passed
    );
    assert!(
        !degraded
            .predicates
            .iter()
            .find(|p| p.name == "GitHub required checks")
            .unwrap()
            .passed
    );

    fs::remove_file(temp.path().join(".vwl/pdk.key")).unwrap();
    let restored = InitPipeline::run(temp.path(), &opts).expect("re-init restores IaC plan");
    assert_eq!(restored.bindings.project_id, init1.bindings.project_id);
    assert_eq!(
        DoctorEngine::check(temp.path(), 1_700_000_070)
            .unwrap()
            .status,
        DoctorStatus::ReadyForGovernedWork
    );

    // 5. Removing Org recovery key fails Recovery predicate explicitly!
    fs::remove_file(temp.path().join(".vwl/org/recovery_encryption.key")).unwrap();
    let bad_report = DoctorEngine::check(temp.path(), 1_700_000_075).expect("doctor degraded run");
    assert_eq!(bad_report.status, DoctorStatus::NotReady);
    let recovery_pred = bad_report
        .predicates
        .iter()
        .find(|p| p.name == "Recovery")
        .unwrap();
    assert!(!recovery_pred.passed);

    // 6. Fresh repo with repo_name = None infers directory name cleanly;
    //    uninitialized repo fails DoctorEngine cleanly; projection_is_authority=true & node_eligible=false fail predicates!
    let empty_dir = tempdir().unwrap();
    let empty_doc = DoctorEngine::check(empty_dir.path(), 1_700_000_079).unwrap();
    assert_eq!(empty_doc.status, DoctorStatus::NotReady);
    assert!(
        !empty_doc
            .predicates
            .iter()
            .find(|p| p.name == "Node eligibility")
            .unwrap()
            .passed
    );

    let temp2 = tempdir().unwrap();
    init_clean_rust_repo(temp2.path());
    let mut inferred_opts = opts;
    inferred_opts.org_name = None;
    inferred_opts.repo_name = None;
    let inferred = InitPipeline::run(temp2.path(), &inferred_opts).expect("inferred init");
    let expected_dir = temp2.path().file_name().unwrap().to_str().unwrap();
    assert_eq!(
        inferred.bindings.repo_id,
        format!("repo:local-org/{}", expected_dir)
    );

    let mut bad_bindings = inferred.bindings.clone();
    bad_bindings.github_projection_is_authority = true;
    bad_bindings.node_eligible = false;
    bad_bindings.save(temp2.path()).unwrap();
    fs::write(temp2.path().join(".vwl/git_policy.yaml"), "invalid: [yaml").unwrap();
    fs::write(temp2.path().join(".vwl/gates.yaml"), "invalid: [yaml").unwrap();
    let corrupted_doc = DoctorEngine::check(temp2.path(), 1_700_000_081).unwrap();
    assert_eq!(corrupted_doc.status, DoctorStatus::NotReady);
    assert!(
        !corrupted_doc
            .predicates
            .iter()
            .find(|p| p.name == "Triage/Spec/Develop/Review")
            .unwrap()
            .passed
    );
    assert!(
        !corrupted_doc
            .predicates
            .iter()
            .find(|p| p.name == "GitHub required checks")
            .unwrap()
            .passed
    );
    assert!(
        !corrupted_doc
            .predicates
            .iter()
            .find(|p| p.name == "Node eligibility")
            .unwrap()
            .passed
    );
    assert!(
        !corrupted_doc
            .predicates
            .iter()
            .find(|p| p.name == "Claims/CAS/fencing")
            .unwrap()
            .passed
    );
}
