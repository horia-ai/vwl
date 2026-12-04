//! M0-FINISH-001: `vwl finish` must only submit what is really in HEAD.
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

fn run(c: &Ctx, dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(args)
        .current_dir(dir)
        .env("VWL_HOME", &c.home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env_remove("VWL_NODE")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, msg: &str) {
    git(
        dir,
        &[
            "-c",
            "user.email=a@b",
            "-c",
            "user.name=n",
            "commit",
            "-qm",
            msg,
        ],
    );
}

fn setup(task: &str) -> (Ctx, PathBuf) {
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    let c = Ctx {
        repo: a.path().to_path_buf(),
        home: b.path().to_path_buf(),
        _a: a,
        _b: b,
    };
    git(&c.repo, &["init", "-q", "-b", "main"]);
    fs::write(c.repo.join("README.md"), "# finish\n").unwrap();
    git(&c.repo, &["add", "."]);
    commit(&c.repo, "init");
    let (ok, out) = run(
        &c,
        &c.repo,
        &["init", "--no-hooks", "--harness", "opencode"],
    );
    assert!(ok, "{out}");
    let (ok, out) = run(
        &c,
        &c.repo,
        &[
            "spec",
            "new",
            "--id",
            task,
            "--objective",
            "o",
            "-a",
            "true",
            "--admit",
            "--non-interactive",
        ],
    );
    assert!(ok, "{out}");
    let (ok, out) = run(&c, &c.repo, &["take", "--task", task, "--node", "N101"]);
    assert!(ok, "{out}");
    let wt = c.repo.join(".vwl/worktrees").join(task);
    (c, wt)
}

fn work_unit_files(c: &Ctx) -> usize {
    fs::read_dir(c.repo.join(".vwl/ledger/work_units"))
        .map(|d| d.flatten().count())
        .unwrap_or(0)
}

#[test]
fn staged_uncommitted_change_blocks_finish_and_creates_no_work_unit() {
    let (c, wt) = setup("T-F1");
    fs::write(wt.join("a.txt"), "committed\n").unwrap();
    git(&wt, &["add", "a.txt"]);
    commit(&wt, "a");
    // second change staged but NOT committed (what an aborted pre-commit commit leaves behind)
    fs::write(wt.join("b.txt"), "staged\n").unwrap();
    git(&wt, &["add", "b.txt"]);
    let before = work_unit_files(&c);
    let (ok, out) = run(&c, &wt, &["finish", "--task", "T-F1"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("DIRTY_WORKTREE") && out.contains("b.txt"),
        "{out}"
    );
    assert!(out.contains("--allow-dirty"), "next step is named: {out}");
    assert_eq!(work_unit_files(&c), before, "no work unit written");
}

#[test]
fn modified_tracked_file_blocks_finish_but_untracked_and_task_md_do_not() {
    let (c, wt) = setup("T-F2");
    fs::write(wt.join("a.txt"), "x\n").unwrap();
    git(&wt, &["add", "a.txt"]);
    commit(&wt, "a");
    fs::write(wt.join("scratch.log"), "untracked noise\n").unwrap();
    let (ok, out) = run(&c, &wt, &["finish", "--task", "T-F2"]);
    assert!(ok, "clean tracked tree + untracked file is fine: {out}");
}

#[test]
fn allow_dirty_is_an_explicit_loud_override() {
    let (c, wt) = setup("T-F3");
    fs::write(wt.join("a.txt"), "x\n").unwrap();
    git(&wt, &["add", "a.txt"]);
    commit(&wt, "a");
    fs::write(wt.join("a.txt"), "x edited\n").unwrap();
    let (ok, _) = run(&c, &wt, &["finish", "--task", "T-F3"]);
    assert!(!ok);
    let (ok, out) = run(&c, &wt, &["finish", "--task", "T-F3", "--allow-dirty"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("--allow-dirty") && out.contains("a.txt"),
        "warning names the file: {out}"
    );
}

#[test]
fn head_already_on_the_canonical_line_is_not_a_candidate() {
    let (c, wt) = setup("T-F4");
    // main advances after the task was created; the worktree merely fast-forwards to it
    fs::write(c.repo.join("other.txt"), "someone else's work\n").unwrap();
    git(&c.repo, &["add", "other.txt"]);
    commit(&c.repo, "other work on main");
    git(&wt, &["merge", "-q", "--ff-only", "main"]);
    let before = work_unit_files(&c);
    let (ok, out) = run(&c, &wt, &["finish", "--task", "T-F4"]);
    assert!(!ok, "{out}");
    assert!(
        out.contains("NO_CANDIDATE") && out.contains("already on main"),
        "{out}"
    );
    assert_eq!(work_unit_files(&c), before);
}

#[test]
fn only_the_tasks_own_commits_are_attributed() {
    let (c, wt) = setup("T-F5");
    fs::write(c.repo.join("other.txt"), "main work\n").unwrap();
    git(&c.repo, &["add", "other.txt"]);
    commit(&c.repo, "other work on main");
    let main_sha = git(&c.repo, &["rev-parse", "HEAD"]);
    git(
        &wt,
        &[
            "-c",
            "user.email=a@b",
            "-c",
            "user.name=n",
            "merge",
            "-q",
            "--no-edit",
            "main",
        ],
    );
    fs::write(wt.join("mine.txt"), "mine\n").unwrap();
    git(&wt, &["add", "mine.txt"]);
    commit(&wt, "mine");
    let mine = git(&wt, &["rev-parse", "HEAD"]);
    let (ok, out) = run(&c, &wt, &["finish", "--task", "T-F5"]);
    assert!(ok, "{out}");
    let yaml = fs::read_to_string(
        c.repo
            .join(".vwl/ledger/work_units")
            .join(format!("{mine}.yaml")),
    )
    .unwrap();
    assert!(yaml.contains(&mine), "{yaml}");
    assert!(
        !yaml.contains(&main_sha),
        "inherited main commit must not be attributed to the task:\n{yaml}"
    );
}

#[test]
fn a_merge_commit_head_can_be_submitted_with_its_own_commits() {
    let (c, wt) = setup("T-F6");
    fs::write(c.repo.join("other.txt"), "main work\n").unwrap();
    git(&c.repo, &["add", "other.txt"]);
    commit(&c.repo, "other work on main");
    let main_sha = git(&c.repo, &["rev-parse", "HEAD"]);
    fs::write(wt.join("mine.txt"), "mine\n").unwrap();
    git(&wt, &["add", "mine.txt"]);
    commit(&wt, "mine");
    let mine = git(&wt, &["rev-parse", "HEAD"]);
    git(
        &wt,
        &[
            "-c",
            "user.email=a@b",
            "-c",
            "user.name=n",
            "merge",
            "-q",
            "--no-edit",
            "main",
        ],
    );
    let head = git(&wt, &["rev-parse", "HEAD"]);
    assert_ne!(head, mine, "HEAD is a merge commit");
    let (ok, out) = run(&c, &wt, &["finish", "--task", "T-F6"]);
    assert!(ok, "{out}");
    let yaml = fs::read_to_string(
        c.repo
            .join(".vwl/ledger/work_units")
            .join(format!("{head}.yaml")),
    )
    .unwrap();
    assert!(yaml.contains(&mine) && yaml.contains(&head), "{yaml}");
    assert!(
        !yaml.contains(&main_sha),
        "main's commit is not attributed to the task:\n{yaml}"
    );
}
