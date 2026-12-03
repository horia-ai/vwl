//! Deterministic acceptance runner: executes a task's acceptance commands in a throwaway detached
//! worktree checked out at the candidate commit, with sensitive environment variables scrubbed, and
//! reports real exit codes. Verification never trusts the live working tree or any prose claim.

use crate::error::{Result, VwlError};
use crate::sandbox::SCRUBBED_SENSITIVE_ENV_VARS;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TAIL_BYTES: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcceptanceResult {
    pub command: String,
    /// `None` when the command timed out or was killed by a signal.
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub stdout_digest: String,
    pub stdout_tail: String,
    pub stderr_tail: String,
}

impl AcceptanceResult {
    pub fn passed(&self) -> bool {
        !self.timed_out && self.exit_code == Some(0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AcceptanceReport {
    pub task_id: String,
    pub candidate: String,
    pub results: Vec<AcceptanceResult>,
    pub passed: bool,
}

/// Setup a clean checkout needs before acceptance commands can run: a committed npm lockfile with no
/// `node_modules` (those are never committed) means `npm ci`. Explicit setup always wins.
pub fn detect_auto_setup(worktree: &Path) -> Vec<String> {
    if worktree.join("package-lock.json").is_file() && !worktree.join("node_modules").exists() {
        return vec!["npm ci --no-audit --no-fund".to_string()];
    }
    Vec::new()
}

pub struct AcceptanceRunner {
    timeout_secs: u64,
    setup: Vec<String>,
}

struct TempWorktree {
    repo_root: PathBuf,
    path: PathBuf,
}

impl Drop for TempWorktree {
    fn drop(&mut self) {
        let _ = git_cmd(&self.repo_root)
            .args(["worktree", "remove", "--force"])
            .arg(&self.path)
            .output();
        let _ = fs::remove_dir_all(&self.path);
        let _ = git_cmd(&self.repo_root)
            .args(["worktree", "prune"])
            .output();
    }
}

fn git_cmd(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir);
    for var in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
    ] {
        c.env_remove(var);
    }
    c
}

fn tail(bytes: &[u8]) -> String {
    let start = bytes.len().saturating_sub(TAIL_BYTES);
    String::from_utf8_lossy(&bytes[start..]).to_string()
}

impl AcceptanceRunner {
    pub fn new(timeout_secs: u64) -> Self {
        Self {
            timeout_secs: timeout_secs.max(1),
            setup: Vec::new(),
        }
    }

    /// Commands that prepare a clean checkout (e.g. `npm ci`) before acceptance. They are not
    /// proofs: a failing setup invalidates the verification attempt rather than failing the task.
    pub fn with_setup(mut self, setup: Vec<String>) -> Self {
        self.setup = setup;
        self
    }

    pub fn run(
        &self,
        repo_root: &Path,
        task_id: &str,
        candidate: &str,
        commands: &[String],
    ) -> Result<AcceptanceReport> {
        if commands.iter().all(|c| c.trim().is_empty()) {
            return Err(VwlError::InvalidTask(format!(
                "Task '{task_id}' has no acceptance commands; nothing can be verified"
            )));
        }
        if candidate.len() < 7
            || candidate.len() > 64
            || !candidate.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Err(VwlError::InvalidTask(format!(
                "Candidate '{candidate}' is not a commit SHA"
            )));
        }
        let verify = git_cmd(repo_root)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("{candidate}^{{commit}}"))
            .output()
            .map_err(|e| VwlError::GitCommandFailed(e.to_string()))?;
        if !verify.status.success() {
            return Err(VwlError::InvalidTask(format!(
                "Candidate commit '{candidate}' does not exist in this repository"
            )));
        }
        let full_sha = String::from_utf8_lossy(&verify.stdout).trim().to_string();

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let base_dir =
            std::env::temp_dir().join(format!("vwl-accept-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&base_dir)?;
        let wt_path = base_dir.join("tree");
        let add = git_cmd(repo_root)
            .args(["worktree", "add", "--detach", "-q"])
            .arg(&wt_path)
            .arg(&full_sha)
            .output()
            .map_err(|e| VwlError::GitCommandFailed(e.to_string()))?;
        if !add.status.success() {
            let _ = fs::remove_dir_all(&base_dir);
            return Err(VwlError::GitCommandFailed(
                String::from_utf8_lossy(&add.stderr).to_string(),
            ));
        }
        let _guard = TempWorktree {
            repo_root: repo_root.to_path_buf(),
            path: wt_path.clone(),
        };

        let auto_setup;
        let setup: &[String] = if self.setup.is_empty() {
            auto_setup = detect_auto_setup(&wt_path);
            &auto_setup
        } else {
            &self.setup
        };
        for (idx, command) in setup.iter().enumerate() {
            let r = self.run_one(&wt_path, &base_dir, 1000 + idx, command)?;
            if !r.passed() {
                return Err(VwlError::VerificationFailed(format!(
                    "Acceptance setup command '{}' failed (exit={:?}, timed_out={}): {}",
                    command,
                    r.exit_code,
                    r.timed_out,
                    r.stderr_tail.trim()
                )));
            }
        }

        let mut results = Vec::new();
        for (idx, command) in commands.iter().enumerate() {
            if command.trim().is_empty() {
                continue;
            }
            results.push(self.run_one(&wt_path, &base_dir, idx, command)?);
        }
        let passed = !results.is_empty() && results.iter().all(|r| r.passed());
        let report = AcceptanceReport {
            task_id: task_id.to_string(),
            candidate: full_sha,
            results,
            passed,
        };
        let _ = fs::remove_dir_all(&base_dir);
        Ok(report)
    }

    fn run_one(
        &self,
        worktree: &Path,
        scratch: &Path,
        idx: usize,
        command: &str,
    ) -> Result<AcceptanceResult> {
        let out_path = scratch.join(format!("out-{idx}.log"));
        let err_path = scratch.join(format!("err-{idx}.log"));
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(command)
            .current_dir(worktree)
            .stdin(Stdio::null())
            .stdout(Stdio::from(File::create(&out_path)?))
            .stderr(Stdio::from(File::create(&err_path)?));
        for var in SCRUBBED_SENSITIVE_ENV_VARS {
            cmd.env_remove(var);
        }
        // VWL control-plane settings of the validator session must not leak into the candidate's
        // commands (nested `vwl` runs in tests would otherwise inherit e.g. the validator's setup).
        for var in [
            "VWL_VERIFY_SETUP",
            "VWL_VERIFY_TIMEOUT_SECS",
            "VWL_NODE",
            "VWL_STRICT_ISOLATION",
        ] {
            cmd.env_remove(var);
        }
        for var in [
            "GIT_DIR",
            "GIT_INDEX_FILE",
            "GIT_WORK_TREE",
            "GIT_PREFIX",
            "GIT_COMMON_DIR",
        ] {
            cmd.env_remove(var);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let started = Instant::now();
        let mut child = cmd.spawn()?;
        let deadline = Duration::from_secs(self.timeout_secs);
        let mut timed_out = false;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if started.elapsed() >= deadline {
                timed_out = true;
                let _ = Command::new("kill")
                    .args(["-KILL", &format!("-{}", child.id())])
                    .output();
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        let sanitizer = crate::sanitizer::Sanitizer::new();
        let stdout = fs::read(&out_path).unwrap_or_default();
        let stderr = fs::read(&err_path).unwrap_or_default();
        Ok(AcceptanceResult {
            command: command.to_string(),
            exit_code: status.and_then(|s| s.code()),
            timed_out,
            duration_ms: started.elapsed().as_millis() as u64,
            stdout_digest: hex::encode(Sha256::digest(&stdout)),
            stdout_tail: sanitizer.sanitize(&tail(&stdout)).text,
            stderr_tail: sanitizer.sanitize(&tail(&stderr)).text,
        })
    }
}
