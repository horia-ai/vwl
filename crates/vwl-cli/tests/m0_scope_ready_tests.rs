//! M0-SCOPEFIX-002: the Developer is offered only tasks an active scope admits.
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

fn vwl(c: &Ctx, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vwl"));
    cmd.args(args)
        .current_dir(dir)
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
    fs::write(c.repo.join("README.md"), "# ready\n").unwrap();
    git(&c.repo, &["add", "."]);
    git(&c.repo, &["commit", "-qm", "init"]);
    let (ok, out) = vwl(
        &c,
        &c.repo,
        &["init", "--no-hooks", "--harness", "opencode"],
        &[],
    );
    assert!(ok, "{out}");
    for n in ["N101", "N201"] {
        let (ok, out) = vwl(&c, &c.repo, &["node", "autonomy", "on", "--node", n], &[]);
        assert!(ok, "{out}");
    }
    c
}

fn add_task(c: &Ctx, id: &str) {
    let (ok, out) = vwl(
        c,
        &c.repo,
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
fn the_loop_takes_the_in_scope_task_even_when_unrelated_tasks_sort_first() {
    let c = setup();
    for id in ["A-UNRELATED-1", "A-UNRELATED-2", "B-UNRELATED"] {
        add_task(&c, id);
    }
    add_task(&c, "Z-IN-SCOPE");
    link(&c, "Z-IN-SCOPE", 5);
    let (ok, out) = vwl(
        &c,
        &c.repo,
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
    assert!(
        !out.contains("could not take"),
        "unrelated tasks are never attempted: {out}"
    );
    let wt = c.repo.join(".vwl/worktrees/Z-IN-SCOPE/built.txt");
    assert!(wt.exists(), "the in-scope task was developed: {out}");
    for id in ["A-UNRELATED-1", "A-UNRELATED-2", "B-UNRELATED"] {
        assert!(
            !c.repo.join(".vwl/worktrees").join(id).exists(),
            "{id} must not be started"
        );
    }
}

#[test]
fn status_ready_count_counts_only_admitted_tasks() {
    let c = setup();
    for id in ["T-1", "T-2", "T-3"] {
        add_task(&c, id);
    }
    link(&c, "T-3", 8);
    let (ok, out) = vwl(&c, &c.repo, &["factory", "start", "issue", "8"], &[]);
    assert!(ok, "{out}");
    let (ok, out) = vwl(&c, &c.repo, &["factory", "status", "--json"], &[]);
    assert!(ok, "{out}");
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap_or_else(|_| panic!("{out}"));
    assert_eq!(v["ready_count"], 1, "{out}");
}

#[test]
fn an_already_claimed_task_stays_resumable_after_the_scope_is_paused() {
    let c = setup();
    add_task(&c, "T-HELD");
    link(&c, "T-HELD", 3);
    let (ok, out) = vwl(&c, &c.repo, &["factory", "start", "issue", "3"], &[]);
    assert!(ok, "{out}");
    let (ok, out) = vwl(
        &c,
        &c.repo,
        &["take", "--task", "T-HELD", "--node", "N101", "--autonomous"],
        &[],
    );
    assert!(ok, "{out}");
    let (ok, out) = vwl(&c, &c.repo, &["factory", "pause", "issue", "3"], &[]);
    assert!(ok, "{out}");
    // the in-flight claim is still the Node's: it is not filtered out of its own resumable set
    let (ok, out) = vwl(&c, &c.repo, &["next", "--node", "N101"], &[]);
    assert!(ok && out.contains("T-HELD"), "{out}");
}
