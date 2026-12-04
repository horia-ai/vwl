//! M0-CERTHEAD-001 (#498): the loop validates the task's newest candidate (ledger order), not the
//! one whose commit sha happens to sort last.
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

fn git(dir: &Path, args: &[&str], date: Option<&str>) -> String {
    let mut c = Command::new("git");
    c.args(["-c", "user.email=a@b", "-c", "user.name=n"])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE");
    if let Some(d) = date {
        c.env("GIT_COMMITTER_DATE", d).env("GIT_AUTHOR_DATE", d);
    }
    let o = c.output().unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).trim().to_string()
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
    git(&c.repo, &["init", "-q", "-b", "main"], None);
    fs::write(c.repo.join("README.md"), "# head\n").unwrap();
    git(&c.repo, &["add", "."], None);
    git(&c.repo, &["commit", "-qm", "init"], None);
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

#[test]
fn newer_candidate_is_validated_even_when_its_sha_sorts_first() {
    newer_candidate_is_validated(true);
}

#[test]
fn newer_candidate_is_validated_even_when_its_sha_sorts_last() {
    newer_candidate_is_validated(false);
}

fn newer_candidate_is_validated(newer_sorts_first: bool) {
    let c = setup();
    let id = "T-HEAD";
    let (ok, out) = vwl(
        &c,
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
    let (ok, out) = vwl(&c, &c.repo, &["take", "--task", id, "--node", "N101"], &[]);
    assert!(ok, "{out}");
    let wt = c.repo.join(".vwl/worktrees").join(id);

    // candidate 1
    fs::write(wt.join("one.txt"), "one\n").unwrap();
    git(&wt, &["add", "one.txt"], None);
    git(&wt, &["commit", "-qm", "one"], None);
    let first = git(&wt, &["rev-parse", "HEAD"], None);
    let (ok, out) = vwl(&c, &wt, &["finish", "--task", id], &[]);
    assert!(ok, "{out}");

    // candidate 2: re-date the commit until its sha sorts BEFORE candidate 1 (adversarial for sha ordering)
    fs::write(wt.join("two.txt"), "two\n").unwrap();
    git(&wt, &["add", "two.txt"], None);
    let mut sha = String::new();
    for i in 0..200 {
        let date = format!("2026-01-01T00:00:{:02}Z", i % 60 + 1);
        let date = format!("{}+0000", date.trim_end_matches('Z'));
        let _ = git(&wt, &["commit", "-qm", "two", "--allow-empty"], Some(&date));
        sha = git(&wt, &["rev-parse", "HEAD"], None);
        if (sha < first) == newer_sorts_first {
            break;
        }
        git(&wt, &["reset", "-q", "--soft", "HEAD~1"], None);
        fs::write(wt.join("pad.txt"), format!("pad {i}\n")).unwrap();
        git(&wt, &["add", "pad.txt"], None);
    }
    assert_eq!(
        sha < first,
        newer_sorts_first,
        "could not construct the sha ordering"
    );
    let (ok, out) = vwl(&c, &wt, &["finish", "--task", id], &[]);
    assert!(ok, "{out}");
    let head = git(&wt, &["rev-parse", "HEAD"], None);
    assert_eq!(head, sha);

    // the scope admits the task: link it to an issue
    let dir = c.repo.join(".vwl/ledger/intake");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("links.yaml"),
        format!("task_issue:\n  {id}: 4\ndescendants: {{}}\n"),
    )
    .unwrap();
    let (ok, out) = vwl(
        &c,
        &c.repo,
        &[
            "factory",
            "start",
            "issue",
            "4",
            "--runtime",
            "scripted",
            "--once",
            "--interval-secs",
            "0",
        ],
        &[("VWL_FACTORY_DEV_CMD", "true")],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains(&format!("Validating {id} @ {}", &head[..12])),
        "the loop must validate the branch HEAD {head}, not {first}:\n{out}"
    );
    assert!(
        !out.contains(&first[..12]),
        "the older candidate must not be validated:\n{out}"
    );
}
