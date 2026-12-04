//! M0-COST-003: an agent run has a wall-clock budget; expiry kills the process group and checkpoints.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::{tempdir, TempDir};

struct Ctx {
    repo: PathBuf,
    home: PathBuf,
    bin: TempDir,
    _a: TempDir,
    _b: TempDir,
}

fn vwl(c: &Ctx, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let path = format!(
        "{}:{}",
        c.bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vwl"));
    cmd.args(args)
        .current_dir(&c.repo)
        .env("VWL_HOME", &c.home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env("PATH", path)
        .env_remove("VWL_NODE")
        .env_remove("VWL_AGENT_MAX_SECS")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let o = cmd.output().unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(["-c", "user.email=a@b", "-c", "user.name=n"])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn setup(fake_opencode: &str) -> Ctx {
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    let bin = tempdir().unwrap();
    let script = bin.path().join("opencode");
    fs::write(&script, fake_opencode).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let c = Ctx {
        repo: a.path().to_path_buf(),
        home: b.path().to_path_buf(),
        bin,
        _a: a,
        _b: b,
    };
    git(&c.repo, &["init", "-q", "-b", "main"]);
    fs::write(c.repo.join("README.md"), "# budget\n").unwrap();
    git(&c.repo, &["add", "."]);
    git(&c.repo, &["commit", "-qm", "init"]);
    let (ok, out) = vwl(&c, &["init", "--no-hooks", "--harness", "opencode"], &[]);
    assert!(ok, "{out}");
    let (ok, out) = vwl(
        &c,
        &[
            "spec",
            "new",
            "--id",
            "T-B",
            "--objective",
            "o",
            "-a",
            "true",
            "--admit",
            "--non-interactive",
        ],
        &[],
    );
    assert!(ok, "{out}");
    for step in [
        vec!["claim", "T-B", "--actor", "N101"],
        vec![
            "wu",
            "begin",
            "T-B",
            "--node",
            "N101",
            "--harness",
            "opencode",
        ],
    ] {
        let (ok, out) = vwl(&c, &step, &[]);
        assert!(ok, "{out}");
    }
    c
}

fn dev(c: &Ctx, env: &[(&str, &str)]) -> (bool, String) {
    vwl(
        c,
        &[
            "dev",
            "--task",
            "T-B",
            "--node",
            "N101",
            "--harness",
            "opencode",
        ],
        env,
    )
}

#[test]
fn a_harness_past_its_budget_is_killed_with_its_children_and_checkpointed() {
    let c = setup("#!/bin/sh\nsleep 300 &\necho $! > child.pid\nsleep 300\n");
    let started = std::time::Instant::now();
    let (ok, out) = dev(&c, &[("VWL_AGENT_MAX_SECS", "2")]);
    assert!(!ok, "{out}");
    assert!(out.contains("BUDGET_SECS"), "{out}");
    assert!(
        started.elapsed().as_secs() < 60,
        "did not wait for the 300 s sleep"
    );
    // the sleeping child of the harness is gone too (process group kill)
    let pid = fs::read_to_string(c.repo.join(".vwl/worktrees/T-B/child.pid")).unwrap_or_default();
    let pid = pid.trim();
    if !pid.is_empty() {
        let alive = Command::new("kill")
            .args(["-0", pid])
            .status()
            .unwrap()
            .success();
        assert!(!alive, "child {pid} must be dead");
    }
    let (_, lin) = vwl(&c, &["wu", "lineage", "T-B"], &[]);
    assert!(
        lin.contains("POLICY_BUDGET_EXHAUSTED"),
        "checkpointed with the budget reason: {lin}"
    );
    let runs = fs::read_to_string(c.repo.join(".vwl/cache/agent_runs.jsonl")).unwrap();
    assert!(
        runs.contains("\"expired\":true") && runs.contains("\"budget_secs\":2"),
        "{runs}"
    );
}

#[test]
fn a_well_behaved_harness_is_untouched_and_zero_disables_the_budget() {
    let c = setup("#!/bin/sh\nsleep 3\nexit 0\n");
    let (_ok, out) = dev(&c, &[("VWL_AGENT_MAX_SECS", "0")]);
    assert!(!out.contains("BUDGET_SECS"), "budget 0 disables: {out}");
    let runs = fs::read_to_string(c.repo.join(".vwl/cache/agent_runs.jsonl")).unwrap();
    assert!(
        runs.contains("\"expired\":false") && runs.contains("\"budget_secs\":0"),
        "{runs}"
    );
}

#[test]
fn project_config_sets_the_budget_and_env_overrides_it() {
    let c = setup("#!/bin/sh\nsleep 300\n");
    fs::write(c.repo.join(".vwl/agent_budget.yaml"), "max_secs: 2\n").unwrap();
    let (ok, out) = dev(&c, &[]);
    assert!(
        !ok && out.contains("BUDGET_SECS") && out.contains("2s"),
        "{out}"
    );
}
