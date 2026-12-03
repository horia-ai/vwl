use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use tempfile::tempdir;
use vwl_core::credential_store::{select_store, StoreKind};
use vwl_core::key_custody::{
    backup_keys, key_status, migrate_to_key_home, project_keys_dir, read_key_bytes, restore_keys,
};
use vwl_core::taxonomy::{Mode, NodeRegistryStore};

// VWL_CREDENTIAL_STORE / VWL_HOME are process-global; serialize.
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
    fs::write(main.join("a"), "x").unwrap();
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "init"]);
    main
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(rd) = fs::read_dir(p) {
            for e in rd.flatten() {
                let q = e.path();
                if q.is_dir() {
                    walk(&q, out)
                } else {
                    out.push(q)
                }
            }
        }
    }
    walk(root, &mut out);
    out
}

#[test]
fn test_private_keys_go_to_the_secure_store_and_never_to_repo_or_key_home_files() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = tempdir().unwrap();
    let store_dir = t.path().join("secure");
    std::env::set_var("VWL_HOME", t.path().join("home"));
    std::env::set_var(
        "VWL_CREDENTIAL_STORE",
        format!("dir:{}", store_dir.display()),
    );
    let main = repo(t.path());
    let reg = NodeRegistryStore::new(&main);
    let p = reg
        .register_node("N1", Mode::Developer, vec![], "Dev", None, 1)
        .unwrap();

    let in_store = files_under(&store_dir);
    assert!(
        in_store
            .iter()
            .any(|f| f.to_string_lossy().contains("signing.key")),
        "{in_store:?}"
    );
    assert!(
        in_store
            .iter()
            .any(|f| f.to_string_lossy().contains("encryption.key")),
        "{in_store:?}"
    );
    // No private key files in the repo or the file key home.
    let repo_keys: Vec<_> = files_under(&main.join(".vwl"))
        .into_iter()
        .filter(|f| f.extension().is_some_and(|e| e == "key"))
        .collect();
    assert!(
        repo_keys.is_empty(),
        "private keys under .vwl: {repo_keys:?}"
    );
    let home_keys = project_keys_dir(&main)
        .map(|d| files_under(&d))
        .unwrap_or_default();
    assert!(
        home_keys.is_empty(),
        "private keys in file key home: {home_keys:?}"
    );
    // Public profile stays in the repo; signing still works through the store.
    assert!(main
        .join(".vwl/nodes")
        .join(&p.node_id)
        .join("profile.yaml")
        .exists());
    assert!(reg.load_keypair(&p.node_id).is_ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for f in &in_store {
            assert_eq!(
                fs::metadata(f).unwrap().permissions().mode() & 0o777,
                0o600,
                "{f:?}"
            );
        }
    }
    std::env::remove_var("VWL_CREDENTIAL_STORE");
}

#[test]
fn test_each_node_has_its_own_namespace_and_epoch_account() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = tempdir().unwrap();
    std::env::set_var("VWL_HOME", t.path().join("home"));
    std::env::set_var(
        "VWL_CREDENTIAL_STORE",
        format!("dir:{}", t.path().join("secure").display()),
    );
    let main = repo(t.path());
    let reg = NodeRegistryStore::new(&main);
    let a = reg
        .register_node("N1", Mode::Developer, vec![], "A", None, 1)
        .unwrap();
    let b = reg
        .register_node("N2", Mode::Validator, vec![], "B", None, 1)
        .unwrap();
    let ka = read_key_bytes(&main, &format!("nodes/{}/signing.key", a.node_id)).unwrap();
    let kb = read_key_bytes(&main, &format!("nodes/{}/signing.key", b.node_id)).unwrap();
    assert_ne!(ka, kb, "nodes must not share keys");
    // Asking for a node's key never falls back to another node's.
    assert!(read_key_bytes(&main, "nodes/node-ed25519-unknown/signing.key").is_none());
    std::env::remove_var("VWL_CREDENTIAL_STORE");
}

#[test]
fn test_file_backend_is_reported_as_dev_only_and_store_backend_as_secure() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = tempdir().unwrap();
    std::env::set_var("VWL_HOME", t.path().join("home"));
    let main = repo(t.path());
    std::env::set_var("VWL_CREDENTIAL_STORE", "file");
    let file_store = select_store(&main);
    assert_eq!(file_store.kind(), StoreKind::File);
    assert!(!file_store.is_secure());
    NodeRegistryStore::new(&main)
        .register_node("N1", Mode::Developer, vec![], "A", None, 1)
        .unwrap();
    let st = key_status(&main);
    assert!(
        st.warnings
            .iter()
            .any(|w| w.contains("dev-only") || w.contains("development")),
        "{:?}",
        st.warnings
    );
    assert_eq!(st.backend, "file (dev-only fallback)");

    std::env::set_var(
        "VWL_CREDENTIAL_STORE",
        format!("dir:{}", t.path().join("secure").display()),
    );
    let s = select_store(&main);
    assert!(s.is_secure());
    assert_eq!(
        key_status(&main).backend,
        format!("secure-store ({})", s.label())
    );
    std::env::remove_var("VWL_CREDENTIAL_STORE");
}

#[test]
fn test_migrate_moves_file_keys_into_the_secure_store_and_can_purge_files() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = tempdir().unwrap();
    std::env::set_var("VWL_HOME", t.path().join("home"));
    let main = repo(t.path());
    std::env::set_var("VWL_CREDENTIAL_STORE", "file");
    let reg = NodeRegistryStore::new(&main);
    let p = reg
        .register_node("N1", Mode::Developer, vec![], "A", None, 1)
        .unwrap();
    let before = reg.load_keypair(&p.node_id).unwrap().public_key_hex();
    migrate_to_key_home(&main).unwrap();

    let secure = t.path().join("secure");
    std::env::set_var("VWL_CREDENTIAL_STORE", format!("dir:{}", secure.display()));
    let moved = vwl_core::key_custody::migrate_to_secure_store(&main, true).unwrap();
    assert!(moved.iter().any(|m| m.contains("signing.key")), "{moved:?}");
    assert!(files_under(&secure)
        .iter()
        .any(|f| f.to_string_lossy().contains("signing.key")));
    // Purge removed the plaintext copies (repo-local and key home) and signing still works.
    let leftovers: Vec<_> = files_under(&main.join(".vwl"))
        .into_iter()
        .filter(|f| f.extension().is_some_and(|e| e == "key"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert!(project_keys_dir(&main)
        .map(|d| files_under(&d).is_empty())
        .unwrap_or(true));
    assert_eq!(
        NodeRegistryStore::new(&main)
            .load_keypair(&p.node_id)
            .unwrap()
            .public_key_hex(),
        before
    );
    std::env::remove_var("VWL_CREDENTIAL_STORE");
}

#[test]
fn test_backup_and_restore_work_with_keys_that_only_exist_in_the_secure_store() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = tempdir().unwrap();
    std::env::set_var("VWL_HOME", t.path().join("home"));
    std::env::set_var(
        "VWL_CREDENTIAL_STORE",
        format!("dir:{}", t.path().join("secure").display()),
    );
    let main = repo(t.path());
    let p = NodeRegistryStore::new(&main)
        .register_node("N1", Mode::Developer, vec![], "A", None, 1)
        .unwrap();
    let rel = format!("nodes/{}/signing.key", p.node_id);
    let secret = read_key_bytes(&main, &rel).unwrap();
    let out = t.path().join("bundle");
    assert!(backup_keys(&main, "correct horse battery", &out).unwrap() >= 2);

    // New machine: empty store, fresh clone.
    std::env::set_var(
        "VWL_CREDENTIAL_STORE",
        format!("dir:{}", t.path().join("secure2").display()),
    );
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
    assert!(read_key_bytes(&clone, &rel).is_none());
    restore_keys(&clone, "correct horse battery", &out).unwrap();
    assert_eq!(read_key_bytes(&clone, &rel).unwrap(), secret);
    assert!(files_under(&t.path().join("secure2"))
        .iter()
        .any(|f| f.to_string_lossy().contains("signing.key")));
    std::env::remove_var("VWL_CREDENTIAL_STORE");
}
