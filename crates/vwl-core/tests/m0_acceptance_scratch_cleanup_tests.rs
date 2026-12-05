//! M0-DISK-001 (h): the validator's scratch directory is removed on failure paths too.
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use tempfile::tempdir;
use vwl_core::acceptance::AcceptanceRunner;
use vwl_core::git_env::scrub_git_env;

// Both tests share this process id, and `leftover_scratch_dirs` lists every `vwl-accept-<pid>-*`: a test that
// is mid-run owns a live scratch dir, so running them in parallel made the other one fail at random (#455).
static SERIAL: Mutex<()> = Mutex::new(());

fn git(dir: &Path, args: &[&str]) -> String {
    let mut c = Command::new("git");
    c.args(args).current_dir(dir);
    scrub_git_env(&mut c);
    let out = c.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn leftover_scratch_dirs() -> Vec<String> {
    let prefix = format!("vwl-accept-{}-", std::process::id());
    fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(&prefix))
        .collect()
}

fn repo() -> (tempfile::TempDir, String) {
    let t = tempdir().unwrap();
    git(t.path(), &["init", "-q", "-b", "main"]);
    git(t.path(), &["config", "user.email", "t@t"]);
    git(t.path(), &["config", "user.name", "t"]);
    fs::write(t.path().join("a.txt"), "a").unwrap();
    git(t.path(), &["add", "."]);
    git(t.path(), &["commit", "-q", "-m", "init"]);
    let sha = git(t.path(), &["rev-parse", "HEAD"]);
    (t, sha)
}

#[test]
fn scratch_dir_removed_when_setup_fails() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (t, sha) = repo();
    let r = AcceptanceRunner::new(10)
        .with_setup(vec!["false".to_string()])
        .run(t.path(), "T", &sha, &["true".to_string()]);
    assert!(r.is_err());
    assert_eq!(leftover_scratch_dirs(), Vec::<String>::new());
}

#[test]
fn scratch_dir_removed_on_success_and_on_failing_acceptance() {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (t, sha) = repo();
    let ok = AcceptanceRunner::new(10)
        .run(t.path(), "T", &sha, &["true".to_string()])
        .unwrap();
    assert!(ok.passed);
    let bad = AcceptanceRunner::new(10)
        .run(t.path(), "T", &sha, &["false".to_string()])
        .unwrap();
    assert!(!bad.passed);
    assert_eq!(leftover_scratch_dirs(), Vec::<String>::new());
}
