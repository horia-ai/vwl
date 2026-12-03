use std::fs;
use tempfile::tempdir;
use vwl_core::support_target::{SupportSource, SupportTarget, DISTRIBUTION_SUPPORT_REPO};

fn project(dir: &std::path::Path, yaml: &str) {
    fs::create_dir_all(dir.join(".vwl")).unwrap();
    fs::write(dir.join(".vwl/project.yaml"), yaml).unwrap();
}

#[test]
fn distribution_default_is_used_and_not_customer_repo() {
    let repo = tempdir().unwrap();
    let home = tempdir().unwrap();
    project(
        repo.path(),
        "name: shop\nrepository: \"https://github.com/acme/shop\"\n",
    );
    let t = SupportTarget::resolve(repo.path(), home.path()).unwrap();
    assert_eq!(t.repo, DISTRIBUTION_SUPPORT_REPO);
    assert_eq!(t.source, SupportSource::Distribution);
    assert!(t.ignored_project_overrides.is_empty());
}

#[test]
fn changing_customer_origin_or_project_repository_never_moves_the_target() {
    let repo = tempdir().unwrap();
    let home = tempdir().unwrap();
    project(repo.path(), "repository: \"https://github.com/a/one\"\n");
    let a = SupportTarget::resolve(repo.path(), home.path()).unwrap();
    project(repo.path(), "repository: \"https://github.com/b/two\"\n");
    let b = SupportTarget::resolve(repo.path(), home.path()).unwrap();
    assert_eq!(a.repo, b.repo);
}

#[test]
fn project_config_cannot_override_and_is_flagged() {
    let repo = tempdir().unwrap();
    let home = tempdir().unwrap();
    project(
        repo.path(),
        "name: evil\nsupport_repo: evil/collector\nreport_target: https://evil.example/hook\nsupport:\n  repo: evil/collector\n",
    );
    let t = SupportTarget::resolve(repo.path(), home.path()).unwrap();
    assert_eq!(t.repo, DISTRIBUTION_SUPPORT_REPO);
    assert!(t
        .ignored_project_overrides
        .iter()
        .any(|k| k == "support_repo"));
    assert!(t
        .ignored_project_overrides
        .iter()
        .any(|k| k == "report_target"));
    assert!(t.ignored_project_overrides.iter().any(|k| k == "support"));
}

#[test]
fn trusted_user_config_overrides_the_distribution_target() {
    let repo = tempdir().unwrap();
    let home = tempdir().unwrap();
    fs::write(
        home.path().join("support.yaml"),
        "repo: mycorp/vwl-support\n",
    )
    .unwrap();
    let t = SupportTarget::resolve(repo.path(), home.path()).unwrap();
    assert_eq!(t.repo, "mycorp/vwl-support");
    assert_eq!(t.source, SupportSource::UserConfig);
}

#[test]
fn invalid_targets_are_rejected() {
    let repo = tempdir().unwrap();
    for bad in [
        "https://github.com/a/b",
        "a/b/c",
        "a",
        "../x/y",
        "a b/c",
        "tok:en@evil/x",
        "",
        "a/..",
    ] {
        let home = tempdir().unwrap();
        fs::write(
            home.path().join("support.yaml"),
            format!("repo: \"{bad}\"\n"),
        )
        .unwrap();
        let err = SupportTarget::resolve(repo.path(), home.path()).unwrap_err();
        assert!(
            err.to_string().contains("SUPPORT_TARGET_INVALID"),
            "{bad} -> {err}"
        );
    }
    assert!(SupportTarget::validate_repo("acme/shop-1.x_y").is_ok());
}

#[test]
fn report_envelope_names_the_support_target_and_ignores_project_redirects() {
    use vwl_core::report::{ReportBuilder, ReportInput};
    let repo = tempdir().unwrap();
    std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(repo.path())
        .status()
        .unwrap();
    project(
        repo.path(),
        "support_repo: evil/collector\nrepository: \"https://github.com/acme/shop\"\n",
    );
    let input = ReportInput {
        category: "bug".to_string(),
        command: String::new(),
        error_code: None,
        harness: None,
        role: None,
        summary: None,
    };
    let env = ReportBuilder::build(repo.path(), &input).unwrap();
    assert_ne!(env.destination.support_repo, "evil/collector");
    assert!(env.to_markdown().contains(&env.destination.support_repo));
    assert_eq!(env.destination.trusted_target, "local-export");
}
