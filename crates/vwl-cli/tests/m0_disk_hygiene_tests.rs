//! M0-DISK-001: shared build cache, `vwl worktree list|gc`, automatic reclamation, doctor disk check,
//! free-disk floor.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::{tempdir, TempDir};

struct Ctx {
    repo: PathBuf,
    home: PathBuf,
    _repo_tmp: TempDir,
    _home_tmp: TempDir,
}

fn run(c: &Ctx, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vwl"));
    cmd.args(args)
        .current_dir(dir)
        .env("VWL_HOME", &c.home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env_remove("VWL_NODE")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("VWL_DISK_AUTO_GC")
        .env_remove("VWL_DISK_MIN_FREE_GB");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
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

fn setup() -> Ctx {
    let repo_tmp = tempdir().unwrap();
    let home_tmp = tempdir().unwrap();
    let c = Ctx {
        repo: repo_tmp.path().to_path_buf(),
        home: home_tmp.path().to_path_buf(),
        _repo_tmp: repo_tmp,
        _home_tmp: home_tmp,
    };
    git(&c.repo, &["init", "-q", "-b", "main"]);
    git(&c.repo, &["config", "user.email", "t@t"]);
    git(&c.repo, &["config", "user.name", "t"]);
    fs::write(c.repo.join("README.md"), "# disk\n").unwrap();
    git(&c.repo, &["add", "."]);
    git(&c.repo, &["commit", "-qm", "init"]);
    let (ok, out) = run(
        &c,
        &c.repo,
        &["init", "--no-hooks", "--harness", "opencode"],
        &[],
    );
    assert!(ok, "{out}");
    c
}

fn add_task(c: &Ctx, id: &str) {
    let (ok, out) = run(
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
            "test -f feature.txt",
            "--admit",
            "--non-interactive",
        ],
        &[],
    );
    assert!(ok, "{out}");
}

fn take(c: &Ctx, id: &str) -> PathBuf {
    add_task(c, id);
    let (ok, out) = run(c, &c.repo, &["take", "--task", id, "--node", "N101"], &[]);
    assert!(ok, "{out}");
    c.repo.join(".vwl/worktrees").join(id)
}

fn fake_target(wt: &Path) {
    fs::create_dir_all(wt.join("target/debug")).unwrap();
    fs::write(wt.join("target/debug/blob.bin"), vec![7u8; 256 * 1024]).unwrap();
}

fn commit_feature(wt: &Path) {
    fs::write(wt.join("feature.txt"), "done\n").unwrap();
    git(wt, &["add", "feature.txt"]);
    git(
        wt,
        &[
            "-c",
            "user.email=a@b",
            "-c",
            "user.name=n",
            "commit",
            "-qm",
            "feature",
        ],
    );
}

/// Take -> commit -> finish -> validate (N201): the task becomes Confirmed in the ledger.
fn confirmed(c: &Ctx, id: &str, env: &[(&str, &str)]) -> (PathBuf, String) {
    let wt = take(c, id);
    fake_target(&wt);
    commit_feature(&wt);
    let (ok, out) = run(c, &wt, &["finish", "--task", id], &[]);
    assert!(ok, "{out}");
    let (ok, out) = run(
        c,
        &c.repo,
        &["validate", "--node", "N201", "--task", id],
        env,
    );
    assert!(ok && out.contains("Confirmed"), "{out}");
    (wt, out)
}

#[test]
fn gc_is_a_dry_run_by_default_and_deletes_nothing() {
    let c = setup();
    let (wt, _) = confirmed(&c, "T-A", &[("VWL_DISK_AUTO_GC", "0")]);
    fake_target(&wt);
    let (ok, out) = run(&c, &c.repo, &["worktree", "gc", "--target-only"], &[]);
    assert!(ok, "{out}");
    assert!(out.contains("would remove target of T-A"), "{out}");
    let (ok, whole) = run(&c, &c.repo, &["worktree", "gc"], &[]);
    assert!(
        ok && whole.contains("would remove worktree of T-A") && wt.exists(),
        "{whole}"
    );
    assert!(out.contains("dry run"), "{out}");
    assert!(wt.join("target/debug/blob.bin").exists());
}

#[test]
fn gc_apply_target_only_removes_only_target_of_confirmed_tasks() {
    let c = setup();
    let (done, _) = confirmed(&c, "T-DONE", &[("VWL_DISK_AUTO_GC", "0")]);
    let active = take(&c, "T-ACTIVE");
    fake_target(&done);
    fake_target(&active);
    // squash-merge reality: the Confirmed candidate is NOT an ancestor of main, yet reclaimable
    let head = git(&done, &["rev-parse", "HEAD"]);
    let anc = Command::new("git")
        .args(["merge-base", "--is-ancestor", &head, "main"])
        .current_dir(&c.repo)
        .status()
        .unwrap();
    assert!(!anc.success());

    let (ok, out) = run(
        &c,
        &c.repo,
        &["worktree", "gc", "--apply", "--target-only"],
        &[],
    );
    assert!(ok, "{out}");
    assert!(!done.join("target").exists(), "{out}");
    assert!(done.join("TASK.md").exists(), "the worktree itself is kept");
    assert!(done.join("feature.txt").exists());
    assert!(
        active.join("target/debug/blob.bin").exists(),
        "unconfirmed task untouched"
    );
    assert!(out.contains("skipped T-ACTIVE"), "{out}");
}

#[test]
fn gc_never_touches_a_dirty_worktree() {
    let c = setup();
    let (wt, _) = confirmed(&c, "T-DIRTY", &[("VWL_DISK_AUTO_GC", "0")]);
    fake_target(&wt);
    fs::write(wt.join("feature.txt"), "edited but not committed\n").unwrap();
    let (ok, out) = run(
        &c,
        &c.repo,
        &["worktree", "gc", "--apply", "--target-only"],
        &[],
    );
    assert!(ok, "{out}");
    assert!(wt.join("target/debug/blob.bin").exists(), "{out}");
    assert!(
        out.contains("skipped T-DIRTY") && out.contains("uncommitted"),
        "{out}"
    );
}

#[test]
fn gc_never_touches_a_worktree_used_by_a_running_process() {
    let c = setup();
    let (wt, _) = confirmed(&c, "T-BUSY", &[("VWL_DISK_AUTO_GC", "0")]);
    fake_target(&wt);
    let mut busy = Command::new("sh")
        .args(["-c", "sleep 30; true"])
        .arg(wt.to_string_lossy().to_string())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let (ok, out) = run(
        &c,
        &c.repo,
        &["worktree", "gc", "--apply", "--target-only"],
        &[],
    );
    let _ = busy.kill();
    let _ = busy.wait();
    assert!(ok, "{out}");
    assert!(wt.join("target/debug/blob.bin").exists(), "{out}");
    assert!(
        out.contains("skipped T-BUSY") && out.contains("running process"),
        "{out}"
    );
}

#[test]
fn full_gc_removes_a_confirmed_clean_worktree_but_not_others() {
    let c = setup();
    let (done, _) = confirmed(&c, "T-FULL", &[("VWL_DISK_AUTO_GC", "0")]);
    let active = take(&c, "T-KEEP");
    let (ok, out) = run(&c, &c.repo, &["worktree", "gc", "--apply"], &[]);
    assert!(ok, "{out}");
    assert!(!done.exists(), "{out}");
    assert!(active.exists());
}

#[test]
fn list_shows_state_sizes_and_reclaimable_space() {
    let c = setup();
    let (_done, _) = confirmed(&c, "T-L1", &[("VWL_DISK_AUTO_GC", "0")]);
    let active = take(&c, "T-L2");
    fake_target(&active);
    let (ok, out) = run(&c, &c.repo, &["worktree", "list"], &[]);
    assert!(ok, "{out}");
    assert!(out.contains("T-L1") && out.contains("CONFIRMED"), "{out}");
    assert!(out.contains("T-L2") && out.contains("ACTIVE"), "{out}");
    assert!(out.contains("reclaimable target/ space"), "{out}");
}

#[test]
fn confirmed_decision_triggers_automatic_target_removal() {
    let c = setup();
    let (wt, out) = confirmed(&c, "T-AUTO", &[]);
    assert!(out.contains("[VWL disk] auto-gc"), "{out}");
    assert!(
        !wt.join("target").exists(),
        "target removed right after Confirmed: {out}"
    );
    assert!(wt.join("feature.txt").exists());
    let log = fs::read_to_string(c.repo.join(".vwl/cache/disk_gc.jsonl")).unwrap();
    assert!(
        log.contains("decision confirmed") && log.contains("bytes_reclaimed"),
        "{log}"
    );
}

#[test]
fn auto_gc_can_be_disabled() {
    let c = setup();
    let (wt, out) = confirmed(&c, "T-OFF", &[("VWL_DISK_AUTO_GC", "0")]);
    assert!(!out.contains("[VWL disk] auto-gc"), "{out}");
    assert!(wt.join("target/debug/blob.bin").exists());
}

#[test]
fn starting_new_work_sweeps_older_confirmed_worktrees_but_not_in_progress_ones() {
    let c = setup();
    let (old, _) = confirmed(&c, "T-OLD", &[("VWL_DISK_AUTO_GC", "0")]);
    assert!(old.join("target").exists());
    let busy = take(&c, "T-WIP");
    assert!(
        !old.join("target").exists(),
        "sweep at new worktree creation"
    );
    fake_target(&busy);
    let _new = take(&c, "T-NEW");
    assert!(
        busy.join("target/debug/blob.bin").exists(),
        "in-progress task untouched"
    );
}

#[test]
fn doctor_reports_disk_level_with_the_gc_command() {
    let c = setup();
    let wt = take(&c, "T-D1");
    fake_target(&wt);
    fs::write(
        c.repo.join(".vwl/disk.yaml"),
        "warn_gb: 0\ncritical_gb: 1000000\n",
    )
    .unwrap();
    let (_, out) = run(&c, &c.repo, &["doctor"], &[]);
    assert!(out.contains("disk: WARN"), "{out}");
    assert!(out.contains("vwl worktree gc"), "{out}");
    fs::write(
        c.repo.join(".vwl/disk.yaml"),
        "warn_gb: 0\ncritical_gb: 0\n",
    )
    .unwrap();
    let (_, out) = run(&c, &c.repo, &["doctor"], &[]);
    assert!(out.contains("disk: CRITICAL"), "{out}");
    fs::write(
        c.repo.join(".vwl/disk.yaml"),
        "warn_gb: 1000000\ncritical_gb: 2000000\n",
    )
    .unwrap();
    let (_, out) = run(&c, &c.repo, &["doctor"], &[]);
    assert!(out.contains("disk: OK"), "{out}");
}

#[test]
fn free_disk_floor_blocks_new_worktrees_with_a_plain_reason() {
    let c = setup();
    add_task(&c, "T-FLOOR");
    let (ok, out) = run(
        &c,
        &c.repo,
        &["take", "--task", "T-FLOOR", "--node", "N101"],
        &[("VWL_DISK_MIN_FREE_GB", "999999999")],
    );
    assert!(!ok, "{out}");
    assert!(
        out.contains("BUDGET_BLOCKED") && out.contains("vwl worktree gc"),
        "{out}"
    );
    assert!(!c.repo.join(".vwl/worktrees/T-FLOOR").exists());
}

#[test]
fn harness_builds_share_one_target_dir() {
    let c = setup();
    let bin = tempdir().unwrap();
    let script = bin.path().join("opencode");
    fs::write(
        &script,
        "#!/bin/sh\npwd > ctd-cwd.txt\nprintf '%s' \"$CARGO_TARGET_DIR\" > ctd.txt\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut seen = Vec::new();
    for id in ["T-S1", "T-S2"] {
        add_task(&c, id);
        let (ok, out) = run(&c, &c.repo, &["claim", id, "--actor", "N101"], &[]);
        assert!(ok, "{out}");
        let (ok, out) = run(
            &c,
            &c.repo,
            &["wu", "begin", id, "--node", "N101", "--harness", "opencode"],
            &[],
        );
        assert!(ok, "{out}");
        let (_ok, _out) = run(
            &c,
            &c.repo,
            &[
                "dev",
                "--task",
                id,
                "--node",
                "N101",
                "--harness",
                "opencode",
            ],
            &[("PATH", &path), ("VWL_NODE", "N101")],
        );
        let wt = c.repo.join(".vwl/worktrees").join(id);
        seen.push(fs::read_to_string(wt.join("ctd.txt")).unwrap_or_default());
    }
    let expected = c.repo.join(".vwl/cache/target");
    assert_eq!(seen[0], seen[1], "two worktrees share one target dir");
    assert_eq!(
        fs::canonicalize(&seen[0]).unwrap_or_else(|_| PathBuf::from(&seen[0])),
        fs::canonicalize(&c.repo).unwrap().join(".vwl/cache/target"),
        "{seen:?} vs {expected:?}"
    );
    let (ok, out) = run(
        &c,
        &c.repo,
        &[
            "dev",
            "--task",
            "T-S1",
            "--node",
            "N101",
            "--harness",
            "opencode",
        ],
        &[
            ("PATH", &path),
            ("VWL_NODE", "N101"),
            ("VWL_SHARED_TARGET", "0"),
        ],
    );
    let _ = (ok, out);
    let opt_out =
        fs::read_to_string(c.repo.join(".vwl/worktrees/T-S1/ctd.txt")).unwrap_or_default();
    assert_eq!(opt_out, "", "VWL_SHARED_TARGET=0 opts out");
}
