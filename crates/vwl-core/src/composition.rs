use crate::claim_lease::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind};
use crate::decision::DecisionOutcome;
use crate::error::{Result, VwlError};
use crate::queues::{
    ObjectKind, ObjectProvenance, OriginType, QueueKind, TypedQueueItem, TypedQueueStore,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Confirmed candidate submitted into a `CompositionSlot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompositionCandidate {
    pub work_unit_id: String,
    pub candidate_commit: String,
    pub base_commit: String,
    pub decision_outcome: DecisionOutcome,
    #[serde(default)]
    pub touched_files: Vec<String>,
}

/// Deterministic outcome of composing one or more confirmed candidates onto a canonical head.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CompositionVerdict {
    Passed,
    StaleBase,
    ConflictDetected,
    RegressionDetected,
}

/// Durable CompositionProof recorded under `.vwl/ledger/compositions/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompositionProof {
    pub proof_id: String,
    pub canonical_base: String,
    pub composed_head: String,
    pub candidate_commits: Vec<String>,
    pub work_unit_ids: Vec<String>,
    pub verdict: CompositionVerdict,
    #[serde(default)]
    pub conflict_files: Vec<String>,
    pub reason: String,
    pub repair_routed: bool,
    pub created_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionResult {
    pub proof: CompositionProof,
}

/// Persistent store for `CompositionProof`s under `.vwl/ledger/compositions/`.
pub struct CompositionProofStore {
    dir: PathBuf,
}

impl CompositionProofStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root.join(".vwl").join("ledger").join("compositions"),
        }
    }

    pub fn save_proof(&self, proof: &CompositionProof) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("{}.yaml", proof.proof_id));
        let yaml = serde_yaml::to_string(proof)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn list_proofs(&self) -> Result<Vec<CompositionProof>> {
        let mut items = Vec::new();
        if self.dir.exists() {
            for entry in fs::read_dir(&self.dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let p: CompositionProof = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    items.push(p);
                }
            }
        }
        items.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then(a.proof_id.cmp(&b.proof_id))
        });
        Ok(items)
    }
}

/// Bounded CompositionEngine verifying base currency, file-level disjointness, and post-composition gates.
pub struct CompositionEngine;

impl CompositionEngine {
    fn resolve_touched_files(repo_root: Option<&Path>, cand: &CompositionCandidate) -> Vec<String> {
        if !cand.touched_files.is_empty() {
            return cand.touched_files.clone();
        }
        let Some(root) = repo_root else {
            return Vec::new();
        };
        let out = Command::new("git")
            .args([
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                &cand.base_commit,
                &cand.candidate_commit,
            ])
            .current_dir(root)
            .output();
        match out {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect(),
            _ => Vec::new(),
        }
    }

    fn route_repair(
        queue_store: &TypedQueueStore,
        actor_node_id: &str,
        proof_id: &str,
        target_id: &str,
        reason: &str,
        now: u64,
    ) -> Result<()> {
        let q_item = TypedQueueItem::new(
            format!("Q-COMP-REPAIR-{}", proof_id),
            QueueKind::RepairQueue,
            ObjectKind::RepairTask,
            format!("comp-repair:{}:{}", target_id, proof_id),
            ObjectProvenance::new(
                OriginType::InternalValidator,
                actor_node_id,
                Some(format!("EX-COMP-{}", now)),
                Some(format!("EX-COMP-{}", now)),
                format!("corr-{}", target_id),
                proof_id,
            )?,
            reason.to_string(),
            now,
        )?;
        let _ = queue_store.enqueue(&q_item)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compose_batch(
        repo_root: Option<&Path>,
        queue_store: &TypedQueueStore,
        lease_store: &ClaimLeaseStore,
        comp_store: &CompositionProofStore,
        canonical_head: &str,
        candidates: &[CompositionCandidate],
        composition_gate_ok: bool,
        actor_node_id: &str,
        now: u64,
    ) -> Result<CompositionResult> {
        if candidates.is_empty()
            || canonical_head.trim().is_empty()
            || actor_node_id.trim().is_empty()
        {
            return Err(VwlError::InvalidTask(
                "Composition requires non-empty candidates, canonical_head, and actor_node_id"
                    .to_string(),
            ));
        }

        for cand in candidates {
            if cand.decision_outcome != DecisionOutcome::Confirmed {
                return Err(VwlError::VerificationFailed(format!(
                    "Cannot compose unconfirmed candidate '{}' ({:?})",
                    cand.candidate_commit, cand.decision_outcome
                )));
            }
        }

        let slot_id = format!("composition:{}", canonical_head);
        let lease = lease_store
            .acquire_lease(&ClaimLeaseRequest {
                slot_id: slot_id.clone(),
                slot_kind: SlotKind::CompositionSlot,
                owner_node_id: actor_node_id.to_string(),
                execution_id: Some(format!("EX-COMP-{}", now)),
                ttl_secs: Some(600),
                now,
            })?
            .lease;

        let candidate_commits: Vec<String> = candidates
            .iter()
            .map(|c| c.candidate_commit.clone())
            .collect();
        let work_unit_ids: Vec<String> =
            candidates.iter().map(|c| c.work_unit_id.clone()).collect();

        let mut hasher = Sha256::new();
        hasher.update(canonical_head.as_bytes());
        hasher.update(b"\x1f");
        for c in &candidate_commits {
            hasher.update(c.as_bytes());
            hasher.update(b"\x1f");
        }
        hasher.update(now.to_string().as_bytes());
        let digest = hex::encode(hasher.finalize());
        let proof_id = format!("COMP-{}", &digest[..14]);

        // 1. Base currency check: reject stale-base candidates without silent rebase
        let stale: Vec<&CompositionCandidate> = candidates
            .iter()
            .filter(|c| c.base_commit != canonical_head)
            .collect();
        if !stale.is_empty() {
            let reason = format!(
                "Stale base detected against canonical '{}': {}",
                canonical_head,
                stale
                    .iter()
                    .map(|c| format!("{}@{}", c.work_unit_id, c.base_commit))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            Self::route_repair(
                queue_store,
                actor_node_id,
                &proof_id,
                &work_unit_ids.join(","),
                &reason,
                now,
            )?;
            let proof = CompositionProof {
                proof_id,
                canonical_base: canonical_head.to_string(),
                composed_head: canonical_head.to_string(),
                candidate_commits,
                work_unit_ids,
                verdict: CompositionVerdict::StaleBase,
                conflict_files: Vec::new(),
                reason,
                repair_routed: true,
                created_at: now,
            };
            comp_store.save_proof(&proof)?;
            lease_store.release_lease(&slot_id, Some(actor_node_id), Some(lease.fencing_token))?;
            return Ok(CompositionResult { proof });
        }

        // 2. Pairwise file overlap check across parallel confirmed candidates
        let mut seen_files: BTreeMap<String, usize> = BTreeMap::new();
        let mut conflict_files_set: BTreeSet<String> = BTreeSet::new();
        for (idx, cand) in candidates.iter().enumerate() {
            for f in Self::resolve_touched_files(repo_root, cand) {
                if let Some(prev_idx) = seen_files.insert(f.clone(), idx) {
                    if prev_idx != idx {
                        conflict_files_set.insert(f);
                    }
                }
            }
        }
        let conflict_files: Vec<String> = conflict_files_set.into_iter().collect();
        if !conflict_files.is_empty() {
            let reason = format!(
                "Conflicting edits across parallel candidates on files: {:?}",
                conflict_files
            );
            Self::route_repair(
                queue_store,
                actor_node_id,
                &proof_id,
                &work_unit_ids.join(","),
                &reason,
                now,
            )?;
            let proof = CompositionProof {
                proof_id,
                canonical_base: canonical_head.to_string(),
                composed_head: canonical_head.to_string(),
                candidate_commits,
                work_unit_ids,
                verdict: CompositionVerdict::ConflictDetected,
                conflict_files,
                reason,
                repair_routed: true,
                created_at: now,
            };
            comp_store.save_proof(&proof)?;
            lease_store.release_lease(&slot_id, Some(actor_node_id), Some(lease.fencing_token))?;
            return Ok(CompositionResult { proof });
        }

        // 3. Post-composition verification gate check
        if !composition_gate_ok {
            let reason =
                "Post-composition verification gate failed (composition regression)".to_string();
            Self::route_repair(
                queue_store,
                actor_node_id,
                &proof_id,
                &work_unit_ids.join(","),
                &reason,
                now,
            )?;
            let proof = CompositionProof {
                proof_id,
                canonical_base: canonical_head.to_string(),
                composed_head: canonical_head.to_string(),
                candidate_commits,
                work_unit_ids,
                verdict: CompositionVerdict::RegressionDetected,
                conflict_files: Vec::new(),
                reason,
                repair_routed: true,
                created_at: now,
            };
            comp_store.save_proof(&proof)?;
            lease_store.release_lease(&slot_id, Some(actor_node_id), Some(lease.fencing_token))?;
            return Ok(CompositionResult { proof });
        }

        let composed_head = if candidate_commits.len() == 1 {
            candidate_commits[0].clone()
        } else {
            format!("COMPOSED-{}", &digest[..16])
        };

        let proof = CompositionProof {
            proof_id,
            canonical_base: canonical_head.to_string(),
            composed_head,
            candidate_commits,
            work_unit_ids,
            verdict: CompositionVerdict::Passed,
            conflict_files: Vec::new(),
            reason: "All candidates share fresh canonical base, are disjoint, and passed composition checks".to_string(),
            repair_routed: false,
            created_at: now,
        };
        comp_store.save_proof(&proof)?;
        lease_store.release_lease(&slot_id, Some(actor_node_id), Some(lease.fencing_token))?;
        Ok(CompositionResult { proof })
    }
}
