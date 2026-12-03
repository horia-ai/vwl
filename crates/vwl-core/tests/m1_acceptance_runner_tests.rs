use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use tempfile::tempdir;
use vwl_core::acceptance::AcceptanceRunner;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn git(dir: &Path, args: &[&str]) -> String {
    for var in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
    ] {
        std::env::remove_var(var);
    }
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Returns (tempdir, repo, base_sha, candidate_sha). Candidate adds feature.txt.
fn repo_with_candidate() -> (tempfile::TempDir, PathBuf, String, String) {
    let t = tempdir().unwrap();
    let repo = t.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["config", "user.name", "t"]);
    fs::write(repo.join("README.md"), "x\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    fs::write(repo.join("feature.txt"), "feature\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "candidate"]);
    let cand = git(&repo, &["rev-parse", "HEAD"]);
    (t, repo, base, cand)
}

fn cmds(c: &[&str]) -> Vec<String> {
    c.iter().map(|s| s.to_string()).collect()
}

#[test]
fn test_passing_acceptance_runs_against_candidate_tree_not_working_tree() {
    let (_t, repo, _base, cand) = repo_with_candidate();
    // Dirty the live working tree: the candidate state must still be what is verified.
    fs::remove_file(repo.join("feature.txt")).unwrap();
    let report = AcceptanceRunner::new(30)
        .run(
            &repo,
            "T-1",
            &cand,
            &cmds(&["test -f feature.txt", "grep -q feature feature.txt"]),
        )
        .unwrap();
    assert!(report.passed);
    assert_eq!(report.results.len(), 2);
    assert!(report
        .results
        .iter()
        .all(|r| r.exit_code == Some(0) && !r.timed_out));
    assert_eq!(report.candidate, cand);
    assert!(!report.results[0].stdout_digest.is_empty());
}

#[test]
fn test_same_acceptance_fails_on_base_and_reports_exit_code() {
    let (_t, repo, base, cand) = repo_with_candidate();
    let on_base = AcceptanceRunner::new(30)
        .run(&repo, "T-1", &base, &cmds(&["test -f feature.txt"]))
        .unwrap();
    assert!(!on_base.passed);
    assert_eq!(on_base.results[0].exit_code, Some(1));
    let failing = AcceptanceRunner::new(30)
        .run(&repo, "T-1", &cand, &cmds(&["exit 3"]))
        .unwrap();
    assert!(!failing.passed);
    assert_eq!(failing.results[0].exit_code, Some(3));
}

#[test]
fn test_failure_does_not_stop_later_commands_but_overall_fails() {
    let (_t, repo, _b, cand) = repo_with_candidate();
    let r = AcceptanceRunner::new(30)
        .run(
            &repo,
            "T-1",
            &cand,
            &cmds(&["exit 1", "test -f feature.txt"]),
        )
        .unwrap();
    assert!(!r.passed);
    assert_eq!(r.results.len(), 2);
    assert_eq!(r.results[1].exit_code, Some(0));
}

#[test]
fn test_timeout_kills_command_and_fails() {
    let (_t, repo, _b, cand) = repo_with_candidate();
    let start = std::time::Instant::now();
    let r = AcceptanceRunner::new(1)
        .run(&repo, "T-1", &cand, &cmds(&["sleep 20"]))
        .unwrap();
    assert!(start.elapsed().as_secs() < 10);
    assert!(!r.passed);
    assert!(r.results[0].timed_out);
    assert_eq!(r.results[0].exit_code, None);
}

#[test]
fn test_sensitive_env_is_scrubbed_from_acceptance_commands() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, repo, _b, cand) = repo_with_candidate();
    std::env::set_var("GH_TOKEN", "super-secret");
    let r = AcceptanceRunner::new(30)
        .run(&repo, "T-1", &cand, &cmds(&["test -z \"$GH_TOKEN\""]))
        .unwrap();
    std::env::remove_var("GH_TOKEN");
    assert!(r.passed, "GH_TOKEN leaked into acceptance command");
}

#[test]
fn test_temporary_worktree_is_removed_after_run() {
    let (_t, repo, _b, cand) = repo_with_candidate();
    AcceptanceRunner::new(30)
        .run(&repo, "T-1", &cand, &cmds(&["true"]))
        .unwrap();
    let list = git(&repo, &["worktree", "list", "--porcelain"]);
    assert_eq!(list.matches("worktree ").count(), 1, "{list}");
}

#[test]
fn test_empty_acceptance_and_bad_candidate_are_rejected() {
    let (_t, repo, _b, cand) = repo_with_candidate();
    let empty = AcceptanceRunner::new(30).run(&repo, "T-1", &cand, &[]);
    assert!(empty.unwrap_err().to_string().contains("no acceptance"));
    let bad = AcceptanceRunner::new(30).run(&repo, "T-1", "not-a-sha; rm -rf /", &cmds(&["true"]));
    assert!(bad.is_err());
    let missing = AcceptanceRunner::new(30).run(&repo, "T-1", &"0".repeat(40), &cmds(&["true"]));
    assert!(missing.is_err());
}

#[test]
fn test_setup_commands_prepare_clean_checkout_before_acceptance() {
    let (_t, repo, _b, cand) = repo_with_candidate();
    // A clean checkout has no dependencies installed; setup provides them.
    let without = AcceptanceRunner::new(30)
        .run(&repo, "T-1", &cand, &cmds(&["test -f .deps-installed"]))
        .unwrap();
    assert!(!without.passed);
    let with = AcceptanceRunner::new(30)
        .with_setup(cmds(&["touch .deps-installed"]))
        .run(&repo, "T-1", &cand, &cmds(&["test -f .deps-installed"]))
        .unwrap();
    assert!(with.passed);
    assert_eq!(
        with.results.len(),
        1,
        "setup must not count as an acceptance proof"
    );
}

#[test]
fn test_failing_setup_invalidates_verification_instead_of_failing_the_task() {
    let (_t, repo, _b, cand) = repo_with_candidate();
    let err = AcceptanceRunner::new(30)
        .with_setup(cmds(&["exit 7"]))
        .run(&repo, "T-1", &cand, &cmds(&["true"]))
        .unwrap_err()
        .to_string();
    assert!(err.contains("setup") && err.contains("exit 7"), "{err}");
}

#[test]
fn test_acceptance_output_tails_are_sanitized_before_they_can_reach_the_ledger() {
    let (_t, repo, _b, cand) = repo_with_candidate();
    let token = format!("{}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let cmd = format!("echo 'leaked token={token}'; echo 'stderr {token}' >&2; exit 1");
    let r = AcceptanceRunner::new(30)
        .run(&repo, "T-1", &cand, &cmds(&[&cmd]))
        .unwrap();
    assert!(
        !r.results[0].stdout_tail.contains(&token),
        "{}",
        r.results[0].stdout_tail
    );
    assert!(
        !r.results[0].stderr_tail.contains(&token),
        "{}",
        r.results[0].stderr_tail
    );
    assert!(r.results[0].stdout_tail.contains("[REDACTED:"));
}

#[test]
fn test_validator_control_plane_env_does_not_leak_into_acceptance_commands() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_t, repo, _b, cand) = repo_with_candidate();
    for v in [
        "VWL_VERIFY_SETUP",
        "VWL_VERIFY_TIMEOUT_SECS",
        "VWL_NODE",
        "VWL_STRICT_ISOLATION",
    ] {
        std::env::set_var(v, "leak");
    }
    let r = AcceptanceRunner::new(30)
        .run(
            &repo,
            "T-1",
            &cand,
            &cmds(&["test -z \"$VWL_VERIFY_SETUP$VWL_VERIFY_TIMEOUT_SECS$VWL_NODE$VWL_STRICT_ISOLATION\""]),
        )
        .unwrap();
    for v in [
        "VWL_VERIFY_SETUP",
        "VWL_VERIFY_TIMEOUT_SECS",
        "VWL_NODE",
        "VWL_STRICT_ISOLATION",
    ] {
        std::env::remove_var(v);
    }
    assert!(
        r.passed,
        "VWL_* control variables leaked into the candidate's commands"
    );
}
