use std::sync::Mutex;
use tempfile::tempdir;
use vwl_core::factory::GatesManifest;

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Gates run from a git pre-commit hook inherit GIT_DIR/GIT_INDEX_FILE; in a linked worktree these
/// are absolute and let tests that call `git init/config/commit` corrupt the real repository.
#[test]
fn test_gates_do_not_inherit_hook_git_environment() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let manifest: GatesManifest = serde_yaml::from_str(
        r#"
version: '1.0'
project: t
languages: [rust]
gates:
- name: env-clean
  plane: deterministic
  command: 'test -z "$GIT_DIR" && test -z "$GIT_INDEX_FILE" && test -z "$GIT_WORK_TREE"'
  precommit: true
  timeout_secs: 10
  description: env must be scrubbed
"#,
    )
    .unwrap();
    let dir = tempdir().unwrap();
    std::env::set_var("GIT_DIR", "/nonexistent/.git");
    std::env::set_var("GIT_INDEX_FILE", "/nonexistent/index");
    std::env::set_var("GIT_WORK_TREE", "/nonexistent");
    let results = manifest.run_gates(dir.path(), true).unwrap();
    for v in ["GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE"] {
        std::env::remove_var(v);
    }
    assert!(results[0].passed, "{:?}", results[0]);
}
