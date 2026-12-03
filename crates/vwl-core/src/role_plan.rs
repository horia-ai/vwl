use crate::error::{Result, VwlError};
use crate::identity::{verify_signature, NodeKeypair};
use crate::receipt_verifier::{ReceiptExpectation, ReceiptVerdictKind, ReceiptVerifier};
use crate::supervisor::ExecutionReceipt;
use crate::taxonomy::{Mode, ValidatorRole};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Enforcement requirement level for a step inside a `RolePlan`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StepRequirement {
    NotApplicable,
    Waived,
    Optional,
    Required,
}

impl StepRequirement {
    fn strictness_rank(self) -> u8 {
        match self {
            Self::NotApplicable => 0,
            Self::Waived => 1,
            Self::Optional => 2,
            Self::Required => 3,
        }
    }
}

/// Kind of evidence accepted to satisfy a `RoleStep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EvidenceClass {
    CommandReceipt,
    FailingReceipt,
    PassingReceipt,
    ArtifactRef,
    SemanticProofRef,
    HumanDecisionRef,
}

/// Single step in an executable `RolePlan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleStep {
    pub id: String,
    pub title: String,
    pub requirement: StepRequirement,
    pub evidence_class: EvidenceClass,
    #[serde(default)]
    pub non_waivable: bool,
}

/// Monotonic downstream extension layer over a base `RolePlan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolePlanExtension {
    pub extension_id: String,
    #[serde(default)]
    pub added_steps: Vec<RoleStep>,
    #[serde(default)]
    pub tighten_steps: Vec<(String, StepRequirement)>,
}

/// Formal, machine-checked RolePlan governing one Node Mode / Specialist Role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RolePlan {
    pub id: String,
    pub version: String,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validator_role: Option<ValidatorRole>,
    pub steps: Vec<RoleStep>,
}

fn req_step(id: &str, title: &str, evidence_class: EvidenceClass, non_waivable: bool) -> RoleStep {
    RoleStep {
        id: id.to_string(),
        title: title.to_string(),
        requirement: StepRequirement::Required,
        evidence_class,
        non_waivable,
    }
}

fn opt_step(id: &str, title: &str, evidence_class: EvidenceClass) -> RoleStep {
    RoleStep {
        id: id.to_string(),
        title: title.to_string(),
        requirement: StepRequirement::Optional,
        evidence_class,
        non_waivable: false,
    }
}

impl RolePlan {
    /// Returns all 8 immutable v1 base RolePlans shipped by VWL.
    pub fn base_plans() -> Vec<Self> {
        vec![
            Self {
                id: "vwl.triage/v1".to_string(),
                version: "1.0.0".to_string(),
                mode: Mode::Validator,
                validator_role: Some(ValidatorRole::Triage),
                steps: vec![
                    req_step(
                        "intake_repro_check",
                        "Assess issue clarity and reproducer evidence",
                        EvidenceClass::ArtifactRef,
                        false,
                    ),
                    req_step(
                        "queue_route_proof",
                        "Emit IssueIntakeProof and route to SpecQueue or HumanQueue",
                        EvidenceClass::ArtifactRef,
                        true,
                    ),
                ],
            },
            Self {
                id: "vwl.spec/v1".to_string(),
                version: "1.0.0".to_string(),
                mode: Mode::SpecWriter,
                validator_role: None,
                steps: vec![
                    req_step(
                        "spec_draft_validation",
                        "Draft falsifiable Task specification and bounded WorkUnits",
                        EvidenceClass::ArtifactRef,
                        true,
                    ),
                    req_step(
                        "skeptic_self_review",
                        "Run TaskSkeptic ambiguity and subjectivity gate",
                        EvidenceClass::SemanticProofRef,
                        true,
                    ),
                ],
            },
            Self {
                id: "vwl.developer/v1".to_string(),
                version: "1.0.0".to_string(),
                mode: Mode::Developer,
                validator_role: None,
                steps: vec![
                    req_step(
                        "tdd_red",
                        "Capture failing RED test receipt (waived only for docs_only)",
                        EvidenceClass::FailingReceipt,
                        false,
                    ),
                    req_step(
                        "tdd_green",
                        "Capture passing GREEN test receipt ordered after RED",
                        EvidenceClass::PassingReceipt,
                        false,
                    ),
                    req_step(
                        "refactor_precommit",
                        "Pass all static precommit/lint/fmt/test gates cleanly",
                        EvidenceClass::PassingReceipt,
                        false,
                    ),
                ],
            },
            Self {
                id: "vwl.validator_review/v1".to_string(),
                version: "1.0.0".to_string(),
                mode: Mode::Validator,
                validator_role: None,
                steps: vec![
                    req_step(
                        "static_gates",
                        "Execute deterministic verification gates in read-only isolation",
                        EvidenceClass::PassingReceipt,
                        true,
                    ),
                    opt_step(
                        "mutation_check",
                        "Execute mutation harness on changed modules",
                        EvidenceClass::PassingReceipt,
                    ),
                    req_step(
                        "semantic_proof",
                        "Emit grounded SemanticProof verifying behavioral requirements",
                        EvidenceClass::SemanticProofRef,
                        true,
                    ),
                ],
            },
            Self {
                id: "vwl.challenger/v1".to_string(),
                version: "1.0.0".to_string(),
                mode: Mode::Validator,
                validator_role: Some(ValidatorRole::Challenger),
                steps: vec![
                    req_step(
                        "adversarial_probe",
                        "Execute blind adversarial edge-case and regression probes",
                        EvidenceClass::ArtifactRef,
                        true,
                    ),
                    req_step(
                        "challenger_verdict",
                        "Record Challenger verdict or concrete reproducer defect",
                        EvidenceClass::SemanticProofRef,
                        true,
                    ),
                ],
            },
            Self {
                id: "vwl.regression/v1".to_string(),
                version: "1.0.0".to_string(),
                mode: Mode::Validator,
                validator_role: Some(ValidatorRole::Regression),
                steps: vec![req_step(
                    "regression_scan",
                    "Run repository-wide regression and dependency impact checks",
                    EvidenceClass::PassingReceipt,
                    true,
                )],
            },
            Self {
                id: "vwl.integration/v1".to_string(),
                version: "1.0.0".to_string(),
                mode: Mode::Validator,
                validator_role: Some(ValidatorRole::Integration),
                steps: vec![req_step(
                    "integration_gates",
                    "Execute multi-component and held-out integration verification suites",
                    EvidenceClass::PassingReceipt,
                    true,
                )],
            },
            Self {
                id: "vwl.security/v1".to_string(),
                version: "1.0.0".to_string(),
                mode: Mode::Validator,
                validator_role: Some(ValidatorRole::Security),
                steps: vec![req_step(
                    "secret_and_policy_scan",
                    "Verify zero leaked secrets, PDK containment, and sandbox policy",
                    EvidenceClass::PassingReceipt,
                    true,
                )],
            },
        ]
    }

    /// Resolves any canonical `vwl.<role>/v1`, `vwl.<role>/base@v1`, or `<role>/default` identifier.
    pub fn base_by_id(id: &str) -> Option<Self> {
        let normalized = match id.trim() {
            "vwl.triage/base@v1" => "vwl.triage/v1",
            "vwl.spec/base@v1" | "spec/default" => "vwl.spec/v1",
            "vwl.developer/base@v1" | "developer/default" => "vwl.developer/v1",
            "vwl.validator/base@v1" | "validator/default" => "vwl.validator_review/v1",
            other => other,
        };
        Self::base_plans().into_iter().find(|p| p.id == normalized)
    }

    /// Canonical SHA-256 hex digest of this RolePlan.
    pub fn plan_digest(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        hex::encode(Sha256::digest(&bytes))
    }

    /// Applies a downstream extension monotonically (add/tighten only; weakening fails closed).
    pub fn extend_strict(&self, ext: &RolePlanExtension) -> Result<Self> {
        let mut next = self.clone();

        for (step_id, new_req) in &ext.tighten_steps {
            let Some(step) = next.steps.iter_mut().find(|s| &s.id == step_id) else {
                return Err(VwlError::InvalidTask(format!(
                    "Extension '{}' references unknown RolePlan step '{}'",
                    ext.extension_id, step_id
                )));
            };
            if new_req.strictness_rank() < step.requirement.strictness_rank() {
                return Err(VwlError::VerificationFailed(format!(
                    "Non-monotonic RolePlan weakening rejected in '{}': step '{}' cannot change {:?} -> {:?}",
                    ext.extension_id, step_id, step.requirement, new_req
                )));
            }
            step.requirement = *new_req;
        }

        for added in &ext.added_steps {
            if next.steps.iter().any(|s| s.id == added.id) {
                return Err(VwlError::InvalidTask(format!(
                    "Extension '{}' attempted duplicate step '{}'",
                    ext.extension_id, added.id
                )));
            }
            next.steps.push(added.clone());
        }

        Ok(next)
    }
}

/// Recorded evidence bindings satisfying a single step inside a `RoleWorkLedger`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleStepEntry {
    pub step_id: String,
    #[serde(default)]
    pub receipt_ids: Vec<String>,
    #[serde(default)]
    pub artifact_refs: Vec<String>,
}

/// Explicit documented waiver authorizing omission of a waivable `RoleStep`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaiverRecord {
    pub step_id: String,
    pub authorized_by: String,
    pub reason: String,
    pub recorded_at: u64,
}

/// Execution-bound RoleWorkLedger mapping RolePlan steps to authentic receipts/artifacts/waivers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleWorkLedger {
    pub ledger_id: String,
    pub execution_id: String,
    pub work_unit_id: String,
    pub candidate_commit: String,
    pub role_plan_id: String,
    pub role_plan_digest: String,
    #[serde(default)]
    pub docs_only: bool,
    #[serde(default)]
    pub step_entries: Vec<RoleStepEntry>,
    #[serde(default)]
    pub waivers: Vec<WaiverRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<u64>,
}

/// Persistent hot/cold store for `RoleWorkLedger` records under `.vwl/ledger/`.
pub struct RoleWorkLedgerStore {
    active_dir: PathBuf,
    archive_dir: PathBuf,
}

impl RoleWorkLedgerStore {
    pub fn new(repo_root: &Path) -> Self {
        let ledger = repo_root.join(".vwl").join("ledger");
        Self {
            active_dir: ledger.join("role_ledgers"),
            archive_dir: ledger.join("archive").join("role_ledgers"),
        }
    }

    pub fn save_active(&self, ledger: &RoleWorkLedger) -> Result<()> {
        fs::create_dir_all(&self.active_dir)?;
        let path = self.active_dir.join(format!("{}.yaml", ledger.ledger_id));
        let yaml = serde_yaml::to_string(ledger)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    fn read_dir_ledgers(dir: &Path) -> Result<Vec<RoleWorkLedger>> {
        let mut items = Vec::new();
        if dir.exists() {
            for entry in fs::read_dir(dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let ledger: RoleWorkLedger = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    items.push(ledger);
                }
            }
        }
        items.sort_by(|a, b| a.ledger_id.cmp(&b.ledger_id));
        Ok(items)
    }

    pub fn list_active(&self) -> Result<Vec<RoleWorkLedger>> {
        Self::read_dir_ledgers(&self.active_dir)
    }

    pub fn list_archived(&self) -> Result<Vec<RoleWorkLedger>> {
        Self::read_dir_ledgers(&self.archive_dir)
    }

    /// Compacts a finalized `RoleWorkLedger` from hot storage into cold `.vwl/ledger/archive/role_ledgers/`.
    pub fn archive_ledger(&self, ledger_id: &str, archived_at: u64) -> Result<RoleWorkLedger> {
        let active_path = self.active_dir.join(format!("{}.yaml", ledger_id));
        if !active_path.exists() {
            return Err(VwlError::LedgerError(format!(
                "Active RoleWorkLedger '{}' not found for archival",
                ledger_id
            )));
        }
        let raw = fs::read_to_string(&active_path)?;
        let mut ledger: RoleWorkLedger =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        ledger.archived_at = Some(archived_at);

        fs::create_dir_all(&self.archive_dir)?;
        let archive_path = self.archive_dir.join(format!("{}.yaml", ledger_id));
        let yaml = serde_yaml::to_string(&ledger)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(archive_path, yaml)?;
        fs::remove_file(active_path)?;
        Ok(ledger)
    }
}

/// Deterministic verification report returned by `LedgerVerifier::verify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerVerificationReport {
    pub valid: bool,
    pub integrity_failure: bool,
    pub result_failure: bool,
    pub missing_steps: Vec<String>,
    pub reasons: Vec<String>,
}

/// Deterministic verifier enforcing RolePlan completeness, step ordering, waivers, and receipt integrity.
pub struct LedgerVerifier;

impl LedgerVerifier {
    pub fn verify(
        plan: &RolePlan,
        ledger: &RoleWorkLedger,
        receipts: &[ExecutionReceipt],
        expectation: &ReceiptExpectation,
        now: u64,
    ) -> LedgerVerificationReport {
        let mut integrity_failure = false;
        let mut result_failure = false;
        let mut missing_steps = Vec::new();
        let mut reasons = Vec::new();

        if ledger.role_plan_id != plan.id || ledger.role_plan_digest != plan.plan_digest() {
            reasons.push(format!(
                "RoleWorkLedger plan mismatch (ledger '{}'@'{}', expected '{}'@'{}')",
                ledger.role_plan_id,
                ledger.role_plan_digest,
                plan.id,
                plan.plan_digest()
            ));
        }

        if ledger.work_unit_id != expectation.work_unit_id
            || ledger.execution_id != expectation.execution_id
            || ledger.candidate_commit != expectation.expected_candidate_commit
        {
            reasons
                .push("RoleWorkLedger execution/work_unit/candidate binding mismatch".to_string());
        }

        let rcpt_by_id: BTreeMap<&str, &ExecutionReceipt> = receipts
            .iter()
            .map(|r| (r.receipt_id.as_str(), r))
            .collect();
        let entries_by_step: BTreeMap<&str, &RoleStepEntry> = ledger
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

            let entry = entries_by_step.get(step.id.as_str()).copied();
            if entry.is_none() {
                if let Some(waiver) = ledger.waivers.iter().find(|w| w.step_id == step.id) {
                    if step.non_waivable {
                        missing_steps.push(step.id.clone());
                        reasons.push(format!("Step '{}' is non-waivable", step.id));
                    } else if waiver.authorized_by.trim().is_empty()
                        || waiver.reason.trim().is_empty()
                    {
                        missing_steps.push(step.id.clone());
                        reasons.push(format!(
                            "Waiver for step '{}' requires non-empty authorized_by and reason",
                            step.id
                        ));
                    }
                } else {
                    missing_steps.push(step.id.clone());
                    reasons.push(format!("Missing required RolePlan step '{}'", step.id));
                }
                continue;
            }

            let entry = entry.unwrap();
            match step.evidence_class {
                EvidenceClass::ArtifactRef
                | EvidenceClass::SemanticProofRef
                | EvidenceClass::HumanDecisionRef => {
                    let has_artifact = entry.artifact_refs.iter().any(|a| !a.trim().is_empty());
                    if !has_artifact && entry.receipt_ids.is_empty() {
                        missing_steps.push(step.id.clone());
                        reasons.push(format!(
                            "Step '{}' lacks backing artifact/proof ref",
                            step.id
                        ));
                    }
                }
                EvidenceClass::FailingReceipt
                | EvidenceClass::PassingReceipt
                | EvidenceClass::CommandReceipt => {
                    if entry.receipt_ids.is_empty() {
                        missing_steps.push(step.id.clone());
                        reasons.push(format!(
                            "Step '{}' lacks ExecutionReceipt reference",
                            step.id
                        ));
                        continue;
                    }
                    for rid in &entry.receipt_ids {
                        let rcpt = rcpt_by_id.get(rid.as_str()).copied();
                        let res = ReceiptVerifier::verify_one(rcpt, expectation, &seen_nonces, now);
                        if let Some(r) = rcpt {
                            if res.verdict != ReceiptVerdictKind::IntegrityFailure {
                                seen_nonces.insert(r.replay_nonce.clone());
                            }
                        }
                        match res.verdict {
                            ReceiptVerdictKind::IntegrityFailure => {
                                integrity_failure = true;
                                reasons.push(format!(
                                    "Step '{}' integrity failure on receipt '{}': {}",
                                    step.id,
                                    rid,
                                    res.reasons.join("; ")
                                ));
                            }
                            ReceiptVerdictKind::EvidenceFailure => {
                                reasons.push(format!(
                                    "Step '{}' evidence failure on receipt '{}': {}",
                                    step.id,
                                    rid,
                                    res.reasons.join("; ")
                                ));
                            }
                            ReceiptVerdictKind::ResultFailure => {
                                if step.evidence_class == EvidenceClass::PassingReceipt {
                                    result_failure = true;
                                    reasons.push(format!(
                                        "Step '{}' requires passing receipt, got ResultFailure on '{}'",
                                        step.id, rid
                                    ));
                                } else if step.id == "tdd_red" {
                                    if let Some(r) = rcpt {
                                        max_red_seq = Some(
                                            max_red_seq
                                                .map_or(r.ordering_seq, |m| m.max(r.ordering_seq)),
                                        );
                                    }
                                }
                            }
                            ReceiptVerdictKind::Valid => {
                                if step.evidence_class == EvidenceClass::FailingReceipt {
                                    reasons.push(format!(
                                        "Step '{}' (TDD RED) requires failing receipt, got passing receipt '{}'",
                                        step.id, rid
                                    ));
                                } else if step.id == "tdd_green" {
                                    if let Some(r) = rcpt {
                                        min_green_seq = Some(
                                            min_green_seq
                                                .map_or(r.ordering_seq, |m| m.min(r.ordering_seq)),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if let (Some(red_seq), Some(green_seq)) = (max_red_seq, min_green_seq) {
            if green_seq <= red_seq {
                reasons.push(format!(
                    "TDD ordering violation: tdd_green ordering_seq ({}) must be strictly after tdd_red ({})",
                    green_seq, red_seq
                ));
            }
        }

        let valid =
            !integrity_failure && !result_failure && missing_steps.is_empty() && reasons.is_empty();
        LedgerVerificationReport {
            valid,
            integrity_failure,
            result_failure,
            missing_steps,
            reasons,
        }
    }
}

/// Versioned, Ed25519-signed immutable base policy package (`spec/default`, `developer/default`, `validator/default`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedBasePolicyPackage {
    pub package_id: String,
    pub version: String,
    pub role_plan: RolePlan,
    pub resolved_digest: String,
    pub issuer_pubkey_hex: String,
    pub signature: String,
}

impl SignedBasePolicyPackage {
    pub fn compute_resolved_digest(&self) -> String {
        let payload = format!(
            "{}:{}:{}",
            self.package_id,
            self.version,
            self.role_plan.plan_digest()
        );
        format!("sha256:{}", hex::encode(Sha256::digest(payload.as_bytes())))
    }

    pub fn sign(
        package_id: impl Into<String>,
        role_plan: RolePlan,
        issuer: &NodeKeypair,
    ) -> Result<Self> {
        let package_id = package_id.into();
        let version = role_plan.version.clone();
        let mut pkg = Self {
            package_id,
            version,
            role_plan,
            resolved_digest: String::new(),
            issuer_pubkey_hex: issuer.public_key_hex(),
            signature: String::new(),
        };
        pkg.resolved_digest = pkg.compute_resolved_digest();
        pkg.signature = issuer.sign_message(pkg.resolved_digest.as_bytes());
        Ok(pkg)
    }

    pub fn verify(&self) -> Result<bool> {
        if self.compute_resolved_digest() != self.resolved_digest {
            return Ok(false);
        }
        verify_signature(
            &self.issuer_pubkey_hex,
            self.resolved_digest.as_bytes(),
            &self.signature,
        )
    }
}

/// Project-level RolePlan customization request (monotonically extending a signed base package).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPolicyExtensionConfig {
    pub project_id: String,
    pub base_package_id: String,
    #[serde(default)]
    pub added_gates: Vec<String>,
    #[serde(default)]
    pub added_skills: Vec<String>,
    #[serde(default)]
    pub require_challenger: bool,
    #[serde(default)]
    pub remove_steps: Vec<String>,
    #[serde(default)]
    pub weaken_steps: Vec<(String, StepRequirement)>,
    #[serde(default)]
    pub shadow_step_overrides: Vec<String>,
}

/// Registry shipping signed default packages and applying monotonic Project extensions (M0-EXT-001).
pub struct PolicyPackageRegistry;

impl PolicyPackageRegistry {
    pub fn ship_signed_base_packages(issuer: &NodeKeypair) -> Result<Vec<SignedBasePolicyPackage>> {
        let mut out = Vec::with_capacity(3);
        for pkg_id in ["spec/default", "developer/default", "validator/default"] {
            let base = RolePlan::base_by_id(pkg_id).ok_or_else(|| {
                VwlError::InvalidTask(format!("Missing canonical base RolePlan '{}'", pkg_id))
            })?;
            out.push(SignedBasePolicyPackage::sign(pkg_id, base, issuer)?);
        }
        Ok(out)
    }

    pub fn apply_project_extension(
        base_pkg: &SignedBasePolicyPackage,
        cfg: &ProjectPolicyExtensionConfig,
    ) -> Result<RolePlan> {
        if !base_pkg.verify()? {
            return Err(VwlError::VerificationFailed(format!(
                "Invalid signature or digest on base policy package '{}'",
                base_pkg.package_id
            )));
        }
        if cfg.base_package_id != base_pkg.package_id
            && cfg.base_package_id != base_pkg.role_plan.id
        {
            return Err(VwlError::InvalidTask(format!(
                "Extension targets '{}' which does not match base package '{}'",
                cfg.base_package_id, base_pkg.package_id
            )));
        }

        for rm in &cfg.remove_steps {
            if base_pkg.role_plan.steps.iter().any(|s| &s.id == rm) {
                return Err(VwlError::VerificationFailed(format!(
                    "POLICY_WEAKENING_REJECTED: Project '{}' attempted to remove mandatory base step '{}'",
                    cfg.project_id, rm
                )));
            }
        }
        for sh in &cfg.shadow_step_overrides {
            if base_pkg.role_plan.steps.iter().any(|s| &s.id == sh) {
                return Err(VwlError::VerificationFailed(format!(
                    "POLICY_SHADOW_REJECTED: Project '{}' attempted to shadow base step '{}'",
                    cfg.project_id, sh
                )));
            }
        }

        let mut added_steps = Vec::new();
        for gate in &cfg.added_gates {
            added_steps.push(RoleStep {
                id: format!("gate:{}", gate),
                title: format!("Project required gate '{}'", gate),
                requirement: StepRequirement::Required,
                evidence_class: EvidenceClass::PassingReceipt,
                non_waivable: true,
            });
        }
        for skill in &cfg.added_skills {
            added_steps.push(RoleStep {
                id: format!("skill:{}", skill),
                title: format!("Project required skill '{}'", skill),
                requirement: StepRequirement::Required,
                evidence_class: EvidenceClass::ArtifactRef,
                non_waivable: false,
            });
        }
        if cfg.require_challenger {
            added_steps.push(RoleStep {
                id: "challenger_required".to_string(),
                title: "Require isolated Challenger review pass".to_string(),
                requirement: StepRequirement::Required,
                evidence_class: EvidenceClass::SemanticProofRef,
                non_waivable: true,
            });
        }

        base_pkg.role_plan.extend_strict(&RolePlanExtension {
            extension_id: format!("ext:{}", cfg.project_id),
            added_steps,
            tighten_steps: cfg.weaken_steps.clone(),
        })
    }
}
