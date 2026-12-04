use crate::error::{Result, VwlError};
use crate::identity::{verify_signature, NodeKeypair};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const RECEIPT_SCHEMA_VERSION: u32 = 1;

/// Cryptographically signed ExecutionReceipt emitted by the VWL supervisor for every run command/tool operation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecutionReceipt {
    pub schema_version: u32,
    pub receipt_id: String,
    pub execution_id: String,
    pub node_id: String,
    pub signer_public_key: String,
    pub work_unit_id: String,
    pub role: String,
    pub sandbox_id: String,
    pub command: String,
    pub base_commit: String,
    pub candidate_commit: String,
    pub tree_digest: String,
    pub exit_code: i32,
    pub stdout_stderr_digest: String,
    pub ordering_seq: u64,
    pub replay_nonce: String,
    pub timestamp: u64,
    pub receipt_digest: String,
    pub signature: String,
}

impl ExecutionReceipt {
    #[allow(clippy::too_many_arguments)]
    pub fn issue(
        keypair: &NodeKeypair,
        execution_id: impl Into<String>,
        node_id: impl Into<String>,
        work_unit_id: impl Into<String>,
        role: impl Into<String>,
        sandbox_id: impl Into<String>,
        command: impl Into<String>,
        base_commit: impl Into<String>,
        candidate_commit: impl Into<String>,
        tree_digest: impl Into<String>,
        exit_code: i32,
        output_bytes: &[u8],
        ordering_seq: u64,
        timestamp: u64,
    ) -> Result<Self> {
        let execution_id = execution_id.into();
        let node_id = node_id.into();
        let work_unit_id = work_unit_id.into();
        let role = role.into();
        let sandbox_id = sandbox_id.into();
        let command = command.into();
        let base_commit = base_commit.into();
        let candidate_commit = candidate_commit.into();
        let tree_digest = tree_digest.into();

        if execution_id.trim().is_empty()
            || node_id.trim().is_empty()
            || work_unit_id.trim().is_empty()
            || command.trim().is_empty()
        {
            return Err(VwlError::InvalidProof(
                "ExecutionReceipt execution_id, node_id, work_unit_id, and command must be non-empty"
                    .to_string(),
            ));
        }

        let mut nonce_raw = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut nonce_raw);
        let replay_nonce = hex::encode(nonce_raw);
        let stdout_stderr_digest = hex::encode(Sha256::digest(output_bytes));

        let mut rcpt = Self {
            schema_version: RECEIPT_SCHEMA_VERSION,
            receipt_id: String::new(),
            execution_id,
            node_id,
            signer_public_key: keypair.public_key_hex(),
            work_unit_id,
            role,
            sandbox_id,
            command,
            base_commit,
            candidate_commit,
            tree_digest,
            exit_code,
            stdout_stderr_digest,
            ordering_seq,
            replay_nonce,
            timestamp,
            receipt_digest: String::new(),
            signature: String::new(),
        };
        let digest = rcpt.compute_digest();
        rcpt.receipt_id = format!("RCPT-{}", &digest[..16]);
        rcpt.receipt_digest = digest.clone();
        rcpt.signature = keypair.sign_message(digest.as_bytes());
        Ok(rcpt)
    }

    pub fn compute_digest(&self) -> String {
        let mut hasher = Sha256::new();
        for part in [
            self.schema_version.to_string(),
            self.execution_id.clone(),
            self.node_id.clone(),
            self.signer_public_key.clone(),
            self.work_unit_id.clone(),
            self.role.clone(),
            self.sandbox_id.clone(),
            self.command.clone(),
            self.base_commit.clone(),
            self.candidate_commit.clone(),
            self.tree_digest.clone(),
            self.exit_code.to_string(),
            self.stdout_stderr_digest.clone(),
            self.ordering_seq.to_string(),
            self.replay_nonce.clone(),
            self.timestamp.to_string(),
        ] {
            hasher.update(part.as_bytes());
            hasher.update(b"\x1f");
        }
        hex::encode(hasher.finalize())
    }

    pub fn verify_integrity(&self) -> Result<bool> {
        if self.schema_version != RECEIPT_SCHEMA_VERSION {
            return Ok(false);
        }
        if self.compute_digest() != self.receipt_digest {
            return Ok(false);
        }
        if !self.receipt_id.starts_with("RCPT-")
            || self.receipt_id[5..] != self.receipt_digest[..16]
        {
            return Ok(false);
        }
        verify_signature(
            &self.signer_public_key,
            self.receipt_digest.as_bytes(),
            &self.signature,
        )
    }
}

/// Evaluates whether a claimed completion statement has real supervisor receipt backing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptClaimEvaluation {
    pub satisfied: bool,
    pub valid_passing_receipts: usize,
    pub reason: String,
}

pub fn evaluate_receipt_claims(
    _ai_claim_text: &str,
    receipts: &[ExecutionReceipt],
    work_unit_id: &str,
    candidate_commit: &str,
) -> ReceiptClaimEvaluation {
    let valid_passing: Vec<&ExecutionReceipt> = receipts
        .iter()
        .filter(|r| {
            r.work_unit_id == work_unit_id
                && r.candidate_commit == candidate_commit
                && r.exit_code == 0
                && r.verify_integrity().unwrap_or(false)
        })
        .collect();

    if valid_passing.is_empty() {
        ReceiptClaimEvaluation {
            satisfied: false,
            valid_passing_receipts: 0,
            reason: "No authentic ExecutionReceipt with exit_code=0 backs this claim".to_string(),
        }
    } else {
        ReceiptClaimEvaluation {
            satisfied: true,
            valid_passing_receipts: valid_passing.len(),
            reason: format!(
                "{} authentic passing ExecutionReceipt(s) verified",
                valid_passing.len()
            ),
        }
    }
}

/// Persistent store under `.vwl/ledger/receipts/` storing supervisor ExecutionReceipts.
pub struct ReceiptStore {
    receipts_dir: PathBuf,
}

impl ReceiptStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            receipts_dir: repo_root.join(".vwl").join("ledger").join("receipts"),
        }
    }

    pub fn save_receipt(&self, receipt: &ExecutionReceipt) -> Result<()> {
        fs::create_dir_all(&self.receipts_dir)?;
        let path = self
            .receipts_dir
            .join(format!("{}.yaml", receipt.receipt_id));
        let yaml = serde_yaml::to_string(receipt)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn list_receipts(&self) -> Result<Vec<ExecutionReceipt>> {
        let mut receipts = Vec::new();
        if self.receipts_dir.exists() {
            for entry in fs::read_dir(&self.receipts_dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let r: ExecutionReceipt = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    receipts.push(r);
                }
            }
        }
        receipts.sort_by(|a, b| {
            a.timestamp
                .cmp(&b.timestamp)
                .then(a.ordering_seq.cmp(&b.ordering_seq))
                .then(a.receipt_id.cmp(&b.receipt_id))
        });
        Ok(receipts)
    }

    pub fn list_for_work_unit(&self, work_unit_id: &str) -> Result<Vec<ExecutionReceipt>> {
        Ok(self
            .list_receipts()?
            .into_iter()
            .filter(|r| r.work_unit_id == work_unit_id)
            .collect())
    }
}

#[derive(Clone)]
pub struct SupervisorConfig {
    pub repo_root: PathBuf,
    pub signing_keypair: NodeKeypair,
    pub execution_id: String,
    pub node_id: String,
    pub work_unit_id: String,
    pub role: String,
    pub sandbox_id: String,
    pub base_commit: String,
}

/// Deterministic working-tree digest combining tracked/untracked workspace files (excluding `.vwl/` & `.git/`).
pub fn compute_workspace_tree_digest(workspace_dir: &Path) -> String {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str == ".git"
                || name_str == ".vwl"
                || name_str == "target"
                || name_str == "node_modules"
            {
                continue;
            }
            if path.is_dir() {
                walk(base, &path, out);
            } else if path.is_file() {
                if let Ok(rel) = path.strip_prefix(base) {
                    if let Ok(bytes) = fs::read(&path) {
                        out.insert(rel.to_string_lossy().to_string(), bytes);
                    }
                }
            }
        }
    }

    walk(workspace_dir, workspace_dir, &mut files);
    let mut hasher = Sha256::new();
    for (rel, bytes) in files {
        hasher.update(rel.as_bytes());
        hasher.update(b"\x00");
        hasher.update(Sha256::digest(&bytes));
    }
    hex::encode(hasher.finalize())
}

/// Local VWL Execution Supervisor wrapping command execution and emitting signed ExecutionReceipts.
pub struct ExecutionSupervisor {
    config: SupervisorConfig,
    store: ReceiptStore,
    next_seq: u64,
}

impl ExecutionSupervisor {
    pub fn new(config: SupervisorConfig) -> Self {
        let store = ReceiptStore::new(&config.repo_root);
        let max_seq = store
            .list_receipts()
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.execution_id == config.execution_id)
            .map(|r| r.ordering_seq)
            .max()
            .unwrap_or(0);
        Self {
            config,
            store,
            next_seq: max_seq + 1,
        }
    }

    pub fn run_command(
        &mut self,
        command: &str,
        working_dir: &Path,
        candidate_commit: &str,
        timestamp: u64,
    ) -> Result<ExecutionReceipt> {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", command]).current_dir(working_dir);
        for var in crate::sandbox::SCRUBBED_SENSITIVE_ENV_VARS {
            cmd.env_remove(var);
        }
        crate::git_env::scrub_git_env(&mut cmd);
        let output = cmd
            .output()
            .map_err(|e| VwlError::VerificationFailed(format!("Supervisor spawn error: {}", e)))?;

        let exit_code = output.status.code().unwrap_or(-1);
        let mut combined_output = output.stdout;
        combined_output.extend_from_slice(&output.stderr);

        let tree_digest = compute_workspace_tree_digest(working_dir);
        let seq = self.next_seq;
        self.next_seq += 1;

        let receipt = ExecutionReceipt::issue(
            &self.config.signing_keypair,
            &self.config.execution_id,
            &self.config.node_id,
            &self.config.work_unit_id,
            &self.config.role,
            &self.config.sandbox_id,
            command,
            &self.config.base_commit,
            candidate_commit,
            tree_digest,
            exit_code,
            &combined_output,
            seq,
            timestamp,
        )?;
        self.store.save_receipt(&receipt)?;
        Ok(receipt)
    }
}
