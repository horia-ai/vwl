use crate::error::{Result, VwlError};
use crate::supervisor::ExecutionReceipt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Classification of an `ExecutionReceipt` verification outcome per VWL Section 171 / B3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReceiptVerdictKind {
    Valid,
    ResultFailure,
    EvidenceFailure,
    IntegrityFailure,
}

/// Expected execution, binding, candidate, and sandbox constraints against which a receipt is verified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptExpectation {
    pub execution_id: String,
    pub node_id: String,
    pub work_unit_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sandbox_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_base_commit: Option<String>,
    pub expected_candidate_commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_tree_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_ordering_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_signer_pubkey: Option<String>,
}

/// Recorded security/quarantine event emitted when `ReceiptVerifier` detects an `IntegrityFailure`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptSecurityEvent {
    pub event_id: String,
    pub receipt_id: String,
    pub work_unit_id: String,
    pub execution_id: String,
    pub replay_nonce: String,
    pub reason: String,
    pub detected_at: u64,
}

/// Result returned by `ReceiptVerifier`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiptVerificationResult {
    pub verdict: ReceiptVerdictKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<String>,
    pub reasons: Vec<String>,
    pub quarantined: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_event: Option<ReceiptSecurityEvent>,
}

impl ReceiptVerificationResult {
    pub fn is_valid(&self) -> bool {
        self.verdict == ReceiptVerdictKind::Valid
    }

    pub fn blocks_authority(&self) -> bool {
        self.verdict == ReceiptVerdictKind::IntegrityFailure
    }
}

/// Persistent quarantine store under `.vwl/ledger/quarantine/receipts/`.
pub struct ReceiptQuarantineStore {
    dir: PathBuf,
}

impl ReceiptQuarantineStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root
                .join(".vwl")
                .join("ledger")
                .join("quarantine")
                .join("receipts"),
        }
    }

    pub fn quarantine_event(&self, event: &ReceiptSecurityEvent) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("{}.yaml", event.event_id));
        let yaml = serde_yaml::to_string(event)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn list_events(&self) -> Result<Vec<ReceiptSecurityEvent>> {
        let mut events = Vec::new();
        if self.dir.exists() {
            for entry in fs::read_dir(&self.dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let ev: ReceiptSecurityEvent = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    events.push(ev);
                }
            }
        }
        events.sort_by(|a, b| {
            a.detected_at
                .cmp(&b.detected_at)
                .then(a.event_id.cmp(&b.event_id))
        });
        Ok(events)
    }
}

/// Deterministic `ExecutionReceipt` verifier distinguishing valid, result, evidence, and integrity failures.
#[derive(Debug, Default)]
pub struct ReceiptVerifier {
    seen_nonces: BTreeSet<String>,
}

impl ReceiptVerifier {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seen_nonces(&self) -> &BTreeSet<String> {
        &self.seen_nonces
    }

    fn build_integrity_failure(
        receipt: &ExecutionReceipt,
        exp: &ReceiptExpectation,
        reason: String,
        now: u64,
    ) -> ReceiptVerificationResult {
        let mut hasher = Sha256::new();
        for part in [
            receipt.receipt_id.as_str(),
            exp.work_unit_id.as_str(),
            exp.execution_id.as_str(),
            receipt.replay_nonce.as_str(),
            reason.as_str(),
            &now.to_string(),
        ] {
            hasher.update(part.as_bytes());
            hasher.update(b"\x1f");
        }
        let digest = hex::encode(hasher.finalize());
        let event = ReceiptSecurityEvent {
            event_id: format!("QEVT-{}", &digest[..16]),
            receipt_id: receipt.receipt_id.clone(),
            work_unit_id: receipt.work_unit_id.clone(),
            execution_id: receipt.execution_id.clone(),
            replay_nonce: receipt.replay_nonce.clone(),
            reason: reason.clone(),
            detected_at: now,
        };
        ReceiptVerificationResult {
            verdict: ReceiptVerdictKind::IntegrityFailure,
            receipt_id: Some(receipt.receipt_id.clone()),
            reasons: vec![reason],
            quarantined: true,
            security_event: Some(event),
        }
    }

    /// Verifies a single receipt purely against expectations and `seen_nonces`.
    pub fn verify_one(
        receipt: Option<&ExecutionReceipt>,
        exp: &ReceiptExpectation,
        seen_nonces: &BTreeSet<String>,
        now: u64,
    ) -> ReceiptVerificationResult {
        let Some(r) = receipt else {
            return ReceiptVerificationResult {
                verdict: ReceiptVerdictKind::EvidenceFailure,
                receipt_id: None,
                reasons: vec!["Missing required ExecutionReceipt".to_string()],
                quarantined: false,
                security_event: None,
            };
        };

        // 1. Integrity checks first: never trust tampered or replayed payloads.
        match r.verify_integrity() {
            Ok(true) => {}
            Ok(false) | Err(_) => {
                return Self::build_integrity_failure(
                    r,
                    exp,
                    "Receipt failed cryptographic digest/signature integrity check".to_string(),
                    now,
                );
            }
        }

        if let Some(ref pk) = exp.expected_signer_pubkey {
            if &r.signer_public_key != pk {
                return Self::build_integrity_failure(
                    r,
                    exp,
                    format!(
                        "Unexpected signer public key '{}' (expected '{}')",
                        r.signer_public_key, pk
                    ),
                    now,
                );
            }
        }

        if r.work_unit_id != exp.work_unit_id
            || r.execution_id != exp.execution_id
            || r.node_id != exp.node_id
        {
            return Self::build_integrity_failure(
                r,
                exp,
                format!(
                    "Receipt binding mismatch/cross-WU replay (got wu='{}' exec='{}' node='{}', expected wu='{}' exec='{}' node='{}')",
                    r.work_unit_id, r.execution_id, r.node_id, exp.work_unit_id, exp.execution_id, exp.node_id
                ),
                now,
            );
        }

        if seen_nonces.contains(&r.replay_nonce) {
            return Self::build_integrity_failure(
                r,
                exp,
                format!("Duplicate replay_nonce '{}' detected", r.replay_nonce),
                now,
            );
        }

        // 2. Evidence checks: authentic receipt must bind to the exact candidate, tree, role, sandbox, ordering.
        let mut evidence_reasons = Vec::new();
        if r.candidate_commit != exp.expected_candidate_commit {
            evidence_reasons.push(format!(
                "Stale or mismatched candidate_commit '{}' (expected '{}')",
                r.candidate_commit, exp.expected_candidate_commit
            ));
        }
        if let Some(ref td) = exp.expected_tree_digest {
            if &r.tree_digest != td {
                evidence_reasons.push(format!(
                    "Tree digest mismatch '{}' (expected '{}')",
                    r.tree_digest, td
                ));
            }
        }
        if let Some(ref bc) = exp.expected_base_commit {
            if &r.base_commit != bc {
                evidence_reasons.push(format!(
                    "Base commit mismatch '{}' (expected '{}')",
                    r.base_commit, bc
                ));
            }
        }
        if let Some(ref role) = exp.expected_role {
            if &r.role != role {
                evidence_reasons.push(format!("Role mismatch '{}' (expected '{}')", r.role, role));
            }
        }
        if let Some(ref sb) = exp.expected_sandbox_id {
            if &r.sandbox_id != sb {
                evidence_reasons.push(format!(
                    "Sandbox mismatch '{}' (expected '{}')",
                    r.sandbox_id, sb
                ));
            }
        }
        if let Some(min_seq) = exp.min_ordering_seq {
            if r.ordering_seq < min_seq {
                evidence_reasons.push(format!(
                    "Ordering sequence {} is below required minimum {}",
                    r.ordering_seq, min_seq
                ));
            }
        }
        if !evidence_reasons.is_empty() {
            return ReceiptVerificationResult {
                verdict: ReceiptVerdictKind::EvidenceFailure,
                receipt_id: Some(r.receipt_id.clone()),
                reasons: evidence_reasons,
                quarantined: false,
                security_event: None,
            };
        }

        // 3. Result check: authentic receipt on exact evidence with non-zero exit code.
        if r.exit_code != 0 {
            return ReceiptVerificationResult {
                verdict: ReceiptVerdictKind::ResultFailure,
                receipt_id: Some(r.receipt_id.clone()),
                reasons: vec![format!(
                    "Command '{}' exited with non-zero status {}",
                    r.command, r.exit_code
                )],
                quarantined: false,
                security_event: None,
            };
        }

        ReceiptVerificationResult {
            verdict: ReceiptVerdictKind::Valid,
            receipt_id: Some(r.receipt_id.clone()),
            reasons: Vec::new(),
            quarantined: false,
            security_event: None,
        }
    }

    /// Verifies a receipt, tracks its replay_nonce if valid/bound, and persists quarantine events if forged.
    pub fn verify_and_quarantine(
        &mut self,
        receipt: Option<&ExecutionReceipt>,
        exp: &ReceiptExpectation,
        now: u64,
        quarantine: &ReceiptQuarantineStore,
    ) -> Result<ReceiptVerificationResult> {
        let res = Self::verify_one(receipt, exp, &self.seen_nonces, now);
        if let Some(r) = receipt {
            if res.verdict != ReceiptVerdictKind::IntegrityFailure {
                self.seen_nonces.insert(r.replay_nonce.clone());
            }
        }
        if let Some(ref ev) = res.security_event {
            quarantine.quarantine_event(ev)?;
        }
        Ok(res)
    }
}
