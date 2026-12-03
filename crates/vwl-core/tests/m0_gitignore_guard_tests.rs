use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::key_custody::{ensure_private_material_ignored, tracked_private_material};

fn git(dir: &Path, args: &[&str]) {
    for var in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
    ] {
        std::env::remove_var(var);
    }
    assert!(Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap()
        .success());
}

fn repo_with_keys(dir: &Path) {
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.email", "t@example.com"]);
    git(dir, &["config", "user.name", "t"]);
    for p in [
        ".vwl/identity/node.key",
        ".vwl/nodes/node-1/signing.key",
        ".vwl/nodes/node-1/encryption.key",
        ".vwl/org/recovery_encryption.key",
    ] {
        let f = dir.join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, "SECRET").unwrap();
    }
    fs::create_dir_all(dir.join(".vwl/worktrees/T-1")).unwrap();
    fs::write(dir.join(".vwl/worktrees/T-1/file"), "x").unwrap();
    fs::write(dir.join(".vwl/nodes/node-1/profile.yaml"), "public: yes").unwrap();
}

#[test]
fn test_ensure_is_idempotent_preserves_user_rules_and_blocks_private_files() {
    let t = tempdir().unwrap();
    repo_with_keys(t.path());
    fs::write(t.path().join(".gitignore"), "target/\n# mine\n").unwrap();
    assert!(ensure_private_material_ignored(t.path()).unwrap());
    let first = fs::read_to_string(t.path().join(".gitignore")).unwrap();
    assert!(first.starts_with("target/\n# mine\n"));
    assert!(
        first.contains("*.key") && first.contains(".vwl/worktrees/") && first.contains(".vwl/org/")
    );
    assert!(
        !ensure_private_material_ignored(t.path()).unwrap(),
        "second run must be a no-op"
    );
    assert_eq!(
        first,
        fs::read_to_string(t.path().join(".gitignore")).unwrap()
    );

    git(t.path(), &["add", "-A"]);
    assert!(
        tracked_private_material(t.path()).is_empty(),
        "{:?}",
        tracked_private_material(t.path())
    );
    let out = Command::new("git")
        .args(["ls-files"])
        .current_dir(t.path())
        .output()
        .unwrap();
    let files = String::from_utf8_lossy(&out.stdout);
    assert!(
        files.contains("profile.yaml"),
        "public node profile stays tracked: {files}"
    );
    assert!(
        !files.contains("worktrees") && !files.contains(".key"),
        "{files}"
    );
}

#[test]
fn test_tracked_private_keys_are_detected() {
    let t = tempdir().unwrap();
    repo_with_keys(t.path());
    git(t.path(), &["add", "-A"]);
    let leaked = tracked_private_material(t.path());
    assert!(
        leaked.iter().any(|p| p.ends_with("signing.key")),
        "{leaked:?}"
    );
    assert!(leaked
        .iter()
        .any(|p| p.ends_with("recovery_encryption.key")));
}
