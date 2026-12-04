//! M0-SCOPEFIX-003: a stale out-of-scope claim must not starve the in-scope task.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::{tempdir, TempDir};

struct Ctx {
    repo: PathBuf,
    home: PathBuf,
    _a: TempDir,
    _b: TempDir,
}

fn vwl(c: &Ctx, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vwl"));
    cmd.args(args)
        .current_dir(&c.repo)
        .env("VWL_HOME", &c.home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env_remove("VWL_NODE")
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

fn setup() -> Ctx {
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    let c = Ctx {
        repo: a.path().to_path_buf(),
        home: b.path().to_path_buf(),
        _a: a,
        _b: b,
    };
    git(&c.repo, &["init", "-q", "-b", "main"]);
    fs::write(c.repo.join("README.md"), "# stale\n").unwrap();
    git(&c.repo, &["add", "."]);
    git(&c.repo, &["commit", "-qm", "init"]);
    let (ok, out) = vwl(&c, &["init", "--no-hooks", "--harness", "opencode"], &[]);
    assert!(ok, "{out}");
    for n in ["N101", "N201"] {
        let (ok, out) = vwl(&c, &["node", "autonomy", "on", "--node", n], &[]);
        assert!(ok, "{out}");
    }
    c
}

fn add_task(c: &Ctx, id: &str) {
    let (ok, out) = vwl(
        c,
        &[
            "spec",
            "new",
            "--id",
            id,
            "--objective",
            "o",
            "-a",
            "test -f built.txt",
            "--admit",
            "--non-interactive",
        ],
        &[],
    );
    assert!(ok, "{out}");
}

fn link(c: &Ctx, task: &str, issue: u64) {
    let dir = c.repo.join(".vwl/ledger/intake");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("links.yaml"),
        format!("task_issue:\n  {task}: {issue}\ndescendants: {{}}\n"),
    )
    .unwrap();
}

const DEV: &str =
    "echo ok > built.txt && git add -A && git -c user.email=f@v -c user.name=f commit -q -m work";

#[test]
fn a_stale_out_of_scope_claim_does_not_starve_the_in_scope_task() {
    let c = setup();
    add_task(&c, "A-STALE");
    // an old manual claim from an earlier session: held by N101, never in any scope
    let (ok, out) = vwl(&c, &["take", "--task", "A-STALE", "--node", "N101"], &[]);
    assert!(ok, "{out}");
    add_task(&c, "Z-IN-SCOPE");
    link(&c, "Z-IN-SCOPE", 5);
    let (ok, out) = vwl(
        &c,
        &[
            "factory",
            "start",
            "issue",
            "5",
            "--runtime",
            "scripted",
            "--max-iterations",
            "3",
            "--interval-secs",
            "0",
        ],
        &[("VWL_FACTORY_DEV_CMD", DEV)],
    );
    assert!(ok, "{out}");
    assert!(!out.contains("could not take"), "{out}");
    assert!(
        c.repo.join(".vwl/worktrees/Z-IN-SCOPE/built.txt").exists(),
        "the in-scope task was developed despite the stale claim: {out}"
    );
    // the stale claim is neither resumed nor released
    assert!(!c.repo.join(".vwl/worktrees/A-STALE/built.txt").exists());
    let (_, lin) = vwl(&c, &["wu", "lineage", "A-STALE"], &[]);
    assert!(
        lin.contains("ACTIVE") || lin.contains("N101"),
        "stale claim untouched: {lin}"
    );
}
