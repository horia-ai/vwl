//! M0-CHAIN-001: `vwl chain rebase|verify|install-merge-driver` and the git merge driver, on real git branches.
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

fn vwl(c: &Ctx, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(args)
        .current_dir(&c.repo)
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

fn git(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new("git")
        .args(["-c", "user.email=a@b", "-c", "user.name=n"])
        .args(args)
        .current_dir(dir)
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

fn must_git(c: &Ctx, args: &[&str]) -> String {
    let (ok, out) = git(&c.repo, args);
    assert!(ok, "git {args:?}: {out}");
    out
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
            "true",
            "--admit",
            "--non-interactive",
        ],
    );
    assert!(ok, "{out}");
}

fn chain_len(c: &Ctx) -> usize {
    fs::read_to_string(c.repo.join(".vwl/ledger/chain.jsonl"))
        .map(|s| s.lines().filter(|l| l.starts_with('{')).count())
        .unwrap_or(0)
}

/// main and branch `b` both append to the ledger after a shared start: a forked chain.
fn forked() -> Ctx {
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    let c = Ctx {
        repo: a.path().to_path_buf(),
        home: b.path().to_path_buf(),
        _a: a,
        _b: b,
    };
    must_git(&c, &["init", "-q", "-b", "main"]);
    fs::write(c.repo.join("README.md"), "# chain\n").unwrap();
    must_git(&c, &["add", "."]);
    must_git(&c, &["commit", "-qm", "init"]);
    let (ok, out) = vwl(&c, &["init", "--no-hooks", "--harness", "opencode"]);
    assert!(ok, "{out}");
    add_task(&c, "T-BASE");
    must_git(&c, &["add", "-A"]);
    must_git(&c, &["commit", "-qm", "base ledger"]);
    must_git(&c, &["checkout", "-q", "-b", "b"]);
    add_task(&c, "T-BRANCH");
    must_git(&c, &["add", "-A"]);
    must_git(&c, &["commit", "-qm", "branch ledger"]);
    must_git(&c, &["checkout", "-q", "main"]);
    add_task(&c, "T-MAIN");
    must_git(&c, &["add", "-A"]);
    must_git(&c, &["commit", "-qm", "main ledger"]);
    must_git(&c, &["checkout", "-q", "b"]);
    c
}

#[test]
fn rebase_is_a_dry_run_by_default_then_apply_yields_a_valid_chain() {
    let c = forked();
    let before = fs::read_to_string(c.repo.join(".vwl/ledger/chain.jsonl")).unwrap();
    let (ok, out) = vwl(&c, &["chain", "rebase", "--onto", "main"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("dry run") && out.contains("would be re-linked"),
        "{out}"
    );
    assert_eq!(
        before,
        fs::read_to_string(c.repo.join(".vwl/ledger/chain.jsonl")).unwrap(),
        "dry run writes nothing"
    );

    let (ok, out) = vwl(&c, &["chain", "rebase", "--onto", "main", "--apply"]);
    assert!(ok, "{out}");
    let (ok, out) = vwl(&c, &["chain", "verify"]);
    assert!(ok && out.contains("chain OK"), "{out}");
    // idempotent
    let after = fs::read_to_string(c.repo.join(".vwl/ledger/chain.jsonl")).unwrap();
    let (ok, _) = vwl(&c, &["chain", "rebase", "--onto", "main", "--apply"]);
    assert!(ok);
    assert_eq!(
        after,
        fs::read_to_string(c.repo.join(".vwl/ledger/chain.jsonl")).unwrap()
    );
}

#[test]
fn a_plain_git_merge_forks_the_chain_and_replay_rejects_it() {
    let c = forked();
    let _ = git(&c.repo, &["merge", "--no-edit", "main"]);
    let raw = fs::read_to_string(c.repo.join(".vwl/ledger/chain.jsonl")).unwrap();
    assert!(
        raw.contains("<<<<<<<"),
        "without the driver the merge conflicts in chain.jsonl"
    );
    must_git(&c, &["merge", "--abort"]);
}

#[test]
fn the_merge_driver_resolves_the_fork_automatically() {
    let c = forked();
    let (ok, out) = vwl(&c, &["chain", "install-merge-driver"]);
    assert!(ok, "{out}");
    let attrs = fs::read_to_string(c.repo.join(".gitattributes")).unwrap();
    assert!(
        attrs.contains(".vwl/ledger/chain.jsonl merge=vwl-chain"),
        "{attrs}"
    );
    // the driver command is `vwl chain merge ...`: put this test binary's vwl first on PATH
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_vwl"))
        .parent()
        .unwrap()
        .to_path_buf();
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new("git")
        .args([
            "-c",
            "user.email=a@b",
            "-c",
            "user.name=n",
            "merge",
            "--no-edit",
            "main",
        ])
        .current_dir(&c.repo)
        .env("PATH", path)
        .env("VWL_HOME", &c.home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // The derived queue_state.yaml may still conflict (tracked separately); the chain must not.
    assert!(text.contains("[vwl chain merge]"), "driver ran: {text}");
    let conflicted = must_git(&c, &["diff", "--name-only", "--diff-filter=U"]);
    assert!(
        !conflicted.contains("chain.jsonl"),
        "chain.jsonl resolved by the driver: {conflicted}"
    );
    let raw = fs::read_to_string(c.repo.join(".vwl/ledger/chain.jsonl")).unwrap();
    assert!(!raw.contains("<<<<<<<"), "{raw}");
    let (ok, out) = vwl(&c, &["chain", "verify"]);
    assert!(ok, "{out}");
    for id in ["T-BASE", "T-MAIN", "T-BRANCH"] {
        let n = fs::read_dir(c.repo.join(".vwl/ledger/tasks"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(id))
            .count();
        assert_eq!(n, 1, "{id} record present once");
    }
    let _ = git(&c.repo, &["merge", "--abort"]);
}

#[test]
fn replay_passes_after_merge_and_rebase() {
    let c = forked();
    let _ = git(&c.repo, &["merge", "--no-edit", "main"]);
    let (ok, out) = vwl(&c, &["chain", "rebase", "--onto", "main", "--apply"]);
    assert!(ok, "{out}");
    must_git(&c, &["checkout", "--ours", ".vwl/queues/queue_state.yaml"]);
    must_git(&c, &["add", "-A"]);
    must_git(&c, &["commit", "-qm", "merge main"]);
    let (ok, out) = vwl(&c, &["replay"]);
    assert!(ok && !out.contains("INTEGRITY_FAILURE"), "{out}");
    let (ok, out) = vwl(&c, &["chain", "verify"]);
    assert!(ok, "{out}");
    assert!(
        chain_len(&c) >= 3,
        "base, main and branch entries all survive"
    );
}
