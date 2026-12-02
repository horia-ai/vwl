use crate::error::{Result, VwlError};
use crate::factory::Challenge;
use crate::receipt_verifier::{ReceiptExpectation, ReceiptVerdictKind, ReceiptVerifier};
use crate::role_plan::{RolePlan, RoleStepEntry, RoleWorkLedger, RoleWorkLedgerStore};
use crate::supervisor::ExecutionReceipt;
use crate::taxonomy::{ExecutionIdentity, Mode, ValidatorRole};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Outcome of an isolated `Validator:Challenger` adversarial evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ChallengerOutcome {
    ChallengedCleared,
    FalsifiedBlockedForRepair,
    EscalatedToHuman,
}

/// Input submitted by an isolated Challenger execution against a primary Validator PASS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengeSubmission {
    pub candidate_commit: String,
    pub work_unit_id: String,
    pub primary_validator_execution_id: String,
    pub challenger_execution: ExecutionIdentity,
    pub objection_claim: bool,
    pub failing_gate: Option<String>,
    pub reproducer_receipt: Option<ExecutionReceipt>,
    pub reproducer_reason: Option<String>,
    pub counterexample_notes: String,
    pub round: u32,
    pub max_rounds: u32,
    pub now: u64,
}

/// Persisted report from `ChallengerEngine::evaluate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChallengeReport {
    pub report_id: String,
    pub candidate_commit: String,
    pub work_unit_id: String,
    pub challenger_execution_id: String,
    pub outcome: ChallengerOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge: Option<Challenge>,
    pub counterexample_notes: String,
    pub role_ledger: RoleWorkLedger,
    pub round: u32,
    pub created_at: u64,
}

/// Persistent store under `.vwl/ledger/challenges/` for `ChallengeReport`s.
pub struct ChallengeReportStore {
    dir: PathBuf,
}

impl ChallengeReportStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root.join(".vwl").join("ledger").join("challenges"),
        }
    }

    pub fn save_report(&self, report: &ChallengeReport) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("{}.yaml", report.report_id));
        let yaml = serde_yaml::to_string(report)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn list_reports(&self) -> Result<Vec<ChallengeReport>> {
        let mut items = Vec::new();
        if self.dir.exists() {
            for entry in fs::read_dir(&self.dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let r: ChallengeReport = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    items.push(r);
                }
            }
        }
        items.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then(a.report_id.cmp(&b.report_id))
        });
        Ok(items)
    }
}

/// Independent adversarial Challenger verifier & bounded escalation guard.
pub struct ChallengerEngine;

impl ChallengerEngine {
    /// Evaluates a Challenger submission:
    /// - Enforces isolated `Validator:Challenger` execution identity distinct from primary Validator.
    /// - Rejects any objection claim lacking an authentic failing `ExecutionReceipt` (`exit_code != 0`).
    /// - Enforces bounded `round <= max_rounds` escalation guard.
    pub fn evaluate(
        repo_root: &Path,
        store: &ChallengeReportStore,
        sub: &ChallengeSubmission,
        expectation: Option<&ReceiptExpectation>,
    ) -> Result<ChallengeReport> {
        if sub.challenger_execution.mode != Mode::Validator
            || sub.challenger_execution.validator_role != Some(ValidatorRole::Challenger)
        {
            return Err(VwlError::VerificationFailed(
                "Challenger evaluation requires Mode::Validator + ValidatorRole::Challenger"
                    .to_string(),
            ));
        }

        if sub.challenger_execution.execution_id == sub.primary_validator_execution_id {
            return Err(VwlError::VerificationFailed(
                "Challenger cannot share execution_id with primary Validator".to_string(),
            ));
        }

        if sub.counterexample_notes.trim().is_empty() {
            return Err(VwlError::InvalidProof(
                "Challenger counterexample_notes must not be empty".to_string(),
            ));
        }

        let chal_plan = RolePlan::base_by_id("vwl.challenger/v1").ok_or_else(|| {
            VwlError::LedgerError("Base RolePlan vwl.challenger/v1 missing".to_string())
        })?;

        let mut artifact_refs = vec![format!("notes:{}", sub.challenger_execution.execution_id)];
        let (outcome, challenge) = if !sub.objection_claim {
            (ChallengerOutcome::ChallengedCleared, None)
        } else {
            let Some(ref rcpt) = sub.reproducer_receipt else {
                return Err(VwlError::VerificationFailed(
                    "Challenger objection rejected: missing grounded failing ExecutionReceipt"
                        .to_string(),
                ));
            };
            let gate = sub
                .failing_gate
                .as_deref()
                .filter(|g| !g.trim().is_empty())
                .ok_or_else(|| {
                    VwlError::VerificationFailed(
                        "Challenger objection requires non-empty failing_gate".to_string(),
                    )
                })?;
            let reason = sub
                .reproducer_reason
                .as_deref()
                .filter(|r| !r.trim().is_empty())
                .ok_or_else(|| {
                    VwlError::VerificationFailed(
                        "Challenger objection requires non-empty reproducer_reason".to_string(),
                    )
                })?;

            // Verify reproducer receipt authenticity and confirm it actually FAILED (exit_code != 0)!
            if let Some(exp) = expectation {
                let seen = BTreeSet::new();
                let vr = ReceiptVerifier::verify_one(Some(rcpt), exp, &seen, sub.now);
                if vr.verdict != ReceiptVerdictKind::ResultFailure {
                    return Err(VwlError::VerificationFailed(format!(
                        "Challenger reproducer receipt must be authentic ResultFailure, got {:?} ({})",
                        vr.verdict,
                        vr.reasons.join("; ")
                    )));
                }
            } else {
                if !rcpt.verify_integrity().unwrap_or(false)
                    || rcpt.candidate_commit != sub.candidate_commit
                    || rcpt.exit_code == 0
                {
                    return Err(VwlError::VerificationFailed(
                        "Challenger reproducer receipt must be authentic, bound to candidate, and fail with non-zero exit_code"
                            .to_string(),
                    ));
                }
            }

            artifact_refs.push(rcpt.receipt_id.clone());
            let ch = Challenge::new(
                format!("CHAL-{}-R{}", sub.work_unit_id, sub.round),
                sub.candidate_commit.clone(),
                sub.challenger_execution.node_id.clone(),
                gate,
                Some(rcpt.receipt_id.clone()),
                reason,
            );

            if sub.round > sub.max_rounds {
                (ChallengerOutcome::EscalatedToHuman, Some(ch))
            } else {
                (ChallengerOutcome::FalsifiedBlockedForRepair, Some(ch))
            }
        };

        let report_id = format!("CHALRPT-{}-{}", sub.work_unit_id, sub.now);
        let role_ledger = RoleWorkLedger {
            ledger_id: format!("RWL-CHAL-{}-{}", sub.work_unit_id, sub.now),
            execution_id: sub.challenger_execution.execution_id.clone(),
            work_unit_id: sub.work_unit_id.clone(),
            candidate_commit: sub.candidate_commit.clone(),
            role_plan_id: chal_plan.id.clone(),
            role_plan_digest: chal_plan.plan_digest(),
            docs_only: false,
            step_entries: vec![
                RoleStepEntry {
                    step_id: "adversarial_probe".to_string(),
                    receipt_ids: sub
                        .reproducer_receipt
                        .iter()
                        .map(|r| r.receipt_id.clone())
                        .collect(),
                    artifact_refs,
                },
                RoleStepEntry {
                    step_id: "challenger_verdict".to_string(),
                    receipt_ids: Vec::new(),
                    artifact_refs: vec![format!("verdict:{:?}", outcome)],
                },
            ],
            waivers: Vec::new(),
            archived_at: None,
        };
        RoleWorkLedgerStore::new(repo_root).save_active(&role_ledger)?;

        let report = ChallengeReport {
            report_id,
            candidate_commit: sub.candidate_commit.clone(),
            work_unit_id: sub.work_unit_id.clone(),
            challenger_execution_id: sub.challenger_execution.execution_id.clone(),
            outcome,
            challenge,
            counterexample_notes: sub.counterexample_notes.clone(),
            role_ledger,
            round: sub.round,
            created_at: sub.now,
        };
        store.save_report(&report)?;
        Ok(report)
    }
}
