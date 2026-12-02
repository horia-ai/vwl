use crate::error::{Result, VwlError};
use crate::queues::{
    ObjectKind, ObjectProvenance, OriginType, QueueKind, TypedQueueItem, TypedQueueStore,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// 10 canonical `HumanEscalation` reason codes (Wiki Section 190).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EscalationReasonCode {
    AmbiguousIntent,
    ConflictingRequirements,
    BusinessDecision,
    MissingInformation,
    DestructiveChange,
    SecurityPolicyDecision,
    UnresolvedValidatorConflict,
    IndependenceUnavailable,
    BudgetApproval,
    OutOfPolicy,
}

impl EscalationReasonCode {
    pub fn all() -> &'static [EscalationReasonCode] {
        &[
            Self::AmbiguousIntent,
            Self::ConflictingRequirements,
            Self::BusinessDecision,
            Self::MissingInformation,
            Self::DestructiveChange,
            Self::SecurityPolicyDecision,
            Self::UnresolvedValidatorConflict,
            Self::IndependenceUnavailable,
            Self::BudgetApproval,
            Self::OutOfPolicy,
        ]
    }

    pub fn from_str_flexible(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "AMBIGUOUS_INTENT" => Some(Self::AmbiguousIntent),
            "CONFLICTING_REQUIREMENTS" => Some(Self::ConflictingRequirements),
            "BUSINESS_DECISION" => Some(Self::BusinessDecision),
            "MISSING_INFORMATION" => Some(Self::MissingInformation),
            "DESTRUCTIVE_CHANGE" => Some(Self::DestructiveChange),
            "SECURITY_POLICY_DECISION" => Some(Self::SecurityPolicyDecision),
            "UNRESOLVED_VALIDATOR_CONFLICT" => Some(Self::UnresolvedValidatorConflict),
            "INDEPENDENCE_UNAVAILABLE" => Some(Self::IndependenceUnavailable),
            "BUDGET_APPROVAL" => Some(Self::BudgetApproval),
            "OUT_OF_POLICY" => Some(Self::OutOfPolicy),
            _ => None,
        }
    }
}

/// Lifecycle state of a `HumanEscalation` object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EscalationStatus {
    Waiting,
    Resolved,
    Cancelled,
}

/// Authoritative human answer closing a `WAITING` escalation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanDecision {
    pub decision_id: String,
    pub escalation_id: String,
    pub decided_by: String,
    pub answer: String,
    pub via_channel: String,
    pub promote_as_new_intent: bool,
    pub decided_at: u64,
}

/// Persistent `WAITING` escalation awaiting a `HumanDecision`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEscalation {
    pub escalation_id: String,
    pub work_unit_id: String,
    pub waiting_execution_id: String,
    pub raised_by_node_id: String,
    pub origin_type: OriginType,
    pub reason_code: EscalationReasonCode,
    pub question: String,
    pub correlation_key: String,
    pub github_label: String,
    pub queue_item_id: String,
    pub status: EscalationStatus,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<HumanDecision>,
}

/// Parameters for raising a `HumanEscalation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EscalationRequest {
    pub work_unit_id: String,
    pub waiting_execution_id: String,
    pub raised_by_node_id: String,
    pub origin_type: OriginType,
    pub reason_code: EscalationReasonCode,
    pub question: String,
    pub correlation_key: String,
    pub now: u64,
}

/// Parameters for resolving a waiting escalation via CLI or GitHub reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanDecisionInput {
    pub escalation_id: String,
    pub decided_by: String,
    pub answer: String,
    pub via_channel: String,
    pub promote_as_new_intent: bool,
    pub now: u64,
}

/// Deterministic resume payload returned once a `HumanDecision` unblocks `WAITING`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeToken {
    pub waiting_execution_id: String,
    pub escalation_id: String,
    pub decision: HumanDecision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EscalationResolution {
    pub escalation: HumanEscalation,
    pub resume: ResumeToken,
}

/// Persistent store under `.vwl/ledger/escalations/`.
pub struct EscalationStore {
    dir: PathBuf,
}

impl EscalationStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root.join(".vwl").join("ledger").join("escalations"),
        }
    }

    pub fn save_escalation(&self, esc: &HumanEscalation) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("{}.yaml", esc.escalation_id));
        let yaml =
            serde_yaml::to_string(esc).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn get_escalation(&self, escalation_id: &str) -> Result<Option<HumanEscalation>> {
        let path = self.dir.join(format!("{}.yaml", escalation_id));
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path)?;
        let esc: HumanEscalation =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        Ok(Some(esc))
    }

    pub fn list_escalations(&self) -> Result<Vec<HumanEscalation>> {
        let mut items = Vec::new();
        if self.dir.exists() {
            for entry in fs::read_dir(&self.dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let esc: HumanEscalation = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    items.push(esc);
                }
            }
        }
        items.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then(a.escalation_id.cmp(&b.escalation_id))
        });
        Ok(items)
    }
}

/// Coordinator for `HumanEscalation` opening, deduplication, and `WAITING -> Resolved` resume.
pub struct EscalationEngine;

impl EscalationEngine {
    pub fn open_escalation(
        store: &EscalationStore,
        queue_store: &TypedQueueStore,
        req: &EscalationRequest,
    ) -> Result<HumanEscalation> {
        if req.work_unit_id.trim().is_empty()
            || req.waiting_execution_id.trim().is_empty()
            || req.question.trim().is_empty()
        {
            return Err(VwlError::InvalidTask(
                "EscalationRequest requires non-empty work_unit_id, waiting_execution_id, and question"
                    .to_string(),
            ));
        }

        // Prevent duplicate waiting question for same (work_unit, reason, correlation_key)
        for existing in store.list_escalations()? {
            if existing.status == EscalationStatus::Waiting
                && existing.work_unit_id == req.work_unit_id
                && existing.reason_code == req.reason_code
                && existing.correlation_key == req.correlation_key
            {
                return Ok(existing);
            }
        }

        let mut hasher = Sha256::new();
        let reason_str = format!("{:?}", req.reason_code);
        for part in [
            req.work_unit_id.as_str(),
            req.waiting_execution_id.as_str(),
            reason_str.as_str(),
            req.correlation_key.as_str(),
            &req.now.to_string(),
        ] {
            hasher.update(part.as_bytes());
            hasher.update(b"\x1f");
        }
        let digest = hex::encode(hasher.finalize());
        let escalation_id = format!("ESC-{}", &digest[..12]);
        let queue_item_id = format!("Q-ESC-{}", escalation_id);

        let origin = match req.origin_type {
            OriginType::ExternalHuman | OriginType::VwlProjection => OriginType::InternalValidator,
            other => other,
        };
        let q_item = TypedQueueItem::new(
            queue_item_id.clone(),
            QueueKind::HumanQueue,
            ObjectKind::HumanQuestion,
            format!("esc:{}", escalation_id),
            ObjectProvenance::new(
                origin,
                req.raised_by_node_id.clone(),
                Some(req.waiting_execution_id.clone()),
                Some(req.waiting_execution_id.clone()),
                req.correlation_key.clone(),
                escalation_id.clone(),
            )?,
            req.question.clone(),
            req.now,
        )?;
        let _ = queue_store.enqueue(&q_item)?;

        let esc = HumanEscalation {
            escalation_id,
            work_unit_id: req.work_unit_id.clone(),
            waiting_execution_id: req.waiting_execution_id.clone(),
            raised_by_node_id: req.raised_by_node_id.clone(),
            origin_type: origin,
            reason_code: req.reason_code,
            question: req.question.clone(),
            correlation_key: req.correlation_key.clone(),
            github_label: "vwl:needs-human".to_string(),
            queue_item_id,
            status: EscalationStatus::Waiting,
            created_at: req.now,
            decision: None,
        };
        store.save_escalation(&esc)?;
        Ok(esc)
    }

    pub fn record_decision(
        store: &EscalationStore,
        queue_store: &TypedQueueStore,
        input: &HumanDecisionInput,
    ) -> Result<EscalationResolution> {
        if input.decided_by.trim().is_empty() || input.answer.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "HumanDecision requires non-empty decided_by authority and answer".to_string(),
            ));
        }

        let mut esc = store.get_escalation(&input.escalation_id)?.ok_or_else(|| {
            VwlError::LedgerError(format!(
                "HumanEscalation '{}' not found",
                input.escalation_id
            ))
        })?;
        if esc.status != EscalationStatus::Waiting {
            return Err(VwlError::LedgerError(format!(
                "HumanEscalation '{}' is already {:?} and cannot be overwritten",
                input.escalation_id, esc.status
            )));
        }

        let decision = HumanDecision {
            decision_id: format!("HDEC-{}-{}", esc.escalation_id, input.now),
            escalation_id: esc.escalation_id.clone(),
            decided_by: input.decided_by.clone(),
            answer: input.answer.clone(),
            via_channel: input.via_channel.clone(),
            promote_as_new_intent: input.promote_as_new_intent,
            decided_at: input.now,
        };
        esc.status = EscalationStatus::Resolved;
        esc.decision = Some(decision.clone());
        store.save_escalation(&esc)?;
        let _ = queue_store.mark_processed(&esc.queue_item_id);

        let resume = ResumeToken {
            waiting_execution_id: esc.waiting_execution_id.clone(),
            escalation_id: esc.escalation_id.clone(),
            decision,
        };
        Ok(EscalationResolution {
            escalation: esc,
            resume,
        })
    }
}
