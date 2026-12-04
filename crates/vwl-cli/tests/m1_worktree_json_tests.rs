use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::{tempdir, TempDir};

const GB: u64 = 1024 * 1024 * 1024;

struct Ctx {
    repo: PathBuf,
    home: PathBuf,
    _repo_tmp: TempDir,
    _home_tmp: TempDir,
}

struct CmdOut {
    success: bool,
    stdout: String,
    stderr: String,
}

impl CmdOut {
    fn joined(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

fn run(c: &Ctx, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> CmdOut {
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
    CmdOut {
        success: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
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
    fs::write(c.repo.join("README.md"), "# worktree json\n").unwrap();
    git(&c.repo, &["add", "."]);
    git(&c.repo, &["commit", "-qm", "init"]);
    let out = run(
        &c,
        &c.repo,
        &["init", "--no-hooks", "--harness", "opencode"],
        &[],
    );
    assert!(out.success, "{}", out.joined());
    c
}

fn add_task(c: &Ctx, id: &str) {
    let out = run(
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
    assert!(out.success, "{}", out.joined());
}

fn take(c: &Ctx, id: &str) -> PathBuf {
    add_task(c, id);
    let out = run(c, &c.repo, &["take", "--task", id, "--node", "N101"], &[]);
    assert!(out.success, "{}", out.joined());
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

fn confirmed(c: &Ctx, id: &str) -> PathBuf {
    let wt = take(c, id);
    fake_target(&wt);
    commit_feature(&wt);
    let out = run(c, &wt, &["finish", "--task", id], &[]);
    assert!(out.success, "{}", out.joined());
    let out = run(
        c,
        &c.repo,
        &["validate", "--node", "N201", "--task", id],
        &[("VWL_DISK_AUTO_GC", "0")],
    );
    assert!(
        out.success && out.stdout.contains("Confirmed"),
        "{}",
        out.joined()
    );
    wt
}

fn list_json(c: &Ctx) -> serde_json::Value {
    let out = run(c, &c.repo, &["worktree", "list", "--json"], &[]);
    assert!(out.success, "{}", out.joined());
    serde_json::from_str(&out.stdout)
        .unwrap_or_else(|e| panic!("parse json: {e}: {}", out.joined()))
}

fn human(bytes: u64) -> String {
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn expected_table(json: &serde_json::Value) -> String {
    let worktrees = json["worktrees"].as_array().unwrap();
    let mut out = format!("{:<28} {:>10} {:>10}  STATE\n", "TASK", "TOTAL", "TARGET");
    for worktree in worktrees {
        out.push_str(&format!(
            "{:<28} {:>10} {:>10}  {}\n",
            worktree["task"].as_str().unwrap(),
            human(worktree["total_bytes"].as_u64().unwrap()),
            human(worktree["target_bytes"].as_u64().unwrap()),
            worktree["state"].as_str().unwrap(),
        ));
    }
    out.push_str(&format!(
        "{} worktree(s), {} total; reclaimable target/ space: {}\n",
        worktrees.len(),
        human(json["total_bytes"].as_u64().unwrap()),
        human(json["reclaimable_target_bytes"].as_u64().unwrap()),
    ));
    out
}

#[test]
fn worktree_list_json_empty_repo_has_empty_array_and_zero_totals() {
    let c = setup();
    let out = run(&c, &c.repo, &["worktree", "list", "--json"], &[]);
    assert!(out.success, "{}", out.joined());
    let parsed: serde_json::Value = serde_json::from_str(&out.stdout)
        .unwrap_or_else(|e| panic!("parse json: {e}: {}", out.joined()));
    assert_eq!(parsed["worktrees"].as_array().unwrap().len(), 0, "{parsed}");
    assert_eq!(parsed["total_bytes"].as_u64().unwrap(), 0, "{parsed}");
    assert_eq!(
        parsed["reclaimable_target_bytes"].as_u64().unwrap(),
        0,
        "{parsed}"
    );
}

#[test]
fn worktree_list_json_reports_active_and_confirmed_worktrees() {
    let c = setup();
    let active = take(&c, "T-ACTIVE");
    fake_target(&active);
    let _confirmed = confirmed(&c, "T-CONF");

    let parsed = list_json(&c);
    let worktrees = parsed["worktrees"].as_array().unwrap();
    assert_eq!(worktrees.len(), 2, "{parsed}");
    assert_eq!(
        worktrees[0]["task"].as_str().unwrap(),
        "T-ACTIVE",
        "{parsed}"
    );
    assert_eq!(
        worktrees[0]["state"].as_str().unwrap(),
        "ACTIVE",
        "{parsed}"
    );
    assert!(!worktrees[0]["reclaimable"].as_bool().unwrap(), "{parsed}");
    assert!(
        worktrees[0]["target_bytes"].as_u64().unwrap() > 0,
        "{parsed}"
    );

    assert_eq!(worktrees[1]["task"].as_str().unwrap(), "T-CONF", "{parsed}");
    assert_eq!(
        worktrees[1]["state"].as_str().unwrap(),
        "CONFIRMED",
        "{parsed}"
    );
    assert!(worktrees[1]["reclaimable"].as_bool().unwrap(), "{parsed}");
    assert!(
        worktrees[1]["target_bytes"].as_u64().unwrap() > 0,
        "{parsed}"
    );

    let total_bytes: u64 = worktrees
        .iter()
        .map(|worktree| worktree["total_bytes"].as_u64().unwrap())
        .sum();
    assert_eq!(
        parsed["total_bytes"].as_u64().unwrap(),
        total_bytes,
        "{parsed}"
    );
    assert_eq!(
        parsed["reclaimable_target_bytes"].as_u64().unwrap(),
        worktrees[1]["target_bytes"].as_u64().unwrap(),
        "{parsed}"
    );
}

#[test]
fn worktree_list_json_is_valid_single_json_object() {
    let c = setup();
    let out = run(&c, &c.repo, &["worktree", "list", "--json"], &[]);
    assert!(out.success, "{}", out.joined());
    let trimmed = out.stdout.trim();
    assert!(
        trimmed.starts_with('{') && trimmed.ends_with('}'),
        "{trimmed}"
    );
    assert!(
        serde_json::from_str::<serde_json::Value>(trimmed).is_ok(),
        "{trimmed}"
    );
}

#[test]
fn worktree_list_without_json_keeps_the_existing_table_format() {
    let c = setup();
    let active = take(&c, "T-ACTIVE");
    fake_target(&active);
    let _confirmed = confirmed(&c, "T-CONF");

    let json = list_json(&c);
    let out = run(&c, &c.repo, &["worktree", "list"], &[]);
    assert!(out.success, "{}", out.joined());
    assert_eq!(out.stdout, expected_table(&json));
}
