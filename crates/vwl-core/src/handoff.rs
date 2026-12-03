//! Durable WorkUnit handoff across agents, models and harnesses (spec v6.6 §328–339).
//!
//! A WorkUnit is the durable job; an Execution is one bounded attempt; a model/harness session is
//! disposable. An interrupted Execution (quota, context, crash, …) leaves an [`ExecutionCheckpoint`]
//! under `.vwl/ledger/handoffs/<work-unit>/`. A successor obtains a new Execution generation and a
//! new fenced lease; only receipt-backed predicates are reused, and only on an unchanged base.

use crate::claim_lease::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind};
use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Default Developer RolePlan steps (spec §334) used when a checkpoint names no explicit plan.
pub const DEFAULT_DEVELOPER_PREDICATES: &[&str] = &[
    "baseline_green",
    "reproduce",
    "create_failing_test",
    "prove_RED",
    "implement",
    "prove_GREEN",
    "refactor",
    "integration",
    "static_gates",
    "produce_candidate",
];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum InterruptionClass {
    QuotaExhausted,
    RateLimited,
    ContextExhausted,
    ModelUnavailable,
    HarnessExited,
    NodeOffline,
    ProcessCrashed,
    ManualPause,
    PolicyBudgetExhausted,
    UnknownExternalEffect,
}

impl InterruptionClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::QuotaExhausted => "QUOTA_EXHAUSTED",
            Self::RateLimited => "RATE_LIMITED",
            Self::ContextExhausted => "CONTEXT_EXHAUSTED",
            Self::ModelUnavailable => "MODEL_UNAVAILABLE",
            Self::HarnessExited => "HARNESS_EXITED",
            Self::NodeOffline => "NODE_OFFLINE",
            Self::ProcessCrashed => "PROCESS_CRASHED",
            Self::ManualPause => "MANUAL_PAUSE",
            Self::PolicyBudgetExhausted => "POLICY_BUDGET_EXHAUSTED",
            Self::UnknownExternalEffect => "UNKNOWN_EXTERNAL_EFFECT",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let norm = raw.trim().to_ascii_uppercase().replace('-', "_");
        Ok(match norm.as_str() {
            "QUOTA_EXHAUSTED" => Self::QuotaExhausted,
            "RATE_LIMITED" => Self::RateLimited,
            "CONTEXT_EXHAUSTED" => Self::ContextExhausted,
            "MODEL_UNAVAILABLE" => Self::ModelUnavailable,
            "HARNESS_EXITED" => Self::HarnessExited,
            "NODE_OFFLINE" => Self::NodeOffline,
            "PROCESS_CRASHED" => Self::ProcessCrashed,
            "MANUAL_PAUSE" => Self::ManualPause,
            "POLICY_BUDGET_EXHAUSTED" => Self::PolicyBudgetExhausted,
            "UNKNOWN_EXTERNAL_EFFECT" => Self::UnknownExternalEffect,
            other => {
                return Err(VwlError::InvalidTask(format!(
                    "Unknown interruption class '{other}'"
                )))
            }
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PredicateStatus {
    /// Backed by a receipt; reusable only while its validity predicates still hold.
    Verified,
    /// Handoff context only; can never satisfy a RolePlan predicate.
    Partial,
    NotStarted,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PredicateState {
    pub name: String,
    pub status: PredicateStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reused_from: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EffectStatus {
    Applied,
    NotApplied,
    /// A missing result does not prove the operation did not happen: hold/escalate, never guess.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutstandingEffect {
    pub op_id: String,
    pub description: String,
    pub status: EffectStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecutionCheckpoint {
    pub work_unit_id: String,
    pub execution_id: String,
    pub generation: u32,
    pub node_id: String,
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub base_sha: String,
    pub fence: u64,
    pub predicates: Vec<PredicateState>,
    #[serde(default)]
    pub effects: Vec<OutstandingEffect>,
    /// Partial/unverified state: context for the successor, never evidence.
    #[serde(default)]
    pub context_notes: Vec<String>,
    /// `None` while the Execution is the active generation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interruption: Option<InterruptionClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_from: Option<String>,
    #[serde(default)]
    pub stale_parent: bool,
    pub created_at: u64,
}

impl ExecutionCheckpoint {
    pub fn validate(&self) -> Result<()> {
        if self.work_unit_id.trim().is_empty() || self.node_id.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "Checkpoint work_unit_id and node_id must be non-empty".to_string(),
            ));
        }
        for p in &self.predicates {
            if p.status == PredicateStatus::Verified
                && p.receipt_digest
                    .as_deref()
                    .is_none_or(|d| d.trim().is_empty())
            {
                return Err(VwlError::InvalidTask(format!(
                    "Predicate '{}' cannot be VERIFIED without a receipt digest (receipts, not prose)",
                    p.name
                )));
            }
        }
        Ok(())
    }

    pub fn first_unsatisfied(&self) -> Option<&str> {
        self.predicates
            .iter()
            .find(|p| p.status != PredicateStatus::Verified)
            .map(|p| p.name.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct ResumeRequest {
    pub work_unit_id: String,
    pub successor_node_id: String,
    pub harness: String,
    pub model: Option<String>,
    pub current_base_sha: String,
    pub ttl_secs: Option<u64>,
    pub now: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumePlan {
    pub work_unit_id: String,
    pub execution_id: String,
    pub generation: u32,
    pub fence: u64,
    pub stale_parent: bool,
    pub reused_predicates: Vec<String>,
    pub reexecute_predicates: Vec<String>,
    pub first_unsatisfied: Option<String>,
    pub context_notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HandoffSummary {
    pub executions: usize,
    pub handoffs: usize,
    pub interruptions: BTreeMap<String, usize>,
    pub verified_steps_reused: usize,
    pub steps_reexecuted: usize,
    pub stale_parent_handoffs: usize,
}

pub struct HandoffStore {
    dir: PathBuf,
    leases: ClaimLeaseStore,
}

impl HandoffStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root.join(".vwl").join("ledger").join("handoffs"),
            leases: ClaimLeaseStore::new(repo_root),
        }
    }

    fn wu_dir(&self, wu: &str) -> Result<PathBuf> {
        if wu.is_empty() || wu.contains('/') || wu.contains("..") {
            return Err(VwlError::InvalidTask(format!(
                "Invalid work unit id '{wu}'"
            )));
        }
        Ok(self.dir.join(wu))
    }

    fn write(&self, cp: &ExecutionCheckpoint) -> Result<()> {
        let dir = self.wu_dir(&cp.work_unit_id)?;
        fs::create_dir_all(&dir)?;
        let yaml =
            serde_yaml::to_string(cp).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let path = dir.join(format!("{}.yaml", cp.execution_id));
        let tmp = dir.join(format!(".{}.tmp", cp.execution_id));
        fs::write(&tmp, yaml)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Execution lineage EX-1 -> EX-2 -> … ordered by generation.
    pub fn lineage(&self, wu: &str) -> Result<Vec<ExecutionCheckpoint>> {
        let dir = self.wu_dir(wu)?;
        let mut out = Vec::new();
        if dir.exists() {
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let cp: ExecutionCheckpoint = serde_yaml::from_str(&fs::read_to_string(&path)?)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    out.push(cp);
                }
            }
        }
        out.sort_by_key(|c| c.generation);
        Ok(out)
    }

    pub fn latest(&self, wu: &str) -> Result<Option<ExecutionCheckpoint>> {
        Ok(self.lineage(wu)?.pop())
    }

    /// Start EX-1 for a WorkUnit that already holds a lease for `node_id`.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_execution(
        &self,
        wu: &str,
        node_id: &str,
        harness: &str,
        model: Option<String>,
        base_sha: &str,
        predicate_names: &[&str],
        now: u64,
    ) -> Result<ExecutionCheckpoint> {
        if self.latest(wu)?.is_some() {
            return Err(VwlError::InvalidTask(format!(
                "WorkUnit '{wu}' already has an Execution lineage; use resume"
            )));
        }
        let lease = self.leases.get_lease(wu)?.ok_or_else(|| {
            VwlError::LedgerError(format!("CLAIM_MISSING: WorkUnit '{wu}' has no ClaimLease"))
        })?;
        if lease.owner_node_id != node_id || lease.released {
            return Err(VwlError::LedgerError(format!(
                "CLAIM_CONFLICT: '{node_id}' does not hold an active lease on '{wu}'"
            )));
        }
        let cp = ExecutionCheckpoint {
            work_unit_id: wu.to_string(),
            execution_id: format!("{wu}-EX-1"),
            generation: 1,
            node_id: node_id.to_string(),
            harness: harness.to_string(),
            model,
            base_sha: base_sha.to_string(),
            fence: lease.fencing_token,
            predicates: predicate_names
                .iter()
                .map(|n| PredicateState {
                    name: n.to_string(),
                    status: PredicateStatus::NotStarted,
                    receipt_digest: None,
                    reused_from: None,
                })
                .collect(),
            effects: Vec::new(),
            context_notes: Vec::new(),
            interruption: None,
            resumed_from: None,
            stale_parent: false,
            created_at: now,
        };
        self.write(&cp)?;
        Ok(cp)
    }

    /// Persist the final state of the active Execution with its interruption reason, then release its
    /// lease at the Execution's own fence (a stale caller cannot release a newer generation).
    pub fn interrupt(
        &self,
        mut cp: ExecutionCheckpoint,
        reason: InterruptionClass,
    ) -> Result<ExecutionCheckpoint> {
        cp.validate()?;
        let current = self.latest(&cp.work_unit_id)?.ok_or_else(|| {
            VwlError::InvalidTask(format!("No Execution lineage for '{}'", cp.work_unit_id))
        })?;
        if current.execution_id != cp.execution_id {
            return Err(VwlError::LedgerError(format!(
                "STALE_FENCE: '{}' is not the current Execution (current is '{}')",
                cp.execution_id, current.execution_id
            )));
        }
        cp.interruption = Some(reason);
        self.write(&cp)?;
        self.leases
            .release_lease(&cp.work_unit_id, Some(&cp.node_id), Some(cp.fence))?;
        Ok(cp)
    }

    pub fn reconcile_effect(
        &self,
        wu: &str,
        op_id: &str,
        status: EffectStatus,
    ) -> Result<ExecutionCheckpoint> {
        let mut cp = self
            .latest(wu)?
            .ok_or_else(|| VwlError::InvalidTask(format!("No Execution lineage for '{wu}'")))?;
        let effect = cp
            .effects
            .iter_mut()
            .find(|e| e.op_id == op_id)
            .ok_or_else(|| {
                VwlError::InvalidTask(format!("Unknown outstanding effect '{op_id}'"))
            })?;
        effect.status = status;
        self.write(&cp)?;
        Ok(cp)
    }

    /// Resume an interrupted WorkUnit as a new Execution generation under a new fence.
    pub fn resume(&self, req: &ResumeRequest) -> Result<ResumePlan> {
        let prev = self.latest(&req.work_unit_id)?.ok_or_else(|| {
            VwlError::InvalidTask(format!(
                "WorkUnit '{}' has no checkpoint to resume",
                req.work_unit_id
            ))
        })?;
        if prev.interruption.is_none() {
            return Err(VwlError::LedgerError(format!(
                "CLAIM_CONFLICT: Execution '{}' is still active; interrupt it before handoff",
                prev.execution_id
            )));
        }
        let unknown: Vec<&str> = prev
            .effects
            .iter()
            .filter(|e| e.status == EffectStatus::Unknown)
            .map(|e| e.op_id.as_str())
            .collect();
        if !unknown.is_empty() {
            return Err(VwlError::LedgerError(format!(
                "UNKNOWN_EFFECT_HOLD: reconcile {} outstanding effect(s) before resume: {}",
                unknown.len(),
                unknown.join(", ")
            )));
        }

        let decision = self.leases.acquire_lease(&ClaimLeaseRequest {
            slot_id: req.work_unit_id.clone(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: req.successor_node_id.clone(),
            execution_id: Some(format!("{}-EX-{}", req.work_unit_id, prev.generation + 1)),
            ttl_secs: req.ttl_secs,
            now: req.now,
        })?;

        let stale = prev.base_sha != req.current_base_sha;
        let mut reused = Vec::new();
        let mut reexecute = Vec::new();
        let mut notes = prev.context_notes.clone();
        let predicates: Vec<PredicateState> = prev
            .predicates
            .iter()
            .map(|p| match p.status {
                PredicateStatus::Verified if !stale => {
                    reused.push(p.name.clone());
                    PredicateState {
                        name: p.name.clone(),
                        status: PredicateStatus::Verified,
                        receipt_digest: p.receipt_digest.clone(),
                        reused_from: Some(prev.execution_id.clone()),
                    }
                }
                other => {
                    reexecute.push(p.name.clone());
                    if other == PredicateStatus::Partial {
                        notes.push(format!(
                            "predicate '{}' was PARTIAL in {} (context only)",
                            p.name, prev.execution_id
                        ));
                    }
                    PredicateState {
                        name: p.name.clone(),
                        status: PredicateStatus::NotStarted,
                        receipt_digest: None,
                        reused_from: None,
                    }
                }
            })
            .collect();

        let next = ExecutionCheckpoint {
            work_unit_id: req.work_unit_id.clone(),
            execution_id: format!("{}-EX-{}", req.work_unit_id, prev.generation + 1),
            generation: prev.generation + 1,
            node_id: req.successor_node_id.clone(),
            harness: req.harness.clone(),
            model: req.model.clone(),
            base_sha: req.current_base_sha.clone(),
            fence: decision.lease.fencing_token,
            predicates,
            effects: prev.effects.clone(),
            context_notes: notes.clone(),
            interruption: None,
            resumed_from: Some(prev.execution_id.clone()),
            stale_parent: stale,
            created_at: req.now,
        };
        self.write(&next)?;
        Ok(ResumePlan {
            work_unit_id: next.work_unit_id.clone(),
            execution_id: next.execution_id.clone(),
            generation: next.generation,
            fence: next.fence,
            stale_parent: stale,
            reused_predicates: reused,
            reexecute_predicates: reexecute,
            first_unsatisfied: next.first_unsatisfied().map(str::to_string),
            context_notes: notes,
        })
    }

    pub fn summary(&self, wu: &str) -> Result<HandoffSummary> {
        let lineage = self.lineage(wu)?;
        let mut s = HandoffSummary {
            executions: lineage.len(),
            ..Default::default()
        };
        for (i, cp) in lineage.iter().enumerate() {
            if let Some(reason) = cp.interruption {
                *s.interruptions
                    .entry(reason.as_str().to_string())
                    .or_default() += 1;
            }
            if cp.resumed_from.is_some() {
                s.handoffs += 1;
                s.verified_steps_reused += cp
                    .predicates
                    .iter()
                    .filter(|p| p.reused_from.is_some())
                    .count();
                if i > 0 {
                    s.steps_reexecuted += lineage[i - 1]
                        .predicates
                        .iter()
                        .filter(|p| p.status != PredicateStatus::Verified || cp.stale_parent)
                        .count();
                }
                if cp.stale_parent {
                    s.stale_parent_handoffs += 1;
                }
            }
        }
        Ok(s)
    }
}
