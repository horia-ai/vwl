//! M0-CLI-001: CLI wiring for the factory scope core (`ScopeStore` / `ScopeSelector` / `Lineage`).
//!
//! Acceptance (see TASK.md): `vwl factory start|status|pause|resume [<selector>]` backed by
//! `ScopeStore`, autonomous `vwl take --autonomous` admits claims atomically through
//! `ScopeStore::admit_claim`, manual `vwl take` is a separate bounded admission path, idempotent
//! start, human-readable unknown-selector errors, JSON-free stable text.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::{tempdir, TempDir};

const BIN: &str = env!("CARGO_BIN_EXE_vwl");

const TASK: &str = "T-SCOPE-1";
const ISSUE: u64 = 410;

struct Ctx {
    repo: PathBuf,
    home: PathBuf,
    _repo_tmp: TempDir,
    _home_tmp: TempDir,
}

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn vwl(repo: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .current_dir(repo)
        .env("VWL_HOME", home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env_remove("VWL_NODE")
        .env_remove("VWL_DETAILS")
        .output()
        .unwrap()
}

fn combined(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "expected success, got {:?}; output:\n{}",
        out.status.code(),
        combined(out)
    );
    combined(out)
}

fn err(out: &Output) -> String {
    assert!(
        !out.status.success(),
        "expected failure; output:\n{}",
        combined(out)
    );
    combined(out)
}

fn setup() -> Ctx {
    let repo_tmp = tempdir().unwrap();
    let home_tmp = tempdir().unwrap();
    let repo = repo_tmp.path().to_path_buf();
    let home = home_tmp.path().to_path_buf();

    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "t@t"]);
    git(&repo, &["config", "user.name", "t"]);
    fs::write(repo.join("README.md"), "# scope\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);

    ok(&vwl(
        &repo,
        &home,
        &["init", "--no-hooks", "--harness", "opencode"],
    ));
    // Autonomous takes also require the Node itself to be ACTIVE_AUTONOMOUS (M0-CLI-002 gate).
    for node in ["N101", "N201"] {
        ok(&vwl(
            &repo,
            &home,
            &["node", "autonomy", "on", "--node", node],
        ));
    }
    ok(&vwl(
        &repo,
        &home,
        &[
            "spec",
            "new",
            "--id",
            TASK,
            "--objective",
            "build scoped feature",
            "-a",
            "test -f built.txt",
        ],
    ));

    Ctx {
        repo,
        home,
        _repo_tmp: repo_tmp,
        _home_tmp: home_tmp,
    }
}

/// Link `task` to GitHub issue `issue` in the intake lineage store (`.vwl/ledger/intake/links.yaml`).
fn link_task_to_issue(repo: &Path, task: &str, issue: u64) {
    let dir = repo.join(".vwl").join("ledger").join("intake");
    fs::create_dir_all(&dir).unwrap();
    let links = format!("task_issue:\n  {task}: {issue}\ndescendants: {{}}\n");
    fs::write(dir.join("links.yaml"), links).unwrap();
}

fn run(c: &Ctx, args: &[&str]) -> Output {
    vwl(&c.repo, &c.home, args)
}

// ---------------------------------------------------------------- (1) scope CLI

#[test]
fn start_issue_status_open_pause_autonomous_take_rejected_resume_take_succeeds() {
    let c = setup();
    link_task_to_issue(&c.repo, TASK, ISSUE);

    // start issue
    let start = ok(&run(&c, &["factory", "start", "issue", &ISSUE.to_string()]));
    assert!(!start.trim().is_empty(), "start prints something: {start}");

    // status shows open
    let status = ok(&run(
        &c,
        &["factory", "status", "issue", &ISSUE.to_string()],
    ));
    assert!(
        status.contains("new autonomous Claims through this scope: open"),
        "status shows new autonomous claims open:\n{status}"
    );
    assert!(status.contains("state: Active"), "state shown:\n{status}");
    // in-flight slots reported
    assert!(
        status.to_lowercase().contains("in flight") || status.to_lowercase().contains("in-flight"),
        "in-flight slots reported:\n{status}"
    );

    // pause
    ok(&run(&c, &["factory", "pause", "issue", &ISSUE.to_string()]));
    let paused = ok(&run(
        &c,
        &["factory", "status", "issue", &ISSUE.to_string()],
    ));
    assert!(
        paused.contains("new autonomous Claims through this scope: closed"),
        "paused scope closed for new claims:\n{paused}"
    );
    assert!(paused.contains("state: Paused"), "paused state:\n{paused}");

    // autonomous take of a task in that scope is rejected with the closed reason
    let rejected = err(&run(
        &c,
        &["take", "--task", TASK, "--node", "N101", "--autonomous"],
    ));
    let rejected_l = rejected.to_lowercase();
    assert!(
        rejected.contains("SCOPE_CLOSED") || rejected_l.contains("closed"),
        "autonomous take rejected with closed reason:\n{rejected}"
    );

    // resume
    ok(&run(
        &c,
        &["factory", "resume", "issue", &ISSUE.to_string()],
    ));

    // take succeeds
    let taken = ok(&run(
        &c,
        &["take", "--task", TASK, "--node", "N101", "--autonomous"],
    ));
    assert!(taken.contains(TASK), "autonomous take succeeds:\n{taken}");
}

#[test]
fn overlapping_scope_admits_while_another_is_paused() {
    let c = setup();
    link_task_to_issue(&c.repo, TASK, ISSUE);

    ok(&run(&c, &["factory", "start", "issue", &ISSUE.to_string()]));
    // a second, overlapping scope that also admits this task
    ok(&run(&c, &["factory", "start", "wu", TASK]));

    ok(&run(&c, &["factory", "pause", "issue", &ISSUE.to_string()]));

    // paused scope reports closed...
    let paused = ok(&run(
        &c,
        &["factory", "status", "issue", &ISSUE.to_string()],
    ));
    assert!(
        paused.contains("new autonomous Claims through this scope: closed"),
        "{paused}"
    );
    // ...and lists the other active scope that could still admit
    assert!(
        paused.contains("wu:"),
        "other active scope listed:\n{paused}"
    );

    // autonomous take still admitted by the overlapping active scope
    ok(&run(
        &c,
        &["take", "--task", TASK, "--node", "N101", "--autonomous"],
    ));
}

#[test]
fn manual_take_is_unaffected_by_paused_scope() {
    let c = setup();
    link_task_to_issue(&c.repo, TASK, ISSUE);

    ok(&run(&c, &["factory", "start", "issue", &ISSUE.to_string()]));
    ok(&run(&c, &["factory", "pause", "issue", &ISSUE.to_string()]));

    // manual `vwl take` (no --autonomous) is a separate bounded admission path: unaffected
    let manual = ok(&run(&c, &["take", "--task", TASK, "--node", "N101"]));
    assert!(manual.contains(TASK), "manual take unaffected:\n{manual}");
}

#[test]
fn manual_take_does_not_auto_start_a_scope() {
    let c = setup();
    link_task_to_issue(&c.repo, TASK, ISSUE);

    // manual take without any scope started
    ok(&run(&c, &["take", "--task", TASK, "--node", "N101"]));

    // no scope was auto-started
    let status = ok(&run(
        &c,
        &["factory", "status", "issue", &ISSUE.to_string()],
    ));
    assert!(
        !status.contains("new autonomous Claims through this scope: open"),
        "manual take must not auto-start a scope:\n{status}"
    );
    // and autonomous admission would be rejected
    let rejected = err(&run(
        &c,
        &["take", "--task", TASK, "--node", "N201", "--autonomous"],
    ));
    assert!(
        rejected.contains("SCOPE_CLOSED") || rejected.to_lowercase().contains("closed"),
        "no scope admits:\n{rejected}"
    );
}

#[test]
fn idempotent_start() {
    let c = setup();
    let sel = ["factory", "start", "issue", &ISSUE.to_string()];

    let first = ok(&run(&c, &sel));
    let second = ok(&run(&c, &sel));
    assert!(!first.trim().is_empty());
    assert!(!second.trim().is_empty(), "idempotent start succeeds twice");

    let status = ok(&run(
        &c,
        &["factory", "status", "issue", &ISSUE.to_string()],
    ));
    assert!(status.contains("state: Active"), "{status}");
    assert!(
        status.contains("new autonomous Claims through this scope: open"),
        "{status}"
    );
}

#[test]
fn unknown_selector_error_is_human_readable() {
    let c = setup();

    let out = err(&run(&c, &["factory", "start", "frobnicate", "x"]));
    let low = out.to_lowercase();
    assert!(
        low.contains("unknown scope selector") || low.contains("unknown selector"),
        "human readable unknown selector:\n{out}"
    );
    // no stack traces
    assert!(!out.contains("panicked"), "no panic:\n{out}");
    assert!(
        !out.to_lowercase().contains("stack backtrace"),
        "no stack trace:\n{out}"
    );
    assert!(!out.contains("RUST_BACKTRACE"), "no backtrace hint:\n{out}");

    // unknown keyword on status too
    let out = err(&run(&c, &["factory", "status", "frobnicate"]));
    assert!(
        out.to_lowercase().contains("unknown") || out.to_lowercase().contains("scope selector"),
        "{out}"
    );

    // unknown issue number for pause -> clear error (not a stack trace)
    let out = err(&run(&c, &["factory", "pause", "issue", "99999"]));
    assert!(!out.contains("panicked"), "no panic:\n{out}");
    assert!(!out.trim().is_empty());
}

#[test]
fn stable_text_no_json() {
    let c = setup();
    link_task_to_issue(&c.repo, TASK, ISSUE);
    ok(&run(&c, &["factory", "start", "issue", &ISSUE.to_string()]));

    let status = ok(&run(
        &c,
        &["factory", "status", "issue", &ISSUE.to_string()],
    ));
    // JSON-free: not a JSON object/array
    let trimmed = status.trim_start();
    assert!(!trimmed.starts_with('{'), "not JSON:\n{status}");
    assert!(!trimmed.starts_with('['), "not JSON:\n{status}");
    assert!(
        status.contains("new autonomous Claims through this scope: open"),
        "{status}"
    );
}

#[test]
fn project_selector_with_optional_name() {
    let c = setup();

    // `project [<p>]`: optional project name
    ok(&run(&c, &["factory", "start", "project"]));
    let status = ok(&run(&c, &["factory", "status", "project"]));
    assert!(status.contains("state: Active"), "{status}");
    assert!(
        status.contains("new autonomous Claims through this scope: open"),
        "{status}"
    );
}
