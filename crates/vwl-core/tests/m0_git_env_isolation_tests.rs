//! M0-ISOLATE-001: git environment variables exported to hooks must never reach a child that runs git.
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::git_env::{scrub_git_env, GIT_ENV_VARS};

fn run_git(dir: &Path, args: &[&str]) -> String {
    let mut c = Command::new("git");
    c.args(args).current_dir(dir);
    scrub_git_env(&mut c);
    let out = c.output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn make_sentinel(dir: &Path) {
    run_git(dir, &["init", "-q", "-b", "main"]);
    run_git(dir, &["config", "user.email", "sentinel@vwl.local"]);
    run_git(dir, &["config", "user.name", "Sentinel"]);
    fs::write(dir.join("keep.txt"), "sentinel\n").unwrap();
    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-q", "-m", "sentinel"]);
}

struct Snapshot {
    head: String,
    refs: String,
    index: Vec<u8>,
    config: Vec<u8>,
}

fn snapshot(dir: &Path) -> Snapshot {
    Snapshot {
        head: run_git(dir, &["rev-parse", "HEAD"]),
        refs: run_git(dir, &["for-each-ref"]),
        index: fs::read(dir.join(".git/index")).unwrap(),
        config: fs::read(dir.join(".git/config")).unwrap(),
    }
}

/// A foreign git flow (what a test does: init a scratch repo, commit, set config) with the
/// sentinel repository selected through the hook-style environment.
fn hostile_flow(sentinel: &Path, scrub: bool) {
    let scratch = tempdir().unwrap();
    let git = |args: &[&str]| {
        let mut c = Command::new("git");
        c.args(args)
            .current_dir(scratch.path())
            .env("GIT_DIR", sentinel.join(".git"))
            .env("GIT_INDEX_FILE", sentinel.join(".git/index"))
            .env("GIT_WORK_TREE", scratch.path());
        if scrub {
            scrub_git_env(&mut c);
        }
        c.output().unwrap()
    };
    fs::write(scratch.path().join("x.txt"), "x").unwrap();
    git(&["init", "-q", "-b", "other"]);
    git(&["config", "user.email", "intruder@vwl.local"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "intruder"]);
}

#[test]
fn env_list_covers_every_repository_selecting_variable() {
    for v in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_QUARANTINE_PATH",
        "GIT_NAMESPACE",
    ] {
        assert!(GIT_ENV_VARS.contains(&v), "missing {v}");
    }
}

#[test]
fn scrub_removes_variables_from_child_environment() {
    let mut c = Command::new("sh");
    c.args(["-c", "env"]);
    for v in GIT_ENV_VARS {
        c.env(v, "hostile");
    }
    c.env("KEEP_ME", "yes");
    scrub_git_env(&mut c);
    let out = String::from_utf8(c.output().unwrap().stdout).unwrap();
    for v in GIT_ENV_VARS {
        assert!(
            !out.lines().any(|l| l.starts_with(&format!("{v}="))),
            "{v} leaked:\n{out}"
        );
    }
    assert!(
        out.contains("KEEP_ME=yes"),
        "unrelated variables are preserved"
    );
}

#[test]
fn control_without_scrub_the_host_repository_is_hit() {
    let host = tempdir().unwrap();
    make_sentinel(host.path());
    let before = snapshot(host.path());
    hostile_flow(host.path(), false);
    let after = snapshot(host.path());
    assert!(
        before.head != after.head || before.index != after.index || before.config != after.config,
        "negative control: the unscrubbed flow must change the host repo (otherwise the guard proves nothing)"
    );
}

#[test]
fn scrubbed_flow_leaves_host_head_index_refs_and_config_untouched() {
    let host = tempdir().unwrap();
    make_sentinel(host.path());
    let before = snapshot(host.path());
    hostile_flow(host.path(), true);
    let after = snapshot(host.path());
    assert_eq!(before.head, after.head);
    assert_eq!(before.refs, after.refs);
    assert_eq!(before.index, after.index);
    assert_eq!(before.config, after.config);
}

#[test]
fn supervisor_and_regression_commands_do_not_inherit_git_env() {
    // Static guard: the spawners that run arbitrary shell commands must go through the helper.
    for file in [
        "src/supervisor.rs",
        "src/regression.rs",
        "src/acceptance.rs",
        "src/gate_runner.rs",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        let src = fs::read_to_string(&path).unwrap();
        assert!(
            src.contains("scrub_git_env"),
            "{file} must use git_env::scrub_git_env"
        );
    }
}
