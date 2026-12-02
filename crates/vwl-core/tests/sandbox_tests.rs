use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use tempfile::tempdir;
use vwl_core::sandbox::{
    GitPublicationMode, NetworkPolicy, SandboxDriver, SandboxProfile, TreeStabilityGuard,
};

#[test]
fn test_sandbox_profile_containment_env_scrubbing_and_command_policy() {
    let dir = tempdir().unwrap();
    let repo_root = dir.path().to_path_buf();
    let worktree = repo_root.join(".vwl").join("worktrees").join("WU-SBX-1");
    fs::create_dir_all(worktree.join("src")).unwrap();

    let profile = SandboxProfile::new(
        "SBX-1",
        repo_root.clone(),
        worktree.clone(),
        vec![repo_root.join("docs")],
        NetworkPolicy::Disabled,
        vec!["cargo test".to_string(), "npm test".to_string()],
        SandboxDriver::IsolatedWorktree,
        GitPublicationMode::VwlNative,
    )
    .unwrap();

    assert_eq!(profile.compute_digest().len(), 64);

    // 1. Inside-worktree write passes; parent traversal / host / read-only / .vwl internal paths fail
    assert!(profile
        .validate_write_path(&worktree.join("src/lib.rs"))
        .is_ok());
    assert!(profile
        .validate_write_path(&PathBuf::from("src/main.rs"))
        .is_ok());

    let outside_err = profile
        .validate_write_path(&repo_root.join("README.md"))
        .unwrap_err()
        .to_string();
    assert!(outside_err.contains("INTEGRITY_FAILURE"));

    let traversal_err = profile
        .validate_write_path(&PathBuf::from("../../etc/passwd"))
        .unwrap_err()
        .to_string();
    assert!(traversal_err.contains("INTEGRITY_FAILURE"));

    let vwl_internal_err = profile
        .validate_write_path(&worktree.join(".vwl/nodes/node1/signing.key"))
        .unwrap_err()
        .to_string();
    assert!(vwl_internal_err.contains("INTEGRITY_FAILURE"));

    // 2. Ambient GitHub credentials MUST be scrubbed from sandboxed child environment
    let mut env_vars = HashMap::new();
    env_vars.insert("GH_TOKEN".to_string(), "ghp_secret".to_string());
    env_vars.insert("GITHUB_TOKEN".to_string(), "ghs_secret".to_string());
    env_vars.insert(
        "ATRIFAN_GITHUB_PAT_TOKEN".to_string(),
        "pat_secret".to_string(),
    );
    env_vars.insert("PATH".to_string(), "/usr/bin".to_string());
    env_vars.insert("VWL_SANDBOX_ID".to_string(), "SBX-1".to_string());

    let scrubbed = profile.scrub_environment(&env_vars);
    assert!(!scrubbed.contains_key("GH_TOKEN"));
    assert!(!scrubbed.contains_key("GITHUB_TOKEN"));
    assert!(!scrubbed.contains_key("ATRIFAN_GITHUB_PAT_TOKEN"));
    assert_eq!(scrubbed.get("PATH").map(String::as_str), Some("/usr/bin"));
    assert_eq!(
        scrubbed.get("VWL_SANDBOX_ID").map(String::as_str),
        Some("SBX-1")
    );

    // 3. Command policy blocks `gh pr create` / `git push` under VwlNative with PR_CREATION_NOT_PERMITTED
    assert!(profile.validate_command("cargo test -p vwl-core").is_ok());
    assert!(profile.validate_command("rm -rf /").is_err());
    let pr_err = profile
        .validate_command("gh pr create --title test")
        .unwrap_err()
        .to_string();
    assert!(pr_err.contains("PR_CREATION_NOT_PERMITTED"));

    let push_err = profile
        .validate_command("git push origin main")
        .unwrap_err()
        .to_string();
    assert!(push_err.contains("PR_CREATION_NOT_PERMITTED"));
}

#[test]
fn test_tree_stability_guard_detects_post_gate_tree_mutation() {
    let dir = tempdir().unwrap();
    let worktree = dir.path().join("wt");
    fs::create_dir_all(&worktree).unwrap();
    fs::write(worktree.join("lib.rs"), "pub fn v1() -> i32 { 1 }\n").unwrap();

    let guard = TreeStabilityGuard::capture(&worktree).unwrap();
    assert_eq!(guard.baseline_digest().len(), 64);
    assert!(guard.verify_unchanged().is_ok());

    // Tamper tree post-gate -> must fail deterministically with EVIDENCE_FAILURE
    fs::write(worktree.join("lib.rs"), "pub fn v1() -> i32 { 999 }\n").unwrap();
    let err = guard.verify_unchanged().unwrap_err().to_string();
    assert!(err.contains("EVIDENCE_FAILURE"));

    // Empty sandbox_id, empty command, missing workspace, read-only mount inside workspace, and exact command match
    assert!(SandboxProfile::new(
        "",
        dir.path().to_path_buf(),
        worktree.clone(),
        vec![],
        NetworkPolicy::Disabled,
        vec![],
        SandboxDriver::ContainerDocker,
        GitPublicationMode::GithubPrCompat
    )
    .is_err());

    let p_ro = SandboxProfile::new(
        "SBX-RO",
        dir.path().to_path_buf(),
        worktree.clone(),
        vec![worktree.join("locked")],
        NetworkPolicy::RestrictedAllowedHosts(vec!["crates.io".to_string()]),
        vec!["cargo test".to_string()],
        SandboxDriver::ContainerPodman,
        GitPublicationMode::GithubPrCompat,
    )
    .unwrap();
    assert!(p_ro
        .validate_write_path(&worktree.join("locked/f.txt"))
        .is_err());
    assert!(p_ro.validate_command("").is_err());
    assert!(p_ro.validate_command("cargo test").is_ok());
    assert!(TreeStabilityGuard::capture(&dir.path().join("missing")).is_err());
}
