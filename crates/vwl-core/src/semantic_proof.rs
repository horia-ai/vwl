use crate::error::{Result, VwlError};
use crate::receipt_verifier::{ReceiptExpectation, ReceiptVerdictKind, ReceiptVerifier};
use crate::supervisor::ExecutionReceipt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Structured semantic validator conclusion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SemanticConclusion {
    Pass,
    Fail,
    Blocked,
}

/// Deterministic grounding verification outcome for a `SemanticProof`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GroundingOutcome {
    Grounded,
    EvidenceFailure,
}

/// Maps one acceptance criterion onto changed symbols, files, and authentic execution receipts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementMapping {
    pub acceptance_criterion: String,
    #[serde(default)]
    pub changed_symbols: Vec<String>,
    #[serde(default)]
    pub file_paths: Vec<String>,
    #[serde(default)]
    pub receipt_ids: Vec<String>,
}

/// Inventory item describing one observable behavioral change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedBehaviorItem {
    pub symbol: String,
    pub file_path: String,
    pub summary: String,
}

/// Grounded semantic verification proof required instead of bare `"PASS"` prose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticProof {
    pub proof_id: String,
    pub task_id: String,
    pub work_unit_id: String,
    pub candidate_commit: String,
    pub execution_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bare_assertion: Option<String>,
    #[serde(default)]
    pub requirement_map: Vec<RequirementMapping>,
    #[serde(default)]
    pub changed_behavior_inventory: Vec<ChangedBehaviorItem>,
    #[serde(default)]
    pub unexplained_changes: Vec<String>,
    #[serde(default)]
    pub counterexample_attempts: Vec<String>,
    pub conclusion: SemanticConclusion,
}

impl SemanticProof {
    pub fn compute_digest(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        hex::encode(Sha256::digest(&bytes))
    }
}

/// Grounding validation report for `SemanticProofGroundingChecker`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroundingReport {
    pub outcome: GroundingOutcome,
    pub grounded: bool,
    pub reasons: Vec<String>,
}

/// Deterministic grounding checker rejecting bare assertions, fabricated paths, and invalid receipts.
pub struct SemanticProofGroundingChecker;

impl SemanticProofGroundingChecker {
    fn check_file_path(repo_root: Option<&Path>, raw: &str, reasons: &mut Vec<String>) {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.contains("..") {
            reasons.push(format!("Invalid file path reference '{}'", raw));
            return;
        }
        if let Some(root) = repo_root {
            if !root.join(trimmed).exists() {
                reasons.push(format!(
                    "Referenced candidate file '{}' does not exist in tree",
                    trimmed
                ));
            }
        }
    }

    pub fn verify(
        repo_root: Option<&Path>,
        task_acceptance: &[String],
        proof: &SemanticProof,
        receipts: &[ExecutionReceipt],
        expectation: Option<&ReceiptExpectation>,
        now: u64,
    ) -> GroundingReport {
        let mut reasons = Vec::new();

        if proof.bare_assertion.is_some() || proof.requirement_map.is_empty() {
            reasons.push(
                "Bare semantic PASS/assertion rejected; structured requirement_map is required"
                    .to_string(),
            );
        }

        if proof.changed_behavior_inventory.is_empty() {
            reasons.push("changed_behavior_inventory must not be empty".to_string());
        } else {
            for item in &proof.changed_behavior_inventory {
                if item.symbol.trim().is_empty() || item.summary.trim().is_empty() {
                    reasons.push(
                        "ChangedBehaviorItem requires non-empty symbol and summary".to_string(),
                    );
                }
                Self::check_file_path(repo_root, &item.file_path, &mut reasons);
            }
        }

        if proof
            .counterexample_attempts
            .iter()
            .all(|c| c.trim().is_empty())
        {
            reasons.push(
                "counterexample_attempts must document at least one falsification attempt"
                    .to_string(),
            );
        }

        if !proof.unexplained_changes.is_empty()
            && proof
                .unexplained_changes
                .iter()
                .any(|u| !u.trim().is_empty() && !u.trim().eq_ignore_ascii_case("none"))
        {
            reasons.push(format!(
                "Unexplained changes prevent semantic Pass: {:?}",
                proof.unexplained_changes
            ));
        }

        for criterion in task_acceptance {
            let found = proof
                .requirement_map
                .iter()
                .find(|m| m.acceptance_criterion.trim() == criterion.trim());
            if found.is_none() {
                reasons.push(format!(
                    "Acceptance criterion '{}' not mapped in SemanticProof.requirement_map",
                    criterion
                ));
            }
        }

        let rcpt_by_id: BTreeMap<&str, &ExecutionReceipt> = receipts
            .iter()
            .map(|r| (r.receipt_id.as_str(), r))
            .collect();

        for mapping in &proof.requirement_map {
            if mapping.file_paths.is_empty() || mapping.receipt_ids.is_empty() {
                reasons.push(format!(
                    "RequirementMapping '{}' must reference at least one file and ExecutionReceipt",
                    mapping.acceptance_criterion
                ));
                continue;
            }
            for f in &mapping.file_paths {
                Self::check_file_path(repo_root, f, &mut reasons);
            }
            for rid in &mapping.receipt_ids {
                let Some(rcpt) = rcpt_by_id.get(rid.as_str()).copied() else {
                    reasons.push(format!("Referenced ExecutionReceipt '{}' not found", rid));
                    continue;
                };
                if let Some(exp) = expectation {
                    let seen = BTreeSet::new();
                    let res = ReceiptVerifier::verify_one(Some(rcpt), exp, &seen, now);
                    if res.verdict != ReceiptVerdictKind::Valid {
                        reasons.push(format!(
                            "Referenced ExecutionReceipt '{}' is not Valid ({:?}: {})",
                            rid,
                            res.verdict,
                            res.reasons.join("; ")
                        ));
                    }
                } else if !rcpt.verify_integrity().unwrap_or(false)
                    || rcpt.candidate_commit != proof.candidate_commit
                    || rcpt.exit_code != 0
                {
                    reasons.push(format!(
                        "Referenced ExecutionReceipt '{}' failed integrity/candidate/exit checks",
                        rid
                    ));
                }
            }
        }

        let grounded = reasons.is_empty();
        GroundingReport {
            outcome: if grounded {
                GroundingOutcome::Grounded
            } else {
                GroundingOutcome::EvidenceFailure
            },
            grounded,
            reasons,
        }
    }
}

/// Persistent store for `SemanticProof` records under `.vwl/ledger/semantic_proofs/`.
pub struct SemanticProofStore {
    dir: PathBuf,
}

impl SemanticProofStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root
                .join(".vwl")
                .join("ledger")
                .join("semantic_proofs"),
        }
    }

    pub fn save_proof(&self, proof: &SemanticProof) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("{}.yaml", proof.proof_id));
        let yaml = serde_yaml::to_string(proof)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn list_proofs(&self) -> Result<Vec<SemanticProof>> {
        let mut items = Vec::new();
        if self.dir.exists() {
            for entry in fs::read_dir(&self.dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let p: SemanticProof = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    items.push(p);
                }
            }
        }
        items.sort_by(|a, b| a.proof_id.cmp(&b.proof_id));
        Ok(items)
    }
}
