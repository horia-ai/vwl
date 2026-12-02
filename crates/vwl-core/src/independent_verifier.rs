use crate::claim_lease::ClaimLease;
use crate::decision::{Decision, DecisionOutcome};
use crate::identity::verify_signature;
use crate::proof::{Proof, ProofType, Verdict};
use crate::receipt_verifier::ReceiptExpectation;
use crate::role_plan::{EvidenceClass, RolePlan, RoleWorkLedger, StepRequirement};
use crate::supervisor::ExecutionReceipt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

/// Inputs supplied to `IndependentVerifier::recompute`.
///
/// Intentionally separate from `DecisionEngine` and `LedgerVerifier` to eliminate shared-bug blind spots.
pub struct IndependentVerificationInput<'a> {
    pub repo_root: Option<&'a Path>,
    pub candidate_commit: &'a str,
    pub proofs: &'a [Proof],
    pub required_proof_types: &'a [ProofType],
    pub role_plan: Option<&'a RolePlan>,
    pub role_ledger: Option<&'a RoleWorkLedger>,
    pub receipts: &'a [ExecutionReceipt],
    pub receipt_expectation: Option<&'a ReceiptExpectation>,
    pub claim_lease: Option<&'a ClaimLease>,
    pub expected_fence: Option<u64>,
    pub now: u64,
}

/// Independent predicate recomputation result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndependentVerdict {
    pub candidate_commit: String,
    pub outcome: DecisionOutcome,
    pub failed_predicates: Vec<String>,
    pub pending_predicates: Vec<String>,
    pub checked_receipt_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_tree_digest: Option<String>,
}

/// Parity comparison between `DecisionEngine` and `IndependentVerifier`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndependentReconciliation {
    pub parity: bool,
    pub engine_outcome: DecisionOutcome,
    pub independent_outcome: DecisionOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discrepancy_reason: Option<String>,
}

/// Compares a primary `DecisionEngine` outcome with an independently recomputed verdict.
pub fn reconcile_decision(
    engine_decision: &Decision,
    indep: &IndependentVerdict,
) -> IndependentReconciliation {
    if engine_decision.outcome == indep.outcome {
        IndependentReconciliation {
            parity: true,
            engine_outcome: engine_decision.outcome,
            independent_outcome: indep.outcome,
            discrepancy_reason: None,
        }
    } else {
        IndependentReconciliation {
            parity: false,
            engine_outcome: engine_decision.outcome,
            independent_outcome: indep.outcome,
            discrepancy_reason: Some(format!(
                "Discrepancy: DecisionEngine reported {:?} ('{}') whereas IndependentVerifier recomputed {:?} (failed={:?}, pending={:?})",
                engine_decision.outcome,
                engine_decision.reason,
                indep.outcome,
                indep.failed_predicates,
                indep.pending_predicates
            )),
        }
    }
}

/// Separate read-only predicate recomputation engine verifying raw Git commits, receipts, ledgers, and leases.
pub struct IndependentVerifier;

impl IndependentVerifier {
    fn inspect_git_tree(repo_root: &Path, candidate_commit: &str) -> Result<String, String> {
        let rev_out = Command::new("git")
            .args([
                "rev-parse",
                "--verify",
                &format!("{}^{{commit}}", candidate_commit),
            ])
            .current_dir(repo_root)
            .output()
            .map_err(|e| format!("Failed to execute git rev-parse: {}", e))?;
        if !rev_out.status.success() {
            return Err(format!(
                "Candidate commit '{}' not found in Git repository",
                candidate_commit
            ));
        }

        let tree_out = Command::new("git")
            .args(["ls-tree", "-r", "--full-tree", candidate_commit])
            .current_dir(repo_root)
            .output()
            .map_err(|e| format!("Failed to execute git ls-tree: {}", e))?;
        if !tree_out.status.success() || tree_out.stdout.is_empty() {
            return Err(format!(
                "Candidate commit '{}' has unreadable or empty Git tree",
                candidate_commit
            ));
        }

        Ok(hex::encode(Sha256::digest(&tree_out.stdout)))
    }

    fn recompute_raw_receipt_digest(r: &ExecutionReceipt) -> String {
        let mut hasher = Sha256::new();
        for part in [
            r.schema_version.to_string(),
            r.execution_id.clone(),
            r.node_id.clone(),
            r.signer_public_key.clone(),
            r.work_unit_id.clone(),
            r.role.clone(),
            r.sandbox_id.clone(),
            r.command.clone(),
            r.base_commit.clone(),
            r.candidate_commit.clone(),
            r.tree_digest.clone(),
            r.exit_code.to_string(),
            r.stdout_stderr_digest.clone(),
            r.ordering_seq.to_string(),
            r.replay_nonce.clone(),
            r.timestamp.to_string(),
        ] {
            hasher.update(part.as_bytes());
            hasher.update(b"\x1f");
        }
        hex::encode(hasher.finalize())
    }

    fn verify_raw_receipt(
        r: &ExecutionReceipt,
        exp: Option<&ReceiptExpectation>,
        candidate_commit: &str,
        seen_nonces: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        if r.schema_version != 1 {
            return Err(format!(
                "Unsupported receipt schema version {}",
                r.schema_version
            ));
        }
        let recomputed = Self::recompute_raw_receipt_digest(r);
        if recomputed != r.receipt_digest {
            return Err(format!(
                "Receipt '{}' digest mismatch (tampered payload)",
                r.receipt_id
            ));
        }
        if !r.receipt_id.starts_with("RCPT-") || r.receipt_id[5..] != r.receipt_digest[..16] {
            return Err(format!("Malformed receipt_id '{}'", r.receipt_id));
        }
        match verify_signature(
            &r.signer_public_key,
            r.receipt_digest.as_bytes(),
            &r.signature,
        ) {
            Ok(true) => {}
            _ => {
                return Err(format!(
                    "Invalid Ed25519 signature on receipt '{}'",
                    r.receipt_id
                ))
            }
        }
        if !seen_nonces.insert(r.replay_nonce.clone()) {
            return Err(format!(
                "Duplicate replay_nonce '{}' on receipt '{}'",
                r.replay_nonce, r.receipt_id
            ));
        }
        if r.candidate_commit != candidate_commit {
            return Err(format!(
                "Receipt '{}' bound to candidate '{}' (expected '{}')",
                r.receipt_id, r.candidate_commit, candidate_commit
            ));
        }
        if let Some(exp) = exp {
            if r.work_unit_id != exp.work_unit_id
                || r.execution_id != exp.execution_id
                || r.node_id != exp.node_id
            {
                return Err(format!(
                    "Receipt '{}' binding mismatch against expectation",
                    r.receipt_id
                ));
            }
            if let Some(ref td) = exp.expected_tree_digest {
                if &r.tree_digest != td {
                    return Err(format!("Receipt '{}' tree_digest mismatch", r.receipt_id));
                }
            }
            if let Some(ref pk) = exp.expected_signer_pubkey {
                if &r.signer_public_key != pk {
                    return Err(format!("Receipt '{}' unexpected signer", r.receipt_id));
                }
            }
        }
        Ok(())
    }

    /// Recomputes candidate verification predicates cleanly without delegating to `DecisionEngine`.
    pub fn recompute(input: &IndependentVerificationInput<'_>) -> IndependentVerdict {
        let mut failed_predicates = Vec::new();
        let mut pending_predicates = Vec::new();
        let mut checked_receipt_count = 0usize;

        let git_tree_digest = if let Some(root) = input.repo_root {
            match Self::inspect_git_tree(root, input.candidate_commit) {
                Ok(digest) => Some(digest),
                Err(err) => {
                    failed_predicates.push(err);
                    None
                }
            }
        } else {
            None
        };

        if let Some(lease) = input.claim_lease {
            if lease.released {
                failed_predicates.push("ClaimLease has already been released".to_string());
            }
            if !lease.is_active(input.now) {
                failed_predicates.push("ClaimLease is inactive or expired".to_string());
            }
            if let Some(min_fence) = input.expected_fence {
                if lease.fencing_token < min_fence {
                    failed_predicates.push(format!(
                        "Stale ClaimLease fence {} (expected >= {})",
                        lease.fencing_token, min_fence
                    ));
                }
            }
            if let Some(exp) = input.receipt_expectation {
                if lease.owner_node_id != exp.node_id {
                    failed_predicates.push(format!(
                        "ClaimLease owner '{}' != expected node '{}'",
                        lease.owner_node_id, exp.node_id
                    ));
                }
            }
        } else if input.expected_fence.is_some() {
            failed_predicates.push("Expected ClaimLease missing for fenced candidate".to_string());
        }

        if input.proofs.is_empty() {
            pending_predicates.push("No Proofs submitted for candidate".to_string());
        } else {
            for proof in input.proofs {
                if proof.subject == input.candidate_commit && proof.verdict == Verdict::Fail {
                    failed_predicates.push(format!(
                        "Failing proof for {:?} (cmd='{}')",
                        proof.r#type, proof.evidence.command
                    ));
                }
            }
            for req in input.required_proof_types {
                let has_pass = input.proofs.iter().any(|p| {
                    p.subject == input.candidate_commit
                        && p.r#type == *req
                        && p.verdict == Verdict::Pass
                });
                if !has_pass {
                    pending_predicates
                        .push(format!("Missing passing {:?} Proof for candidate", req));
                }
            }
        }

        if let (Some(plan), Some(ledger)) = (input.role_plan, input.role_ledger) {
            if ledger.role_plan_id != plan.id || ledger.role_plan_digest != plan.plan_digest() {
                failed_predicates.push("RoleWorkLedger RolePlan digest mismatch".to_string());
            }
            if ledger.candidate_commit != input.candidate_commit {
                failed_predicates.push("RoleWorkLedger candidate_commit mismatch".to_string());
            }

            let rcpt_map: BTreeMap<&str, &ExecutionReceipt> = input
                .receipts
                .iter()
                .map(|r| (r.receipt_id.as_str(), r))
                .collect();
            let entry_map: BTreeMap<&str, _> = ledger
                .step_entries
                .iter()
                .map(|e| (e.step_id.as_str(), e))
                .collect();
            let mut seen_nonces = BTreeSet::new();
            let mut max_red_seq: Option<u64> = None;
            let mut min_green_seq: Option<u64> = None;

            for step in &plan.steps {
                if step.requirement != StepRequirement::Required {
                    continue;
                }
                if ledger.docs_only && (step.id == "tdd_red" || step.id == "tdd_green") {
                    continue;
                }
                let Some(entry) = entry_map.get(step.id.as_str()).copied() else {
                    if let Some(waiver) = ledger.waivers.iter().find(|w| w.step_id == step.id) {
                        if step.non_waivable
                            || waiver.authorized_by.trim().is_empty()
                            || waiver.reason.trim().is_empty()
                        {
                            failed_predicates
                                .push(format!("Invalid waiver for step '{}'", step.id));
                        }
                    } else {
                        pending_predicates
                            .push(format!("Missing required RolePlan step '{}'", step.id));
                    }
                    continue;
                };

                match step.evidence_class {
                    EvidenceClass::ArtifactRef
                    | EvidenceClass::SemanticProofRef
                    | EvidenceClass::HumanDecisionRef => {
                        if entry.artifact_refs.iter().all(|a| a.trim().is_empty())
                            && entry.receipt_ids.is_empty()
                        {
                            pending_predicates
                                .push(format!("Step '{}' lacks backing artifact ref", step.id));
                        }
                    }
                    EvidenceClass::FailingReceipt
                    | EvidenceClass::PassingReceipt
                    | EvidenceClass::CommandReceipt => {
                        if entry.receipt_ids.is_empty() {
                            pending_predicates
                                .push(format!("Step '{}' has no ExecutionReceipt", step.id));
                            continue;
                        }
                        for rid in &entry.receipt_ids {
                            let Some(rcpt) = rcpt_map.get(rid.as_str()).copied() else {
                                pending_predicates.push(format!(
                                    "Referenced receipt '{}' missing for step '{}'",
                                    rid, step.id
                                ));
                                continue;
                            };
                            checked_receipt_count += 1;
                            if let Err(err) = Self::verify_raw_receipt(
                                rcpt,
                                input.receipt_expectation,
                                input.candidate_commit,
                                &mut seen_nonces,
                            ) {
                                failed_predicates.push(err);
                                continue;
                            }
                            if step.evidence_class == EvidenceClass::FailingReceipt {
                                if rcpt.exit_code == 0 {
                                    failed_predicates.push(format!(
                                        "TDD RED step '{}' receipt '{}' passed unexpectedly",
                                        step.id, rid
                                    ));
                                } else if step.id == "tdd_red" {
                                    max_red_seq =
                                        Some(max_red_seq.map_or(rcpt.ordering_seq, |m| {
                                            m.max(rcpt.ordering_seq)
                                        }));
                                }
                            } else if step.evidence_class == EvidenceClass::PassingReceipt {
                                if rcpt.exit_code != 0 {
                                    failed_predicates.push(format!(
                                        "Step '{}' receipt '{}' failed with exit_code={}",
                                        step.id, rid, rcpt.exit_code
                                    ));
                                } else if step.id == "tdd_green" {
                                    min_green_seq =
                                        Some(min_green_seq.map_or(rcpt.ordering_seq, |m| {
                                            m.min(rcpt.ordering_seq)
                                        }));
                                }
                            }
                        }
                    }
                }
            }

            if let (Some(rseq), Some(gseq)) = (max_red_seq, min_green_seq) {
                if gseq <= rseq {
                    failed_predicates.push(format!(
                        "TDD step ordering violated: green ({}) <= red ({})",
                        gseq, rseq
                    ));
                }
            }
        }

        let outcome = if !failed_predicates.is_empty() {
            DecisionOutcome::Rejected
        } else if !pending_predicates.is_empty() {
            DecisionOutcome::Pending
        } else {
            DecisionOutcome::Confirmed
        };

        IndependentVerdict {
            candidate_commit: input.candidate_commit.to_string(),
            outcome,
            failed_predicates,
            pending_predicates,
            checked_receipt_count,
            git_tree_digest,
        }
    }
}
