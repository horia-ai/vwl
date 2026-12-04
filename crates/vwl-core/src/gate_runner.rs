//! M0-GATES-001: run gates scoped to what a change can affect, concurrently, with enforced timeouts.
//!
//! `.vwl/gate_scope.yaml` (optional) maps a gate name to `{ paths, command, always }`. A gate that is not
//! listed behaves exactly as before. A FULL scope (no usable diff, `--full`, a manifest/lockfile change, any
//! analysis failure) runs every gate with its original command.

use crate::change_scope::{self, ChangeSet, DiffSource, Scope};
use crate::error::{Result, VwlError};
use crate::factory::{GateDefinition, GateRunResult, GatesManifest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GateScopeEntry {
    /// Globs over changed CODE files; the gate runs only when one matches (empty = no path filter).
    #[serde(default)]
    pub paths: Vec<String>,
    /// Scoped command with placeholders {cargo_test_args} {cargo_pkg_args} {rs_files} {diff_file}.
    #[serde(default)]
    pub command: Option<String>,
    /// Run even for non-code changes (cheap judgment gates).
    #[serde(default)]
    pub always: bool,
    /// Skip on FULL / unscoped runs (e.g. mutation testing, which only makes sense on a diff).
    #[serde(default)]
    pub skip_on_full: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GateScopeFile {
    #[serde(default)]
    pub gates: BTreeMap<String, GateScopeEntry>,
}

impl GateScopeFile {
    pub fn load(repo_root: &Path) -> Self {
        fs::read_to_string(repo_root.join(".vwl").join("gate_scope.yaml"))
            .ok()
            .and_then(|raw| serde_yaml::from_str(&raw).ok())
            .unwrap_or_default()
    }
}

/// What to run, decided before anything executes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Run(String),
    Skip(String),
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn pkg_args(set: &ChangeSet) -> String {
    match &set.scope {
        Scope::Crates(c) if !c.is_empty() => c
            .iter()
            .map(|n| format!("-p {n}"))
            .collect::<Vec<_>>()
            .join(" "),
        Scope::TestTargets { krate, .. } => format!("-p {krate}"),
        _ => "--workspace".to_string(),
    }
}

fn test_args(set: &ChangeSet) -> String {
    match &set.scope {
        Scope::Crates(c) if !c.is_empty() => c
            .iter()
            .map(|n| format!("-p {n}"))
            .collect::<Vec<_>>()
            .join(" "),
        Scope::TestTargets { krate, tests } => format!(
            "-p {krate} {}",
            tests
                .iter()
                .map(|t| format!("--test {t}"))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        _ => "--workspace".to_string(),
    }
}

/// Decide for one gate. `repo_root`/`src` are needed only to materialize `{diff_file}`.
pub fn plan_gate(
    gate: &GateDefinition,
    entry: Option<&GateScopeEntry>,
    set: Option<&ChangeSet>,
    repo_root: &Path,
    src: Option<&DiffSource>,
) -> Plan {
    if let Some(e) = entry {
        if e.skip_on_full && set.map(|s| matches!(s.scope, Scope::Full)).unwrap_or(true) {
            return Plan::Skip(
                "runs only on a diff (use --changed-since <ref> or a branch with changes)"
                    .to_string(),
            );
        }
    }
    let (Some(set), Some(entry)) = (set, entry) else {
        return Plan::Run(gate.command.clone());
    };
    if matches!(set.scope, Scope::Full) || entry.always {
        return Plan::Run(gate.command.clone());
    }
    if matches!(set.scope, Scope::NonCode) {
        return Plan::Skip("no executable change (docs, ledger or comments only)".to_string());
    }
    if !entry.paths.is_empty() {
        let hit = set
            .files
            .iter()
            .filter(|f| f.kind == change_scope::FileKind::Code)
            .any(|f| {
                entry
                    .paths
                    .iter()
                    .any(|p| change_scope::glob_match(p, &f.path))
            });
        if !hit {
            return Plan::Skip("no changed code file matches this gate".to_string());
        }
    }
    let Some(template) = entry.command.as_deref() else {
        return Plan::Run(gate.command.clone());
    };
    let mut cmd = template.to_string();
    if cmd.contains("{diff_file}") {
        let Some(diff) = src.and_then(|s| change_scope::source_diff(repo_root, s, set)) else {
            return Plan::Skip("no source line changed (tests, docs or comments only)".to_string());
        };
        let path = std::env::temp_dir().join(format!(
            "vwl-gate-diff-{}-{}.diff",
            std::process::id(),
            gate.name
        ));
        if fs::write(&path, diff).is_err() {
            return Plan::Run(gate.command.clone());
        }
        cmd = cmd.replace("{diff_file}", &quote(&path.to_string_lossy()));
    }
    if cmd.contains("{rs_files}") {
        let files: Vec<String> = set
            .rust_files
            .iter()
            .filter(|f| repo_root.join(f).exists())
            .map(|f| quote(f))
            .collect();
        if files.is_empty() {
            return Plan::Skip("no existing Rust file to check".to_string());
        }
        cmd = cmd.replace("{rs_files}", &files.join(" "));
    }
    cmd = cmd.replace("{cargo_test_args}", &test_args(set));
    cmd = cmd.replace("{cargo_pkg_args}", &pkg_args(set));
    Plan::Run(cmd)
}

fn tail(s: &str, n: usize) -> String {
    let start = s.len().saturating_sub(n);
    let mut i = start;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    s[i..].to_string()
}

/// Run one command with an enforced timeout (whole process group killed on expiry).
pub fn run_with_timeout(gate: &GateDefinition, command: &str, repo_root: &Path) -> GateRunResult {
    let start = Instant::now();
    let scratch = std::env::temp_dir().join(format!(
        "vwl-gate-{}-{}-{}",
        std::process::id(),
        gate.name,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::create_dir_all(&scratch);
    let out_path = scratch.join("out.log");
    let err_path = scratch.join("err.log");
    let result = (|| -> std::io::Result<(Option<std::process::ExitStatus>, bool)> {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", command])
            .current_dir(repo_root)
            .stdin(Stdio::null())
            .stdout(Stdio::from(fs::File::create(&out_path)?))
            .stderr(Stdio::from(fs::File::create(&err_path)?));
        crate::git_env::scrub_git_env(&mut cmd);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        let mut child = cmd.spawn()?;
        let limit = Duration::from_secs(gate.timeout_secs.max(1));
        loop {
            if let Some(st) = child.try_wait()? {
                return Ok((Some(st), false));
            }
            if start.elapsed() >= limit {
                #[cfg(unix)]
                {
                    let _ = Command::new("kill")
                        .args(["-KILL", &format!("-{}", child.id())])
                        .status();
                }
                let _ = child.kill();
                let _ = child.wait();
                return Ok((None, true));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    })();
    let stdout = fs::read_to_string(&out_path).unwrap_or_default();
    let mut stderr = fs::read_to_string(&err_path).unwrap_or_default();
    let _ = fs::remove_dir_all(&scratch);
    let duration_ms = start.elapsed().as_millis() as u64;
    let (passed, stderr_final) = match result {
        Ok((Some(st), _)) => (st.success(), stderr),
        Ok((None, _)) => {
            stderr = format!(
                "TIMEOUT after {}s (limit {}s)\n{}",
                duration_ms / 1000,
                gate.timeout_secs,
                tail(&stderr, 2000)
            );
            (false, stderr)
        }
        Err(e) => (false, e.to_string()),
    };
    GateRunResult {
        name: gate.name.clone(),
        plane: gate.plane,
        command: command.to_string(),
        passed,
        duration_ms,
        stdout,
        stderr: stderr_final,
        skipped: None,
    }
}

impl GatesManifest {
    /// Run the gates. With `changes` (and a gate_scope.yaml) gates are narrowed to what the change can
    /// affect; without, every gate runs its original command. Independent gates run concurrently and
    /// results come back in manifest order. A skipped gate counts as passed and carries its reason.
    pub fn run_gates_scoped(
        &self,
        repo_root: &Path,
        precommit_only: bool,
        changes: Option<(&ChangeSet, &DiffSource)>,
    ) -> Result<Vec<GateRunResult>> {
        let scope_file = GateScopeFile::load(repo_root);
        let gates: Vec<&GateDefinition> = self
            .gates
            .iter()
            .filter(|g| !precommit_only || g.precommit)
            .collect();
        let plans: Vec<Plan> = gates
            .iter()
            .map(|g| {
                plan_gate(
                    g,
                    scope_file.gates.get(&g.name),
                    changes.map(|c| c.0),
                    repo_root,
                    changes.map(|c| c.1),
                )
            })
            .collect();
        let mut slots: Vec<Option<GateRunResult>> = vec![None; gates.len()];
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for (i, (g, plan)) in gates.iter().zip(plans.iter()).enumerate() {
                match plan {
                    Plan::Skip(reason) => {
                        slots[i] = Some(GateRunResult {
                            name: g.name.clone(),
                            plane: g.plane,
                            command: g.command.clone(),
                            passed: true,
                            duration_ms: 0,
                            stdout: String::new(),
                            stderr: String::new(),
                            skipped: Some(reason.clone()),
                        });
                    }
                    Plan::Run(cmd) => {
                        let cmd = cmd.clone();
                        handles
                            .push((i, scope.spawn(move || run_with_timeout(g, &cmd, repo_root))));
                    }
                }
            }
            for (i, h) in handles {
                slots[i] = h.join().ok();
            }
        });
        slots
            .into_iter()
            .map(|s| {
                s.ok_or_else(|| {
                    VwlError::VerificationFailed("a gate runner thread panicked".into())
                })
            })
            .collect()
    }
}
