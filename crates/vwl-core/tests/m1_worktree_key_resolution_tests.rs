use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::git::GitInspector;
use vwl_core::taxonomy::{Mode, NodeRegistryStore};

// The pre-commit hook runs tests with GIT_DIR/GIT_INDEX_FILE set; they must not leak into temp repos.
fn clear_git_env() {
    // Exercise the repo-local/main-checkout fallback, never the real per-user key home.
    std::env::set_var("VWL_HOME", "off");
    for var in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
    ] {
        std::env::remove_var(var);
    }
}

fn git(dir: &Path, args: &[&str]) {
    clear_git_env();
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {:?} failed", args);
}

fn setup_repo_with_linked_worktree() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf)
{
    clear_git_env();
    let temp = tempdir().unwrap();
    let main = temp.path().join("main");
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["config", "user.email", "t@example.com"]);
    git(&main, &["config", "user.name", "t"]);
    fs::write(main.join(".gitignore"), "*.key\n").unwrap();
    fs::write(main.join("README.md"), "x\n").unwrap();
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "init"]);
    let wt = temp.path().join("wt");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().unwrap(),
            "-b",
            "wt-branch",
        ],
    );
    (temp, main, wt)
}

#[test]
fn test_main_checkout_root_resolves_from_linked_worktree() {
    let (_t, main, wt) = setup_repo_with_linked_worktree();
    let from_wt = GitInspector::main_checkout_root(&wt).unwrap();
    let from_main = GitInspector::main_checkout_root(&main).unwrap();
    assert_eq!(
        from_wt.canonicalize().unwrap(),
        main.canonicalize().unwrap()
    );
    assert_eq!(
        from_main.canonicalize().unwrap(),
        main.canonicalize().unwrap()
    );
}

#[test]
fn test_registered_node_key_is_reusable_from_linked_worktree() {
    let (_t, main, wt) = setup_repo_with_linked_worktree();
    let registry = NodeRegistryStore::new(&main);
    let profile = registry
        .register_node("N1", Mode::Developer, vec![], "Dev", None, 1)
        .unwrap();
    let expected = registry.load_keypair(&profile.node_id).unwrap();

    // Public profile is tracked in git and present in the worktree; private key is not.
    let wt_nodes = wt.join(".vwl/nodes").join(&profile.node_id);
    fs::create_dir_all(&wt_nodes).unwrap();
    assert!(!wt_nodes.join("signing.key").exists());

    let wt_registry = NodeRegistryStore::new(&wt);
    let loaded = wt_registry.load_keypair(&profile.node_id).unwrap();
    assert_eq!(loaded.public_key_hex(), expected.public_key_hex());
}

#[test]
fn test_worktree_does_not_invent_key_for_unknown_node() {
    let (_t, _main, wt) = setup_repo_with_linked_worktree();
    let wt_registry = NodeRegistryStore::new(&wt);
    assert!(wt_registry.load_keypair("node-ed25519-unknown").is_err());
}
