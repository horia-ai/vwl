//! M0-DISK-001: disk hygiene for task worktrees.
//!
//! Every task worktree used to build into its own `target/` (2-3 GB each, 57 GB for 32 tasks).
//! This module (1) points harness builds at one shared cache, (2) lists worktrees with sizes and
//! ledger state, (3) garbage-collects `target/` (and optionally whole worktrees) of tasks whose work is
//! Confirmed, with a dry-run default, (4) runs that sweep automatically, and (5) enforces a free-disk
//! floor before a new worktree is created.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use vwl_core::decision::DecisionOutcome;
use vwl_core::error::{Result, VwlError};
use vwl_core::LocalLedger;

const GB: u64 = 1024 * 1024 * 1024;
pub const DEFAULT_WARN_GB: u64 = 20;
pub const DEFAULT_CRITICAL_GB: u64 = 50;
pub const DEFAULT_MIN_FREE_GB: u64 = 10;

#[derive(Debug, Clone)]
pub struct DiskConfig {
    pub auto_gc: bool,
    pub warn_gb: u64,
    pub critical_gb: u64,
    pub min_free_gb: u64,
}

impl DiskConfig {
    /// `.vwl/disk.yaml` (optional) overridden by `VWL_DISK_AUTO_GC=0|1` and `VWL_DISK_MIN_FREE_GB`.
    pub fn load(repo_root: &Path) -> Self {
        let mut cfg = DiskConfig {
            auto_gc: true,
            warn_gb: DEFAULT_WARN_GB,
            critical_gb: DEFAULT_CRITICAL_GB,
            min_free_gb: DEFAULT_MIN_FREE_GB,
        };
        if let Ok(raw) = fs::read_to_string(repo_root.join(".vwl").join("disk.yaml")) {
            if let Ok(v) = serde_yaml::from_str::<serde_yaml::Value>(&raw) {
                if let Some(b) = v.get("auto_gc").and_then(|x| x.as_bool()) {
                    cfg.auto_gc = b;
                }
                for (key, slot) in [
                    ("warn_gb", &mut cfg.warn_gb),
                    ("critical_gb", &mut cfg.critical_gb),
                    ("min_free_gb", &mut cfg.min_free_gb),
                ] {
                    if let Some(n) = v.get(key).and_then(|x| x.as_u64()) {
                        *slot = n;
                    }
                }
            }
        }
        if let Ok(v) = std::env::var("VWL_DISK_AUTO_GC") {
            cfg.auto_gc = !matches!(v.trim(), "0" | "false" | "off" | "no");
        }
        if let Some(n) = std::env::var("VWL_DISK_MIN_FREE_GB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
        {
            cfg.min_free_gb = n;
        }
        cfg
    }
}

/// Root of the main checkout for a path that may be inside `.vwl/worktrees/<task>`.
pub fn main_root_of(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    match s.find("/.vwl/worktrees/") {
        Some(i) => PathBuf::from(&s[..i]),
        None => path.to_path_buf(),
    }
}

/// One shared Cargo target directory per repository (`VWL_TARGET_DIR` overrides; `VWL_SHARED_TARGET=0` opts out).
pub fn shared_target_dir(work_dir: &Path) -> Option<PathBuf> {
    if std::env::var("VWL_SHARED_TARGET").as_deref() == Ok("0") {
        return None;
    }
    if let Ok(dir) = std::env::var("VWL_TARGET_DIR") {
        if !dir.trim().is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    Some(
        main_root_of(work_dir)
            .join(".vwl")
            .join("cache")
            .join("target"),
    )
}

pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_symlink() {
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

/// Free bytes on the filesystem holding `path` (via `df -k`).
pub fn free_bytes(path: &Path) -> Option<u64> {
    let out = Command::new("df").arg("-k").arg(path).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    cols.get(3)?.parse::<u64>().ok().map(|kb| kb * 1024)
}

#[derive(Debug, Clone)]
pub struct WorktreeInfo {
    pub task: String,
    pub path: PathBuf,
    pub total_bytes: u64,
    pub target_bytes: u64,
    pub confirmed: bool,
    pub dirty: bool,
    pub in_use: bool,
}

impl WorktreeInfo {
    pub fn state(&self) -> &'static str {
        if self.dirty {
            "DIRTY"
        } else if self.in_use {
            "IN_USE"
        } else if self.confirmed {
            "CONFIRMED"
        } else {
            "ACTIVE"
        }
    }
    /// Confirmed, clean and not used by a running process.
    pub fn reclaimable(&self) -> bool {
        self.confirmed && !self.dirty && !self.in_use
    }
}

fn confirmed_tasks(repo_root: &Path) -> std::collections::HashSet<String> {
    let mut set = std::collections::HashSet::new();
    let Ok(ledger) = LocalLedger::new(repo_root) else {
        return set;
    };
    let decisions = ledger.get_decisions().unwrap_or_default();
    for wu in ledger.get_work_units().unwrap_or_default() {
        if decisions.iter().any(|d| {
            d.outcome == DecisionOutcome::Confirmed
                && (d.subject == wu.commit || d.subject == wu.candidate)
        }) {
            set.insert(wu.task);
        }
    }
    set
}

/// Tracked files modified/staged (TASK.md ignored): untracked and ignored files such as `target/` do not count.
fn is_dirty(worktree: &Path) -> bool {
    let out = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=no"])
        .current_dir(worktree)
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .lines()
            .any(|l| !l.trim_end().ends_with("TASK.md")),
        Err(_) => true,
    }
}

/// A running process whose command line mentions the worktree path (cargo, rustc, a harness...).
fn is_in_use(worktree: &Path) -> bool {
    // macOS reports /var/... and /private/var/... for the same directory: match every spelling.
    let mut needles = vec![worktree.to_string_lossy().to_string()];
    if let Ok(canon) = fs::canonicalize(worktree) {
        needles.push(canon.to_string_lossy().to_string());
    }
    let extra: Vec<String> = needles
        .iter()
        .filter_map(|n| n.strip_prefix("/private").map(str::to_string))
        .collect();
    needles.extend(extra);
    let Ok(out) = Command::new("ps").args(["-axo", "command"]).output() else {
        return true;
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| !l.contains("ps -axo") && needles.iter().any(|n| l.contains(n.as_str())))
}

pub fn list(repo_root: &Path) -> Result<Vec<WorktreeInfo>> {
    let dir = repo_root.join(".vwl").join("worktrees");
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&dir) else {
        return Ok(out);
    };
    let confirmed = confirmed_tasks(repo_root);
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let task = entry.file_name().to_string_lossy().to_string();
        out.push(WorktreeInfo {
            confirmed: confirmed.contains(&task),
            dirty: is_dirty(&path),
            in_use: is_in_use(&path),
            target_bytes: dir_size(&path.join("target")),
            total_bytes: dir_size(&path),
            task,
            path,
        });
    }
    out.sort_by(|a, b| a.task.cmp(&b.task));
    Ok(out)
}

fn list_totals(items: &[WorktreeInfo]) -> (u64, u64) {
    let total_bytes = items.iter().map(|w| w.total_bytes).sum();
    let reclaimable_target_bytes = items
        .iter()
        .filter(|w| w.reclaimable())
        .map(|w| w.target_bytes)
        .sum();
    (total_bytes, reclaimable_target_bytes)
}

fn render_list_json(items: &[WorktreeInfo]) -> Result<String> {
    let (total_bytes, reclaimable_target_bytes) = list_totals(items);
    let mut out = String::from("{\"worktrees\":[");
    for (idx, w) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push('{');
        out.push_str("\"task\":");
        out.push_str(
            &serde_json::to_string(&w.task)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?,
        );
        out.push_str(",\"total_bytes\":");
        out.push_str(&w.total_bytes.to_string());
        out.push_str(",\"target_bytes\":");
        out.push_str(&w.target_bytes.to_string());
        out.push_str(",\"state\":");
        out.push_str(
            &serde_json::to_string(w.state())
                .map_err(|e| VwlError::SerializationError(e.to_string()))?,
        );
        out.push_str(",\"reclaimable\":");
        out.push_str(if w.reclaimable() { "true" } else { "false" });
        out.push('}');
    }
    out.push_str("],\"total_bytes\":");
    out.push_str(&total_bytes.to_string());
    out.push_str(",\"reclaimable_target_bytes\":");
    out.push_str(&reclaimable_target_bytes.to_string());
    out.push('}');
    Ok(out)
}

#[derive(Debug, Default)]
pub struct GcReport {
    pub applied: bool,
    /// (task, bytes, what)
    pub reclaimed: Vec<(String, u64, &'static str)>,
    /// (task, reason)
    pub skipped: Vec<(String, String)>,
}

impl GcReport {
    pub fn bytes(&self) -> u64 {
        self.reclaimed.iter().map(|(_, b, _)| *b).sum()
    }
}

/// Sweep Confirmed, clean, idle worktrees. `target_only` removes just `target/`; otherwise the whole
/// worktree (via `git worktree remove`, which itself refuses a dirty tree). Dry run unless `apply`.
pub fn gc(
    repo_root: &Path,
    apply: bool,
    target_only: bool,
    only_task: Option<&str>,
) -> Result<GcReport> {
    let mut report = GcReport {
        applied: apply,
        ..Default::default()
    };
    for w in list(repo_root)? {
        if let Some(t) = only_task {
            if w.task != t {
                continue;
            }
        }
        if !w.reclaimable() {
            let why = if w.dirty {
                "uncommitted tracked changes"
            } else if w.in_use {
                "a running process uses it"
            } else {
                "task not Confirmed in the ledger"
            };
            report.skipped.push((w.task.clone(), why.to_string()));
            continue;
        }
        if target_only {
            if w.target_bytes == 0 {
                continue;
            }
            if apply {
                fs::remove_dir_all(w.path.join("target"))?;
            }
            report
                .reclaimed
                .push((w.task.clone(), w.target_bytes, "target"));
        } else {
            if apply {
                let _ = fs::remove_dir_all(w.path.join("target"));
                // TASK.md is generated by `vwl work`; any other untracked file still blocks removal.
                let _ = fs::remove_file(w.path.join("TASK.md"));
                let out = Command::new("git")
                    .args(["worktree", "remove"])
                    .arg(&w.path)
                    .current_dir(repo_root)
                    .output()?;
                if !out.status.success() {
                    report.skipped.push((
                        w.task.clone(),
                        format!(
                            "git worktree remove refused: {}",
                            String::from_utf8_lossy(&out.stderr).trim()
                        ),
                    ));
                    continue;
                }
            }
            report
                .reclaimed
                .push((w.task.clone(), w.total_bytes, "worktree"));
        }
    }
    Ok(report)
}

pub fn human(bytes: u64) -> String {
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn log_telemetry(repo_root: &Path, reason: &str, report: &GcReport) {
    let dir = repo_root.join(".vwl").join("cache");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let line = serde_json::json!({
        "ts": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        "reason": reason,
        "bytes_reclaimed": report.bytes(),
        "worktrees": report.reclaimed.iter().map(|(t, b, w)| serde_json::json!({"task": t, "bytes": b, "what": w})).collect::<Vec<_>>(),
    });
    if let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("disk_gc.jsonl"))
    {
        let _ = writeln!(f, "{line}");
    }
}

/// Automatic `target/`-only sweep (never whole worktrees). Best effort: never fails the caller.
pub fn auto_sweep(repo_root: &Path, reason: &str, only_task: Option<&str>) {
    let cfg = DiskConfig::load(repo_root);
    if !cfg.auto_gc {
        return;
    }
    if let Ok(report) = gc(repo_root, true, true, only_task) {
        if report.bytes() > 0 {
            log_telemetry(repo_root, reason, &report);
            println!(
                "[VWL disk] auto-gc ({reason}): reclaimed {} from {} worktree target dir(s)",
                human(report.bytes()),
                report.reclaimed.len()
            );
        }
    }
}

/// Refuse to create a new worktree when free disk is below the floor.
pub fn ensure_free_disk(repo_root: &Path) -> Result<()> {
    let cfg = DiskConfig::load(repo_root);
    if let Some(free) = free_bytes(repo_root) {
        if free < cfg.min_free_gb * GB {
            return Err(VwlError::InvalidTask(format!(
                "BUDGET_BLOCKED: only {} of disk is free (floor {} GB). Run `vwl worktree gc --apply` (or `vwl doctor --fix`) and retry.",
                human(free),
                cfg.min_free_gb
            )));
        }
    }
    Ok(())
}

pub fn print_list(repo_root: &Path) -> Result<()> {
    let items = list(repo_root)?;
    println!("{:<28} {:>10} {:>10}  STATE", "TASK", "TOTAL", "TARGET");
    for w in &items {
        println!(
            "{:<28} {:>10} {:>10}  {}",
            w.task,
            human(w.total_bytes),
            human(w.target_bytes),
            w.state()
        );
    }
    let (total, reclaimable) = list_totals(&items);
    println!(
        "{} worktree(s), {} total; reclaimable target/ space: {}",
        items.len(),
        human(total),
        human(reclaimable)
    );
    Ok(())
}

pub fn print_list_json(repo_root: &Path) -> Result<()> {
    let items = list(repo_root)?;
    println!("{}", render_list_json(&items)?);
    Ok(())
}

pub fn print_gc(report: &GcReport) {
    let verb = if report.applied {
        "removed"
    } else {
        "would remove"
    };
    for (task, bytes, what) in &report.reclaimed {
        println!("{verb} {what} of {task} ({})", human(*bytes));
    }
    for (task, why) in &report.skipped {
        println!("skipped {task}: {why}");
    }
    println!(
        "{} {}{}",
        if report.applied {
            "reclaimed"
        } else {
            "reclaimable"
        },
        human(report.bytes()),
        if report.applied {
            ""
        } else {
            " (dry run; pass --apply to delete)"
        }
    );
}

/// `vwl doctor` disk line: (level, message). Level is OK | WARN | CRITICAL.
pub fn doctor_disk(repo_root: &Path) -> (&'static str, String) {
    let cfg = DiskConfig::load(repo_root);
    let wt = dir_size(&repo_root.join(".vwl").join("worktrees"));
    let shared = dir_size(&repo_root.join(".vwl").join("cache").join("target"));
    let used = wt + shared;
    let level = if used >= cfg.critical_gb * GB {
        "CRITICAL"
    } else if used >= cfg.warn_gb * GB {
        "WARN"
    } else {
        "OK"
    };
    let free = free_bytes(repo_root)
        .map(human)
        .unwrap_or_else(|| "unknown".into());
    let mut msg = format!(
        "disk: {level} - worktrees {} + shared target {} (warn {} GB, critical {} GB); free {free}",
        human(wt),
        human(shared),
        cfg.warn_gb,
        cfg.critical_gb
    );
    if level != "OK" {
        msg.push_str(". Run `vwl worktree gc --apply --target-only` (or `vwl doctor --fix`)");
    }
    (level, msg)
}
