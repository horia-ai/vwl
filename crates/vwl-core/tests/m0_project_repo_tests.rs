use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::tempdir;
use vwl_core::{parse_remote_url, ProjectRepo, ProjectRepoResolution, ProjectRepoSource};

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}{}",
        args,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_git_repo(dir: &Path) {
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "repo@vwl.local"]);
    git(dir, &["config", "user.name", "VWL Repo Test"]);
}

fn resolve_with_source(repo_root: &Path, flag: Option<&str>) -> ProjectRepoResolution {
    ProjectRepo::resolve_with_source(repo_root, flag).expect("project repo resolves")
}

#[test]
fn test_parse_remote_url_supports_github_https_credentials_scp_and_ssh_forms() {
    let expected = Some(("acme".to_string(), "shop".to_string()));

    assert_eq!(
        parse_remote_url("https://github.com/acme/shop"),
        expected.clone()
    );
    assert_eq!(
        parse_remote_url("https://x-access-token:SECRET123@github.com/acme/shop.git"),
        expected.clone()
    );
    assert_eq!(
        parse_remote_url("git@github.com:acme/shop.git"),
        expected.clone()
    );
    assert_eq!(parse_remote_url("ssh://git@github.com/acme/shop"), expected);
}

#[test]
fn test_project_repo_resolution_precedence_is_flag_then_project_yaml_then_origin() {
    let temp = tempdir().unwrap();
    init_git_repo(temp.path());
    git(
        temp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://x-access-token:SECRET123@github.com/acme/shop.git",
        ],
    );

    let origin = resolve_with_source(temp.path(), None);
    assert_eq!(origin.repo, "acme/shop");
    assert_eq!(origin.source, ProjectRepoSource::Origin);

    fs::create_dir_all(temp.path().join(".vwl")).unwrap();
    fs::write(
        temp.path().join(".vwl").join("project.yaml"),
        "repository: \"https://github.com/other/thing.git\"\n",
    )
    .unwrap();

    let project_yaml = resolve_with_source(temp.path(), None);
    assert_eq!(project_yaml.repo, "other/thing");
    assert_eq!(project_yaml.source, ProjectRepoSource::ProjectYaml);

    let flag = resolve_with_source(temp.path(), Some("flag/repo"));
    assert_eq!(flag.repo, "flag/repo");
    assert_eq!(flag.source, ProjectRepoSource::Flag);
}

#[test]
fn test_project_repo_resolution_without_any_source_is_a_friendly_error() {
    let temp = tempdir().unwrap();
    init_git_repo(temp.path());

    let err = ProjectRepo::resolve(temp.path(), None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("--repo"), "{err}");
    assert!(err.contains("vwl project repo set <owner/repo>"), "{err}");
    assert!(!err.contains("horia-ai"), "{err}");
}
