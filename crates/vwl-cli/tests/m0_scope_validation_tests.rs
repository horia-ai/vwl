//! M0-SCOPEFIX-001 (#491): the autonomous loop validates only in-scope, latest, not-yet-Confirmed candidates.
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
    fs::write(c.repo.join("README.md"), "# scope validation\n").unwrap();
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

/// spec -> take -> commit -> finish: leaves one pending candidate for `id`.
fn pending_candidate(c: &Ctx, id: &str, file: &str) -> PathBuf {
    let wt = c.repo.join(".vwl/worktrees").join(id);
    if !wt.exists() {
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
                "true",
                "--admit",
                "--non-interactive",
            ],
            &[],
        );
        assert!(ok, "{out}");
        let (ok, out) = vwl(c, &c.repo, &["take", "--task", id, "--node", "N101"], &[]);
        assert!(ok, "{out}");
    }
    fs::write(wt.join(file), format!("{id} {file}\n")).unwrap();
    git(&wt, &["add", file]);
    git(&wt, &["commit", "-qm", file]);
    let (ok, out) = vwl(c, &wt, &["finish", "--task", id], &[]);
    assert!(ok, "{out}");
    wt
}

fn link_to_issue(c: &Ctx, tasks: &[&str], issue: u64) {
    let dir = c.repo.join(".vwl/ledger/intake");
    fs::create_dir_all(&dir).unwrap();
    let mut y = String::from("task_issue:\n");
    for t in tasks {
        y.push_str(&format!("  {t}: {issue}\n"));
    }
    y.push_str("descendants: {}\n");
    fs::write(dir.join("links.yaml"), y).unwrap();
}

#[test]
fn loop_validates_only_in_scope_latest_unconfirmed_candidates() {
    let c = setup();
    pending_candidate(&c, "T-A", "a.txt"); // in scope, pending
    pending_candidate(&c, "T-B", "b.txt"); // NOT in scope, pending
    let wt_c = pending_candidate(&c, "T-C", "c1.txt"); // in scope
    link_to_issue(&c, &["T-A", "T-C"], 7);
    let (ok, out) = vwl(
        &c,
        &c.repo,
        &["validate", "--node", "N201", "--task", "T-C"],
        &[],
    );
    assert!(ok && out.contains("Confirmed"), "{out}");
    pending_candidate(&c, "T-C", "c2.txt"); // a second candidate of an already Confirmed task
    assert!(wt_c.exists());

    let (ok, out) = vwl(
        &c,
        &c.repo,
        &[
            "factory",
            "start",
            "issue",
            "7",
            "--runtime",
            "scripted",
            "--max-iterations",
            "3",
            "--interval-secs",
            "0",
        ],
        &[("VWL_FACTORY_DEV_CMD", "true")],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains("Validating T-A"),
        "the in-scope candidate is validated:\n{out}"
    );
    assert!(
        !out.contains("Validating T-B"),
        "out-of-scope candidate must not be validated:\n{out}"
    );
    assert!(
        !out.contains("Validating T-C"),
        "a task that is already Confirmed is not re-validated:\n{out}"
    );
    let tasks: Vec<String> = fs::read_dir(c.repo.join(".vwl/ledger/tasks"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        !tasks.iter().any(|t| t.starts_with("REPAIR-INC")),
        "no roll-forward repair task for out-of-scope work: {tasks:?}"
    );
    let incidents = fs::read_dir(c.repo.join(".vwl/ledger/incidents"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert_eq!(incidents, 0, "no incident opened");
}

#[test]
fn only_the_latest_candidate_of_a_task_is_validated() {
    let c = setup();
    pending_candidate(&c, "T-L", "first.txt");
    pending_candidate(&c, "T-L", "second.txt");
    link_to_issue(&c, &["T-L"], 9);
    let (ok, out) = vwl(
        &c,
        &c.repo,
        &[
            "factory",
            "start",
            "issue",
            "9",
            "--runtime",
            "scripted",
            "--once",
            "--interval-secs",
            "0",
        ],
        &[("VWL_FACTORY_DEV_CMD", "true")],
    );
    assert!(ok, "{out}");
    let validations = out.matches("Validating T-L").count();
    assert_eq!(validations, 1, "{out}");
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(c.repo.join(".vwl/worktrees/T-L"))
        .output()
        .unwrap();
    let sha = String::from_utf8_lossy(&head.stdout).trim().to_string();
    assert!(
        out.contains(&sha[..12]),
        "the latest candidate {sha} is the one validated:\n{out}"
    );
}

#[test]
fn a_refusal_is_printed_once_not_every_iteration() {
    let c = setup();
    // ready in-scope task whose scope is closed for the developer node: autonomy off -> refused each loop
    let (ok, out) = vwl(
        &c,
        &c.repo,
        &[
            "spec",
            "new",
            "--id",
            "T-R",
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
    link_to_issue(&c, &["T-R"], 11);
    let (ok, out) = vwl(
        &c,
        &c.repo,
        &["node", "autonomy", "off", "--node", "N101"],
        &[],
    );
    assert!(ok, "{out}");
    let (_ok, out) = vwl(
        &c,
        &c.repo,
        &[
            "factory",
            "start",
            "issue",
            "11",
            "--runtime",
            "scripted",
            "--max-iterations",
            "4",
            "--interval-secs",
            "0",
        ],
        &[("VWL_FACTORY_DEV_CMD", "true")],
    );
    let lines = out
        .lines()
        .filter(|l| l.contains("could not take T-R"))
        .count();
    assert_eq!(lines, 1, "{out}");
}
