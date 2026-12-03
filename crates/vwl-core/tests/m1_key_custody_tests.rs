use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use tempfile::tempdir;
use vwl_core::key_custody::{
    backup_keys, find_key, key_status, migrate_to_key_home, project_keys_dir, restore_keys,
};
use vwl_core::taxonomy::{Mode, NodeRegistryStore};

// VWL_HOME is process-global; serialize the tests that set it.
static ENV_LOCK: Mutex<()> = Mutex::new(());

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

fn repo(root: &Path) -> PathBuf {
    let main = root.join("main");
    fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["config", "user.email", "t@example.com"]);
    git(&main, &["config", "user.name", "t"]);
    fs::write(main.join(".gitignore"), "*.key\n").unwrap();
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "init"]);
    main
}

#[test]
fn test_registered_keys_live_in_permanent_key_home_with_owner_only_perms() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = tempdir().unwrap();
    std::env::set_var("VWL_HOME", t.path().join("home"));
    let main = repo(t.path());
    let profile = NodeRegistryStore::new(&main)
        .register_node("N1", Mode::Developer, vec![], "Dev", None, 1)
        .unwrap();
    let rel = format!("nodes/{}/signing.key", profile.node_id);
    let in_home = project_keys_dir(&main).unwrap().join(&rel);
    assert!(in_home.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&in_home).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    // Survives deletion of the repo-local copy and is found first.
    let _ = fs::remove_file(
        main.join(".vwl/nodes")
            .join(&profile.node_id)
            .join("signing.key"),
    );
    assert_eq!(find_key(&main, &rel).unwrap(), in_home);
    assert!(NodeRegistryStore::new(&main)
        .load_keypair(&profile.node_id)
        .is_ok());
}

#[test]
fn test_key_home_is_shared_by_a_second_worktree_and_a_fresh_clone() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = tempdir().unwrap();
    std::env::set_var("VWL_HOME", t.path().join("home"));
    let main = repo(t.path());
    let profile = NodeRegistryStore::new(&main)
        .register_node("N1", Mode::Developer, vec![], "Dev", None, 1)
        .unwrap();
    let wt = t.path().join("wt");
    git(
        &main,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "w"],
    );
    let clone = t.path().join("clone");
    git(
        t.path(),
        &[
            "clone",
            "-q",
            main.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    let expected = NodeRegistryStore::new(&main)
        .load_keypair(&profile.node_id)
        .unwrap();
    for dir in [&wt, &clone] {
        let kp = NodeRegistryStore::new(dir)
            .load_keypair(&profile.node_id)
            .unwrap();
        assert_eq!(kp.public_key_hex(), expected.public_key_hex());
    }
}

#[test]
fn test_migrate_copies_repo_only_keys_and_status_reports_them() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = tempdir().unwrap();
    let main = repo(t.path());
    std::env::set_var("VWL_HOME", "off");
    let profile = NodeRegistryStore::new(&main)
        .register_node("N1", Mode::Developer, vec![], "Dev", None, 1)
        .unwrap();
    std::env::set_var("VWL_HOME", t.path().join("home"));
    let before = key_status(&main);
    assert!(before.entries.iter().all(|e| e.in_repo_only));
    assert!(before.warnings.iter().any(|w| w.contains("migrate")));
    let migrated = migrate_to_key_home(&main).unwrap();
    assert!(migrated.iter().any(|r| r.contains(&profile.node_id)));
    let after = key_status(&main);
    assert!(after.entries.iter().all(|e| e.in_key_home));
    assert!(migrate_to_key_home(&main).unwrap().is_empty());
}

#[test]
fn test_backup_is_encrypted_and_restores_into_a_fresh_key_home() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = tempdir().unwrap();
    std::env::set_var("VWL_HOME", t.path().join("home"));
    let main = repo(t.path());
    let profile = NodeRegistryStore::new(&main)
        .register_node("N1", Mode::Developer, vec![], "Dev", None, 1)
        .unwrap();
    let secret = fs::read_to_string(
        project_keys_dir(&main)
            .unwrap()
            .join(format!("nodes/{}/signing.key", profile.node_id)),
    )
    .unwrap();
    let out = t.path().join("keys.vwlbackup");
    let n = backup_keys(&main, "correct horse battery", &out).unwrap();
    assert!(n >= 2);
    assert!(!fs::read_to_string(&out).unwrap().contains(secret.trim()));
    assert!(backup_keys(&main, "short", &out).is_err());

    // New machine: empty key home, no repo-local keys (fresh clone).
    std::env::set_var("VWL_HOME", t.path().join("home2"));
    let clone = t.path().join("clone");
    git(
        t.path(),
        &[
            "clone",
            "-q",
            main.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    assert!(restore_keys(&clone, "wrong passphrase!", &out).is_err());
    let restored = restore_keys(&clone, "correct horse battery", &out).unwrap();
    assert!(restored.iter().any(|r| r.ends_with("signing.key")));
    let kp = NodeRegistryStore::new(&clone)
        .load_keypair(&profile.node_id)
        .unwrap();
    assert_eq!(kp.to_hex(), secret.trim());
    // Restore never overwrites existing keys.
    assert!(restore_keys(&clone, "correct horse battery", &out)
        .unwrap()
        .is_empty());
}
