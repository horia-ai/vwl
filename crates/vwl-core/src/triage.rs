use crate::claim_lease::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind};
use crate::error::{Result, VwlError};
use crate::queues::{
    ObjectKind, ObjectProvenance, OriginType, QueueKind, TypedQueueItem, TypedQueueStore,
};
use crate::role_plan::{RolePlan, RoleStepEntry, RoleWorkLedger, RoleWorkLedgerStore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// 10 canonical terminal/routing outcomes of `Validator:Triage` (Wiki Section 186).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TriageOutcome {
    ReadyForSpec,
    NeedsRegressionAnalysis,
    NeedsSecurityAnalysis,
    NeedsHuman,
    Duplicate,
    AlreadyImplemented,
    NotReproducible,
    BlockedByDependency,
    OutOfScope,
    Unknown,
}

impl TriageOutcome {
    pub fn all() -> &'static [TriageOutcome] {
        &[
            Self::ReadyForSpec,
            Self::NeedsRegressionAnalysis,
            Self::NeedsSecurityAnalysis,
            Self::NeedsHuman,
            Self::Duplicate,
            Self::AlreadyImplemented,
            Self::NotReproducible,
            Self::BlockedByDependency,
            Self::OutOfScope,
            Self::Unknown,
        ]
    }

    pub fn target_queue(self) -> Option<QueueKind> {
        match self {
            Self::ReadyForSpec => Some(QueueKind::SpecQueue),
            Self::NeedsHuman | Self::Unknown => Some(QueueKind::HumanQueue),
            Self::NeedsRegressionAnalysis => Some(QueueKind::RepairQueue),
            Self::NeedsSecurityAnalysis => Some(QueueKind::SpecQueue),
            Self::Duplicate
            | Self::AlreadyImplemented
            | Self::NotReproducible
            | Self::BlockedByDependency
            | Self::OutOfScope => None,
        }
    }
}

/// Grounded intake artifact emitted by `Validator:Triage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueIntakeProof {
    pub proof_id: String,
    pub issue_ref: String,
    pub execution_id: String,
    pub triage_node_id: String,
    pub outcome: TriageOutcome,
    pub rationale: String,
    #[serde(default)]
    pub grounded_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reproducer_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed_queue: Option<QueueKind>,
    pub created_at: u64,
}

impl IssueIntakeProof {
    pub fn compute_digest(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        hex::encode(Sha256::digest(&bytes))
    }

    /// Deterministically checks that every claimed grounded file exists in `repo_root`
    /// and that `READY_FOR_SPEC` carries at least one grounded file or reproducer command.
    pub fn verify_grounding(repo_root: &Path, proof: &Self) -> Result<()> {
        for rel in &proof.grounded_files {
            if rel.trim().is_empty() || !repo_root.join(rel).exists() {
                return Err(VwlError::VerificationFailed(format!(
                    "Triage grounding failed: referenced file '{}' does not exist in repository",
                    rel
                )));
            }
        }
        if proof.outcome == TriageOutcome::ReadyForSpec
            && proof.grounded_files.is_empty()
            && proof
                .reproducer_command
                .as_deref()
                .is_none_or(|c| c.trim().is_empty())
        {
            return Err(VwlError::VerificationFailed(
                "Unsupported READY_FOR_SPEC triage without grounded files or reproducer command"
                    .to_string(),
            ));
        }
        Ok(())
    }
}

/// Input parameters for a `Validator:Triage` intake assessment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriageInput {
    pub issue_ref: String,
    pub execution_id: String,
    pub triage_node_id: String,
    pub title: String,
    pub summary: String,
    pub referenced_files: Vec<String>,
    pub reproducer_command: Option<String>,
    pub proposed_outcome: Option<TriageOutcome>,
    pub now: u64,
}

/// Complete output of `TriageEngine::assess_and_route`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriageResult {
    pub proof: IssueIntakeProof,
    pub routed_queue: Option<QueueKind>,
    pub role_ledger: RoleWorkLedger,
}

/// Persistent store for `IssueIntakeProof` artifacts under `.vwl/ledger/triage/`.
pub struct IssueIntakeProofStore {
    dir: PathBuf,
}

impl IssueIntakeProofStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root.join(".vwl").join("ledger").join("triage"),
        }
    }

    pub fn save_proof(&self, proof: &IssueIntakeProof) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("{}.yaml", proof.proof_id));
        let yaml = serde_yaml::to_string(proof)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn list_proofs(&self) -> Result<Vec<IssueIntakeProof>> {
        let mut items = Vec::new();
        if self.dir.exists() {
            for entry in fs::read_dir(&self.dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let p: IssueIntakeProof = serde_yaml::from_str(&raw)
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

/// `Validator:Triage` front-door intake engine.
pub struct TriageEngine;

impl TriageEngine {
    /// Claims `TriageSlot`, grounds issue evidence against `repo_root`, emits `IssueIntakeProof`
    /// + `vwl.triage/v1` `RoleWorkLedger`, and routes into the target segregated `TypedQueue`.
    pub fn assess_and_route(
        repo_root: &Path,
        queue_store: &TypedQueueStore,
        lease_store: &ClaimLeaseStore,
        proof_store: &IssueIntakeProofStore,
        input: &TriageInput,
    ) -> Result<TriageResult> {
        if input.issue_ref.trim().is_empty()
            || input.execution_id.trim().is_empty()
            || input.triage_node_id.trim().is_empty()
        {
            return Err(VwlError::InvalidTask(
                "TriageInput requires non-empty issue_ref, execution_id, and triage_node_id"
                    .to_string(),
            ));
        }

        let slot_id = format!("triage:{}", input.issue_ref);
        let lease = lease_store
            .acquire_lease(&ClaimLeaseRequest {
                slot_id: slot_id.clone(),
                slot_kind: SlotKind::TriageSlot,
                owner_node_id: input.triage_node_id.clone(),
                execution_id: Some(input.execution_id.clone()),
                ttl_secs: Some(600),
                now: input.now,
            })?
            .lease;

        let outcome = match input.proposed_outcome {
            Some(explicit) => explicit,
            None => Self::infer_outcome(repo_root, input),
        };
        let routed_queue = outcome.target_queue();

        let proof_id = format!(
            "INTAKE-{}-{}",
            input.issue_ref.replace(['/', ':', ' '], "-"),
            input.now
        );
        let proof = IssueIntakeProof {
            proof_id: proof_id.clone(),
            issue_ref: input.issue_ref.clone(),
            execution_id: input.execution_id.clone(),
            triage_node_id: input.triage_node_id.clone(),
            outcome,
            rationale: format!("{}: {}", input.title.trim(), input.summary.trim()),
            grounded_files: input.referenced_files.clone(),
            reproducer_command: input.reproducer_command.clone(),
            routed_queue,
            created_at: input.now,
        };

        // Fail closed before releasing/routing if claimed classification is ungrounded!
        let ground_res = IssueIntakeProof::verify_grounding(repo_root, &proof);
        if let Err(err) = ground_res {
            let _ = lease_store.release_lease(
                &slot_id,
                Some(&input.triage_node_id),
                Some(lease.fencing_token),
            );
            return Err(err);
        }

        proof_store.save_proof(&proof)?;

        if let Some(target_q) = routed_queue {
            let obj_kind = match target_q {
                QueueKind::SpecQueue => ObjectKind::SpecTask,
                QueueKind::HumanQueue => ObjectKind::HumanQuestion,
                QueueKind::RepairQueue => ObjectKind::RepairTask,
                _ => ObjectKind::SpecTask,
            };
            let q_item = TypedQueueItem::new(
                format!("Q-ROUTED-{}-{}", input.issue_ref, input.now),
                target_q,
                obj_kind,
                format!("intake:{}:{}", input.issue_ref, proof_id),
                ObjectProvenance::new(
                    OriginType::InternalValidator,
                    input.triage_node_id.clone(),
                    Some(input.execution_id.clone()),
                    Some(input.execution_id.clone()),
                    format!("corr-{}", input.issue_ref),
                    proof_id.clone(),
                )?,
                proof_id.clone(),
                input.now,
            )?;
            let _ = queue_store.enqueue(&q_item)?;
        }

        let triage_plan = RolePlan::base_by_id("vwl.triage/v1").ok_or_else(|| {
            VwlError::LedgerError("Base RolePlan vwl.triage/v1 missing".to_string())
        })?;
        let role_ledger = RoleWorkLedger {
            ledger_id: format!("RWL-TRIAGE-{}-{}", input.issue_ref, input.now),
            execution_id: input.execution_id.clone(),
            work_unit_id: input.issue_ref.clone(),
            candidate_commit: "intake".to_string(),
            role_plan_id: triage_plan.id.clone(),
            role_plan_digest: triage_plan.plan_digest(),
            docs_only: false,
            step_entries: vec![
                RoleStepEntry {
                    step_id: "intake_repro_check".to_string(),
                    receipt_ids: Vec::new(),
                    artifact_refs: vec![proof_id.clone()],
                },
                RoleStepEntry {
                    step_id: "queue_route_proof".to_string(),
                    receipt_ids: Vec::new(),
                    artifact_refs: vec![format!("route:{:?}", routed_queue)],
                },
            ],
            waivers: Vec::new(),
            archived_at: None,
        };
        RoleWorkLedgerStore::new(repo_root).save_active(&role_ledger)?;

        lease_store.release_lease(
            &slot_id,
            Some(&input.triage_node_id),
            Some(lease.fencing_token),
        )?;

        Ok(TriageResult {
            proof,
            routed_queue,
            role_ledger,
        })
    }

    fn infer_outcome(repo_root: &Path, input: &TriageInput) -> TriageOutcome {
        let text = format!("{} {}", input.title, input.summary).to_ascii_lowercase();
        if text.contains("security") || text.contains("vulnerability") || text.contains("secret") {
            return TriageOutcome::NeedsSecurityAnalysis;
        }
        if text.contains("regression") || text.contains("broke") {
            return TriageOutcome::NeedsRegressionAnalysis;
        }
        let has_valid_file = !input.referenced_files.is_empty()
            && input
                .referenced_files
                .iter()
                .all(|f| repo_root.join(f).exists());
        let has_repro = input
            .reproducer_command
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty());
        if has_valid_file || has_repro {
            TriageOutcome::ReadyForSpec
        } else {
            TriageOutcome::NeedsHuman
        }
    }
}
