use std::fs;
use tempfile::tempdir;
use vwl_core::{
    AutonomyMode, DoctorEngine, DoctorStatus, GitHubPrincipal, InitOptions, InitPipeline,
    NodeKeypair, PolicyPackageRegistry, ProjectPolicyExtensionConfig, RolePlan,
    SignedBasePolicyPackage, StepRequirement,
};

#[test]
fn test_signed_base_policy_packages_and_monotonic_project_extension() {
    let issuer = NodeKeypair::generate();
    let packages = PolicyPackageRegistry::ship_signed_base_packages(&issuer).unwrap();
    assert_eq!(packages.len(), 3);
    let ids: Vec<&str> = packages.iter().map(|p| p.package_id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["spec/default", "developer/default", "validator/default"]
    );

    for pkg in &packages {
        assert!(
            pkg.verify().unwrap(),
            "Base package {} must verify",
            pkg.package_id
        );
        assert_eq!(pkg.resolved_digest, pkg.compute_resolved_digest());
    }

    // Tampering a base package invalidates signature / digest
    let mut tampered = packages[1].clone();
    tampered.role_plan.steps.pop();
    assert!(!tampered.verify().unwrap());

    // Monotonic Project extension tightening developer/default (added gate + skill + challenger) SUCCEEDS
    let dev_pkg = &packages[1];
    let tighten_cfg = ProjectPolicyExtensionConfig {
        project_id: "horia-ai/vwl".to_string(),
        base_package_id: "developer/default".to_string(),
        added_gates: vec!["cargo-mutants-gate".to_string()],
        added_skills: vec!["tdd-mutation-testing".to_string()],
        require_challenger: true,
        remove_steps: vec![],
        weaken_steps: vec![],
        shadow_step_overrides: vec![],
    };
    let extended =
        PolicyPackageRegistry::apply_project_extension(dev_pkg, &tighten_cfg).expect("tighten ok");
    assert!(extended.steps.len() > dev_pkg.role_plan.steps.len());
    assert_ne!(extended.plan_digest(), dev_pkg.role_plan.plan_digest());
    assert!(extended
        .steps
        .iter()
        .any(|s| s.id == "gate:cargo-mutants-gate"));
    assert!(extended.steps.iter().any(|s| s.id == "challenger_required"));

    // Weakening a mandatory step MUST FAIL deterministically
    let weaken_cfg = ProjectPolicyExtensionConfig {
        project_id: "horia-ai/vwl".to_string(),
        base_package_id: "developer/default".to_string(),
        added_gates: vec![],
        added_skills: vec![],
        require_challenger: false,
        remove_steps: vec![],
        weaken_steps: vec![("tdd_red".to_string(), StepRequirement::Optional)],
        shadow_step_overrides: vec![],
    };
    assert!(PolicyPackageRegistry::apply_project_extension(dev_pkg, &weaken_cfg).is_err());

    // Deleting a mandatory step MUST FAIL deterministically
    let delete_cfg = ProjectPolicyExtensionConfig {
        remove_steps: vec!["tdd_green".to_string()],
        ..tighten_cfg.clone()
    };
    assert!(PolicyPackageRegistry::apply_project_extension(dev_pkg, &delete_cfg).is_err());

    // Shadowing a mandatory base step MUST FAIL deterministically
    let shadow_cfg = ProjectPolicyExtensionConfig {
        shadow_step_overrides: vec!["refactor_precommit".to_string()],
        ..tighten_cfg
    };
    assert!(PolicyPackageRegistry::apply_project_extension(dev_pkg, &shadow_cfg).is_err());

    // Verify base_by_id resolves default aliases cleanly
    assert_eq!(
        RolePlan::base_by_id("spec/default").unwrap().id,
        "vwl.spec/v1"
    );
    assert_eq!(
        RolePlan::base_by_id("developer/default").unwrap().id,
        "vwl.developer/v1"
    );
    assert_eq!(
        RolePlan::base_by_id("validator/default").unwrap().id,
        "vwl.validator_review/v1"
    );

    // Invalid signature on SignedBasePolicyPackage must be rejected on apply
    let mut bad_sig_pkg: SignedBasePolicyPackage = dev_pkg.clone();
    bad_sig_pkg.signature = "00".repeat(64);
    assert!(PolicyPackageRegistry::apply_project_extension(
        &bad_sig_pkg,
        &ProjectPolicyExtensionConfig {
            project_id: "horia-ai/vwl".to_string(),
            base_package_id: "developer/default".to_string(),
            added_gates: vec!["extra".to_string()],
            added_skills: vec![],
            require_challenger: false,
            remove_steps: vec![],
            weaken_steps: vec![],
            shadow_step_overrides: vec![],
        }
    )
    .is_err());

    // Mismatched base_package_id rejected; canonical role_plan.id accepted; unknown remove/shadow step does not falsely match
    assert!(PolicyPackageRegistry::apply_project_extension(
        dev_pkg,
        &ProjectPolicyExtensionConfig {
            project_id: "horia-ai/vwl".to_string(),
            base_package_id: "spec/default".to_string(),
            added_gates: vec![],
            added_skills: vec![],
            require_challenger: false,
            remove_steps: vec![],
            weaken_steps: vec![],
            shadow_step_overrides: vec![],
        }
    )
    .is_err());
    assert!(PolicyPackageRegistry::apply_project_extension(
        dev_pkg,
        &ProjectPolicyExtensionConfig {
            project_id: "horia-ai/vwl".to_string(),
            base_package_id: "vwl.developer/v1".to_string(),
            added_gates: vec!["extra-gate".to_string()],
            added_skills: vec![],
            require_challenger: false,
            remove_steps: vec!["unknown_step".to_string()],
            weaken_steps: vec![],
            shadow_step_overrides: vec!["unknown_shadow".to_string()],
        }
    )
    .is_ok());
}

#[test]
fn test_doctor_token_least_privilege_and_custody_warnings() {
    let temp = tempdir().unwrap();
    let repo_root = temp.path();

    std::process::Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(repo_root)
        .output()
        .unwrap();
    std::process::Command::new("git")
        .args(["config", "user.email", "doc@vwl.local"])
        .current_dir(repo_root)
        .output()
        .unwrap();
    std::process::Command::new("git")
        .args(["config", "user.name", "VWL Doc"])
        .current_dir(repo_root)
        .output()
        .unwrap();
    fs::write(repo_root.join("README.md"), "# Ext\n").unwrap();
    std::process::Command::new("git")
        .args(["add", "."])
        .current_dir(repo_root)
        .output()
        .unwrap();
    std::process::Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(repo_root)
        .output()
        .unwrap();

    InitPipeline::run(
        repo_root,
        &InitOptions {
            org_name: Some("horia-ai".to_string()),
            repo_name: Some("vwl-ext".to_string()),
            principal: GitHubPrincipal {
                github_user_id: 1,
                login: "horia-maintainer".to_string(),
                role: "ADMIN".to_string(),
                recorded_at: 1_735_200_000,
            },
            autonomy_mode: AutonomyMode::Assisted,
            force: false,
            install_hooks: true,
            now: 1_735_200_000,
        },
    )
    .unwrap();

    // Check DoctorEngine custody warning when recovery key lives locally on workspace disk
    let report = DoctorEngine::check(repo_root, 1_735_200_050).unwrap();
    assert_eq!(report.status, DoctorStatus::ReadyForGovernedWork);
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains("CUSTODY_WARNING")));

    // Check least-privilege token scope validator
    let overpriv = DoctorEngine::evaluate_token_scopes(&[
        "repo".to_string(),
        "admin:org".to_string(),
        "delete_repo".to_string(),
    ]);
    assert_eq!(overpriv.len(), 2);
    assert!(overpriv.iter().any(|w| w.contains("admin:org")));
    assert!(overpriv.iter().any(|w| w.contains("delete_repo")));

    let least_priv =
        DoctorEngine::evaluate_token_scopes(&["repo".to_string(), "read:org".to_string()]);
    assert!(least_priv.is_empty());
}
