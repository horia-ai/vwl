use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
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

fn confirmed(c: &Ctx, id: &str, env: &[(&str, &str)]) -> PathBuf {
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
    wt
}

const GB: u64 = 1024 * 1024 * 1024;

fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    let mut total = 0;
    if let Ok(rd) = fs::read_dir(path) {
        for entry in rd.flatten() {
            total += dir_size(&entry.path());
        }
    }
    total
}

fn human(bytes: u64) -> String {
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[test]
fn worktree_list_json_empty_repo_has_empty_array_and_zero_totals() {
    let c = setup();
    let (ok, out) = run(&c, &c.repo, &["worktree", "list", "--json"], &[]);
    assert!(ok, "{out}");

    let parsed: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("parse failed: {e}: {out}"));
    assert_eq!(
        parsed,
        json!({
            "worktrees": [],
            "total_bytes": 0,
            "reclaimable_target_bytes": 0,
        })
    );
}

#[test]
fn worktree_list_json_reports_active_and_confirmed_worktrees() {
    let c = setup();
    let active = take(&c, "T-ACTIVE");
    fake_target(&active);
    let confirmed = confirmed(&c, "T-CONFIRMED", &[("VWL_DISK_AUTO_GC", "0")]);

    let active_total = dir_size(&active);
    let active_target = dir_size(&active.join("target"));
    let confirmed_total = dir_size(&confirmed);
    let confirmed_target = dir_size(&confirmed.join("target"));

    let (ok, out) = run(&c, &c.repo, &["worktree", "list", "--json"], &[]);
    assert!(ok, "{out}");

    let parsed: serde_json::Value =
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("parse failed: {e}: {out}"));
    assert_eq!(
        parsed,
        json!({
            "worktrees": [
                {
                    "task": "T-ACTIVE",
                    "total_bytes": active_total,
                    "target_bytes": active_target,
                    "state": "ACTIVE",
                    "reclaimable": false,
                },
                {
                    "task": "T-CONFIRMED",
                    "total_bytes": confirmed_total,
                    "target_bytes": confirmed_target,
                    "state": "CONFIRMED",
                    "reclaimable": true,
                }
            ],
            "total_bytes": active_total + confirmed_total,
            "reclaimable_target_bytes": confirmed_target,
        })
    );
}

#[test]
fn worktree_list_without_json_keeps_existing_table_output() {
    let c = setup();
    let active = take(&c, "T-ACTIVE");
    fake_target(&active);
    let confirmed = confirmed(&c, "T-CONFIRMED", &[("VWL_DISK_AUTO_GC", "0")]);

    let active_total = dir_size(&active);
    let active_target = dir_size(&active.join("target"));
    let confirmed_total = dir_size(&confirmed);
    let confirmed_target = dir_size(&confirmed.join("target"));
    let total = active_total + confirmed_total;

    let expected = format!(
        "{:<28} {:>10} {:>10}  STATE\n{:<28} {:>10} {:>10}  ACTIVE\n{:<28} {:>10} {:>10}  CONFIRMED\n{} worktree(s), {} total; reclaimable target/ space: {}\n",
        "TASK",
        "TOTAL",
        "TARGET",
        "T-ACTIVE",
        human(active_total),
        human(active_target),
        "T-CONFIRMED",
        human(confirmed_total),
        human(confirmed_target),
        2,
        human(total),
        human(confirmed_target)
    );

    let (ok, out) = run(&c, &c.repo, &["worktree", "list"], &[]);
    assert!(ok, "{out}");
    assert_eq!(out, expected);
}
