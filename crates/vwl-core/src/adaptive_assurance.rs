//! Adaptive assurance (M0-ADAPT-001, issue #424; spec §598.1, §598.2; Eval E3).
//!
//! Every admitted work item resolves an [`AssuranceClass`]
//! (`LOW|MEDIUM|HIGH|CRITICAL`). A **deterministic minimum-risk floor** is computed
//! from observable facts *before* semantic routing; semantic Triage/Spec/Validator
//! reasoning may **raise** the class, never lower the floor.
//!
//! Risk/assurance obligations propagate through **causal ancestry**: decomposing a
//! HIGH parent into small children cannot launder inherited obligations unless an
//! inherited [`VerificationPlan`] explicitly proves the stronger obligation is
//! satisfied elsewhere (see [`factory::ObligationDischarge`]). **Downstream policy
//! weakening is rejected.**
//!
//! Class drives extra planning, semantic validation, challenger count,
//! provider/model diversity, composition depth, and human escalation; it **never**
//! changes Claim/fence semantics.
//!
//! **Evidence reuse (cache)** is allowed only when a deterministic applicability
//! predicate succeeds: same relevant digests, same-or-stronger
//! [`ProtocolProfile`]/[`RolePlan`], no changed dependency in impact closure, valid
//! Candidate/base binding, freshness, no superseding Regression/Outcome, tool
//! identity unchanged; **a semantic PASS is NEVER copied because a cache key
//! matches**; uncertain applicability => rerun/escalate.
//!
//! M0 scope ceiling: no whole-program analysis, no learned scheduling; the
//! planner/evaluator is never authority.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{Result, VwlError};
pub use crate::factory::ObligationDischarge;
use crate::factory::VerificationPlan;
use crate::proof::{Verdict, VerificationPlane};
use crate::protocol_profile::{ActivationState, ProtocolProfile};
use crate::role_plan::{RolePlan, StepRequirement};

// `ObligationDischarge` is re-exported above.

/// Spec sections this module implements.
pub const SPEC_SECTIONS: &str = "§598.1, §598.2";
/// Eval harness this module feeds.
pub const EVAL_E3: &str = "E3";

// --- Candidate size/coupling thresholds (M0 ceiling: not whole-program analysis) ---
pub const CANDIDATE_LARGE_FILE_THRESHOLD: usize = 20;
pub const CANDIDATE_LARGE_LINE_THRESHOLD: usize = 500;
pub const CANDIDATE_COUPLED_COMPONENT_THRESHOLD: usize = 3;
pub const CANDIDATE_FANOUT_THRESHOLD: usize = 8;

// ===========================================================================
// AssuranceClass
// ===========================================================================

/// Adaptive assurance level. Ordered: `LOW < MEDIUM < HIGH < CRITICAL`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AssuranceClass {
    #[default]
    Low,
    Medium,
    High,
    Critical,
}

impl AssuranceClass {
    pub const ALL: [AssuranceClass; 4] = [
        AssuranceClass::Low,
        AssuranceClass::Medium,
        AssuranceClass::High,
        AssuranceClass::Critical,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "LOW",
            Self::Medium => "MEDIUM",
            Self::High => "HIGH",
            Self::Critical => "CRITICAL",
        }
    }

    /// Numeric rank, `LOW=0 .. CRITICAL=3`.
    pub fn rank(self) -> u8 {
        match self {
            Self::Low => 0,
            Self::Medium => 1,
            Self::High => 2,
            Self::Critical => 3,
        }
    }

    pub fn is_at_least(self, other: AssuranceClass) -> bool {
        self >= other
    }

    pub fn max_class(a: AssuranceClass, b: AssuranceClass) -> AssuranceClass {
        a.max(b)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "LOW" => Ok(Self::Low),
            "MEDIUM" => Ok(Self::Medium),
            "HIGH" => Ok(Self::High),
            "CRITICAL" => Ok(Self::Critical),
            other => Err(VwlError::InvalidTask(format!(
                "unknown AssuranceClass '{other}' (expected LOW|MEDIUM|HIGH|CRITICAL)"
            ))),
        }
    }
}

impl fmt::Display for AssuranceClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ===========================================================================
// ChangeSurface
// ===========================================================================

/// Observable classification of what part of the system a change touches.
///
/// `Unknown` fails closed. Empty/unspecified surface sets must be reported as
/// `Unknown` (or `change_surface_known = false`); unknown `ChangeSurface`
/// triggers a minimum-risk floor raise.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ChangeSurface {
    /// No listed trigger surface.
    Ordinary,
    /// Schema / database migration.
    SchemaMigration,
    /// Auth / security boundary.
    AuthSecurityBoundary,
    /// Public API / protocol contract.
    PublicApiContract,
    /// High-fan-out shared interface.
    HighFanoutSharedInterface,
    /// Cross-component write surface.
    CrossComponentWriteSurface,
    /// Production / infrastructure control.
    ProductionInfraControl,
    /// Irreversible external effect.
    IrreversibleExternalEffect,
    /// ChangeSurface cannot be determined.
    Unknown,
}

impl ChangeSurface {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ordinary => "ORDINARY",
            Self::SchemaMigration => "SCHEMA_MIGRATION",
            Self::AuthSecurityBoundary => "AUTH_SECURITY_BOUNDARY",
            Self::PublicApiContract => "PUBLIC_API_CONTRACT",
            Self::HighFanoutSharedInterface => "HIGH_FANOUT_SHARED_INTERFACE",
            Self::CrossComponentWriteSurface => "CROSS_COMPONENT_WRITE_SURFACE",
            Self::ProductionInfraControl => "PRODUCTION_INFRA_CONTROL",
            Self::IrreversibleExternalEffect => "IRREVERSIBLE_EXTERNAL_EFFECT",
            Self::Unknown => "UNKNOWN",
        }
    }
}

// ===========================================================================
// CandidateProfile (large / coupled Candidate over threshold)
// ===========================================================================

/// Size/coupling measure of a Candidate. Unknown size is not treated as "over
/// threshold" here (that is a separate unknown-ChangeSurface concern), but it is
/// reported honestly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateProfile {
    /// Whether size/coupling could be measured.
    pub known: bool,
    pub changed_files: usize,
    pub changed_lines: usize,
    pub components_touched: usize,
    /// Max fan-out of a touched shared interface.
    pub max_fanout: usize,
}

impl Default for CandidateProfile {
    fn default() -> Self {
        Self::small_known()
    }
}

impl CandidateProfile {
    pub fn small_known() -> Self {
        Self {
            known: true,
            changed_files: 1,
            changed_lines: 1,
            components_touched: 1,
            max_fanout: 1,
        }
    }

    pub fn unknown() -> Self {
        Self {
            known: false,
            changed_files: 0,
            changed_lines: 0,
            components_touched: 0,
            max_fanout: 0,
        }
    }

    /// Large or coupled Candidate over deterministic thresholds.
    pub fn is_large_or_coupled_over_threshold(&self) -> bool {
        self.known
            && (self.changed_files >= CANDIDATE_LARGE_FILE_THRESHOLD
                || self.changed_lines >= CANDIDATE_LARGE_LINE_THRESHOLD
                || self.components_touched >= CANDIDATE_COUPLED_COMPONENT_THRESHOLD
                || self.max_fanout >= CANDIDATE_FANOUT_THRESHOLD)
    }
}

// ===========================================================================
// FloorTrigger + MinimumFloor
// ===========================================================================

/// Observable fact that raises the deterministic minimum-risk floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FloorTrigger {
    /// Schema / database migration.
    SchemaOrDbMigration,
    /// Auth / security boundary.
    AuthSecurityBoundary,
    /// Public API / protocol contract.
    PublicApiOrProtocolContract,
    /// High-fan-out shared interface.
    HighFanoutSharedInterface,
    /// Cross-component write surface.
    CrossComponentWriteSurface,
    /// Production / infrastructure control.
    ProductionOrInfraControl,
    /// Irreversible external effect.
    IrreversibleExternalEffect,
    /// Unknown ChangeSurface (fail closed).
    UnknownChangeSurface,
    /// Large / coupled Candidate over threshold.
    LargeOrCoupledCandidateOverThreshold,
    /// Developer self-spec of policy-sensitive work.
    DeveloperSelfSpecOfPolicySensitiveWork,
}

impl FloorTrigger {
    pub const ALL: [FloorTrigger; 10] = [
        FloorTrigger::SchemaOrDbMigration,
        FloorTrigger::AuthSecurityBoundary,
        FloorTrigger::PublicApiOrProtocolContract,
        FloorTrigger::HighFanoutSharedInterface,
        FloorTrigger::CrossComponentWriteSurface,
        FloorTrigger::ProductionOrInfraControl,
        FloorTrigger::IrreversibleExternalEffect,
        FloorTrigger::UnknownChangeSurface,
        FloorTrigger::LargeOrCoupledCandidateOverThreshold,
        FloorTrigger::DeveloperSelfSpecOfPolicySensitiveWork,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SchemaOrDbMigration => "SCHEMA_OR_DB_MIGRATION",
            Self::AuthSecurityBoundary => "AUTH_SECURITY_BOUNDARY",
            Self::PublicApiOrProtocolContract => "PUBLIC_API_OR_PROTOCOL_CONTRACT",
            Self::HighFanoutSharedInterface => "HIGH_FANOUT_SHARED_INTERFACE",
            Self::CrossComponentWriteSurface => "CROSS_COMPONENT_WRITE_SURFACE",
            Self::ProductionOrInfraControl => "PRODUCTION_OR_INFRA_CONTROL",
            Self::IrreversibleExternalEffect => "IRREVERSIBLE_EXTERNAL_EFFECT",
            Self::UnknownChangeSurface => "UNKNOWN_CHANGE_SURFACE",
            Self::LargeOrCoupledCandidateOverThreshold => {
                "LARGE_OR_COUPLED_CANDIDATE_OVER_THRESHOLD"
            }
            Self::DeveloperSelfSpecOfPolicySensitiveWork => {
                "DEVELOPER_SELF_SPEC_OF_POLICY_SENSITIVE_WORK"
            }
        }
    }

    /// Deterministic minimum class this trigger imposes. Production/infra control
    /// and irreversible external effects impose `CRITICAL`; other triggers impose
    /// at least `HIGH`. Unknown ChangeSurface fails closed.
    pub fn minimum_class(self) -> AssuranceClass {
        match self {
            Self::ProductionOrInfraControl | Self::IrreversibleExternalEffect => {
                AssuranceClass::Critical
            }
            _ => AssuranceClass::High,
        }
    }
}

/// Deterministic minimum-risk floor computed before semantic routing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinimumFloor {
    pub class: AssuranceClass,
    pub triggers: Vec<FloorTrigger>,
}

impl MinimumFloor {
    pub fn is_triggered(&self) -> bool {
        !self.triggers.is_empty()
    }
}

// ===========================================================================
// AssuranceFloorInputs (observable facts BEFORE semantic routing)
// ===========================================================================

/// Observable facts fed into [`compute_minimum_floor`]. Nothing here is semantic
/// model reasoning; these are concrete, checkable facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssuranceFloorInputs {
    /// Known change surfaces. `ChangeSurface::Unknown` or `change_surface_known=false`
    /// fails closed.
    #[serde(default)]
    pub change_surfaces: Vec<ChangeSurface>,
    /// Whether the ChangeSurface could be determined at all.
    #[serde(default = "default_true")]
    pub change_surface_known: bool,
    #[serde(default)]
    pub schema_or_db_migration: bool,
    #[serde(default)]
    pub auth_security_boundary: bool,
    #[serde(default)]
    pub public_api_or_protocol_contract: bool,
    #[serde(default)]
    pub high_fanout_shared_interface: bool,
    #[serde(default)]
    pub cross_component_write_surface: bool,
    #[serde(default)]
    pub production_or_infra_control: bool,
    #[serde(default)]
    pub irreversible_external_effect: bool,
    /// Size/coupling measure of the Candidate.
    #[serde(default)]
    pub candidate: CandidateProfile,
    /// Developer self-spec of policy-sensitive work.
    #[serde(default)]
    pub developer_self_spec_policy_sensitive: bool,
}

fn default_true() -> bool {
    true
}

impl Default for AssuranceFloorInputs {
    fn default() -> Self {
        Self {
            change_surfaces: vec![ChangeSurface::Ordinary],
            change_surface_known: true,
            schema_or_db_migration: false,
            auth_security_boundary: false,
            public_api_or_protocol_contract: false,
            high_fanout_shared_interface: false,
            cross_component_write_surface: false,
            production_or_infra_control: false,
            irreversible_external_effect: false,
            candidate: CandidateProfile::small_known(),
            developer_self_spec_policy_sensitive: false,
        }
    }
}

/// Compute the deterministic minimum-risk floor from observable facts.
pub fn compute_minimum_floor(inputs: &AssuranceFloorInputs) -> MinimumFloor {
    let mut triggers: Vec<FloorTrigger> = Vec::new();

    let push = |t: FloorTrigger, acc: &mut Vec<FloorTrigger>| {
        if !acc.contains(&t) {
            acc.push(t);
        }
    };

    // Surface-derived triggers.
    for surface in &inputs.change_surfaces {
        match surface {
            ChangeSurface::Ordinary => {}
            ChangeSurface::SchemaMigration => {
                push(FloorTrigger::SchemaOrDbMigration, &mut triggers)
            }
            ChangeSurface::AuthSecurityBoundary => {
                push(FloorTrigger::AuthSecurityBoundary, &mut triggers)
            }
            ChangeSurface::PublicApiContract => {
                push(FloorTrigger::PublicApiOrProtocolContract, &mut triggers)
            }
            ChangeSurface::HighFanoutSharedInterface => {
                push(FloorTrigger::HighFanoutSharedInterface, &mut triggers)
            }
            ChangeSurface::CrossComponentWriteSurface => {
                push(FloorTrigger::CrossComponentWriteSurface, &mut triggers)
            }
            ChangeSurface::ProductionInfraControl => {
                push(FloorTrigger::ProductionOrInfraControl, &mut triggers)
            }
            ChangeSurface::IrreversibleExternalEffect => {
                push(FloorTrigger::IrreversibleExternalEffect, &mut triggers)
            }
            ChangeSurface::Unknown => push(FloorTrigger::UnknownChangeSurface, &mut triggers),
        }
    }

    // Explicit boolean facts.
    if inputs.schema_or_db_migration {
        push(FloorTrigger::SchemaOrDbMigration, &mut triggers);
    }
    if inputs.auth_security_boundary {
        push(FloorTrigger::AuthSecurityBoundary, &mut triggers);
    }
    if inputs.public_api_or_protocol_contract {
        push(FloorTrigger::PublicApiOrProtocolContract, &mut triggers);
    }
    if inputs.high_fanout_shared_interface {
        push(FloorTrigger::HighFanoutSharedInterface, &mut triggers);
    }
    if inputs.cross_component_write_surface {
        push(FloorTrigger::CrossComponentWriteSurface, &mut triggers);
    }
    if inputs.production_or_infra_control {
        push(FloorTrigger::ProductionOrInfraControl, &mut triggers);
    }
    if inputs.irreversible_external_effect {
        push(FloorTrigger::IrreversibleExternalEffect, &mut triggers);
    }

    // Unknown ChangeSurface fails closed.
    if !inputs.change_surface_known {
        push(FloorTrigger::UnknownChangeSurface, &mut triggers);
    }

    // Large / coupled Candidate over threshold.
    if inputs.candidate.is_large_or_coupled_over_threshold() {
        push(
            FloorTrigger::LargeOrCoupledCandidateOverThreshold,
            &mut triggers,
        );
    }

    // Developer self-spec of policy-sensitive work.
    if inputs.developer_self_spec_policy_sensitive {
        push(
            FloorTrigger::DeveloperSelfSpecOfPolicySensitiveWork,
            &mut triggers,
        );
    }

    let class = triggers
        .iter()
        .map(|t| t.minimum_class())
        .max()
        .unwrap_or(AssuranceClass::Low);

    MinimumFloor { class, triggers }
}

/// Resolve a class against a deterministic floor. `semantic_requested` may raise
/// the class; it can never lower it below `floor.class`. Attempts to label
/// triggered work (e.g. schema/auth/public-contract) LOW are rejected.
pub fn resolve_assurance_class(
    floor: &MinimumFloor,
    semantic_requested: Option<AssuranceClass>,
) -> Result<AssuranceClass> {
    match semantic_requested {
        None => Ok(floor.class),
        Some(requested) if requested < floor.class => Err(VwlError::VerificationFailed(format!(
            "ASSURANCE_FLOOR_VIOLATION: semantic request {requested} cannot lower deterministic floor {} \
             (triggers: {})",
            floor.class,
            floor
                .triggers
                .iter()
                .map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join(",")
        ))),
        Some(requested) => Ok(requested),
    }
}

// ===========================================================================
// Class-driven requirements
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlanningDepth {
    None,
    Standard,
    Extended,
    Adversarial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SemanticValidationDepth {
    Basic,
    Enhanced,
    Deep,
    Adversarial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HumanEscalationPolicy {
    /// Never require human escalation for this class.
    Never,
    /// Escalate on uncertainty.
    OnUncertainty,
    /// Escalate for irreversible effects.
    RequiredForIrreversible,
    /// Mandatory human approval.
    Mandatory,
}

/// Requirements a class imposes. Monotonic non-decreasing in class.
/// Never affects Claim/fence semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssuranceRequirements {
    pub extra_planning: PlanningDepth,
    pub semantic_validation: SemanticValidationDepth,
    pub challenger_count: u32,
    pub provider_diversity: u32,
    pub model_diversity: u32,
    pub composition_depth: u32,
    pub human_escalation: HumanEscalationPolicy,
}

impl AssuranceRequirements {
    pub fn for_class(class: AssuranceClass) -> Self {
        match class {
            AssuranceClass::Low => Self {
                extra_planning: PlanningDepth::None,
                semantic_validation: SemanticValidationDepth::Basic,
                challenger_count: 0,
                provider_diversity: 1,
                model_diversity: 1,
                composition_depth: 1,
                human_escalation: HumanEscalationPolicy::Never,
            },
            AssuranceClass::Medium => Self {
                extra_planning: PlanningDepth::Standard,
                semantic_validation: SemanticValidationDepth::Enhanced,
                challenger_count: 1,
                provider_diversity: 1,
                model_diversity: 1,
                composition_depth: 1,
                human_escalation: HumanEscalationPolicy::OnUncertainty,
            },
            AssuranceClass::High => Self {
                extra_planning: PlanningDepth::Extended,
                semantic_validation: SemanticValidationDepth::Deep,
                challenger_count: 2,
                provider_diversity: 2,
                model_diversity: 2,
                composition_depth: 2,
                human_escalation: HumanEscalationPolicy::RequiredForIrreversible,
            },
            AssuranceClass::Critical => Self {
                extra_planning: PlanningDepth::Adversarial,
                semantic_validation: SemanticValidationDepth::Adversarial,
                challenger_count: 3,
                provider_diversity: 3,
                model_diversity: 3,
                composition_depth: 3,
                human_escalation: HumanEscalationPolicy::Mandatory,
            },
        }
    }
}

/// Explicit additional work a higher class requires (visible in `vwl why`).
pub fn additional_work(class: AssuranceClass) -> Vec<String> {
    let r = AssuranceRequirements::for_class(class);
    let mut out = Vec::new();
    match r.extra_planning {
        PlanningDepth::None => {}
        PlanningDepth::Standard => out.push("standard extra planning pass".to_string()),
        PlanningDepth::Extended => out.push("extended adversarial planning pass".to_string()),
        PlanningDepth::Adversarial => {
            out.push("adversarial planning + red-team review".to_string())
        }
    }
    if r.challenger_count > 0 {
        out.push(format!("challenger count: {}", r.challenger_count));
    }
    if r.provider_diversity > 1 {
        out.push(format!("provider diversity >= {}", r.provider_diversity));
    }
    if r.model_diversity > 1 {
        out.push(format!("model diversity >= {}", r.model_diversity));
    }
    if r.composition_depth > 1 {
        out.push(format!("composition depth <= {}", r.composition_depth));
    }
    match r.human_escalation {
        HumanEscalationPolicy::Never => {}
        HumanEscalationPolicy::OnUncertainty => {
            out.push("human escalation on uncertainty".to_string())
        }
        HumanEscalationPolicy::RequiredForIrreversible => {
            out.push("human escalation for irreversible effects".to_string())
        }
        HumanEscalationPolicy::Mandatory => out.push("mandatory human approval".to_string()),
    }
    out
}

/// Explicit additional evidence a higher class requires (visible in `vwl why`).
pub fn additional_evidence(class: AssuranceClass) -> Vec<String> {
    let r = AssuranceRequirements::for_class(class);
    let mut out = Vec::new();
    match r.semantic_validation {
        SemanticValidationDepth::Basic => out.push("baseline deterministic gates".to_string()),
        SemanticValidationDepth::Enhanced => out.push("enhanced semantic validation".to_string()),
        SemanticValidationDepth::Deep => out.push("deep semantic validation".to_string()),
        SemanticValidationDepth::Adversarial => {
            out.push("adversarial semantic validation".to_string())
        }
    }
    if r.challenger_count > 0 {
        out.push(format!("{} challenger report(s)", r.challenger_count));
    }
    if r.provider_diversity > 1 || r.model_diversity > 1 {
        out.push("independent cross-provider/cross-model validation".to_string());
    }
    match class {
        AssuranceClass::Low => {}
        AssuranceClass::Medium => out.push("independent validation".to_string()),
        AssuranceClass::High => {
            out.push("independent validation".to_string());
            out.push("grounding + counterexample attempts".to_string());
        }
        AssuranceClass::Critical => {
            out.push("independent validation".to_string());
            out.push("grounding + counterexample attempts".to_string());
            out.push("mandatory human-signed decision".to_string());
        }
    }
    out
}

// ===========================================================================
// ObligationKind / AssuranceObligation / InheritedObligations
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ObligationKind {
    ExtraPlanning,
    SemanticValidation,
    ChallengerCount,
    ProviderDiversity,
    ModelDiversity,
    CompositionDepth,
    HumanEscalation,
    Evidence,
    Gate,
}

/// A risk/assurance obligation inherited through causal ancestry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssuranceObligation {
    pub obligation_id: String,
    pub source_work_item: String,
    pub kind: ObligationKind,
    pub description: String,
    /// Explicit proof this stronger obligation is satisfied elsewhere, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discharge: Option<ObligationDischarge>,
}

/// Obligations inherited from causal ancestors. Cannot be laundered by decomposition.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InheritedObligations {
    /// Minimum class inherited from ancestry (monotonic; downstream cannot weaken).
    pub class_floor: AssuranceClass,
    pub obligations: Vec<AssuranceObligation>,
}

impl InheritedObligations {
    pub fn is_empty(&self) -> bool {
        self.obligations.is_empty() && self.class_floor == AssuranceClass::Low
    }
}

// ===========================================================================
// AssuranceAssessment
// ===========================================================================

/// Resolved assurance for one admitted work item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssuranceAssessment {
    pub work_item_id: String,
    pub class: AssuranceClass,
    /// Deterministic floor computed before semantic routing.
    pub floor: MinimumFloor,
    /// Semantic class requested (may raise; never lowers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semantic_requested: Option<AssuranceClass>,
    /// Minimum class inherited from causal ancestry.
    pub inherited_floor: AssuranceClass,
    pub inherited: InheritedObligations,
    pub requirements: AssuranceRequirements,
    pub additional_work: Vec<String>,
    pub additional_evidence: Vec<String>,
    /// Inherited/own VerificationPlan (may carry ObligationDischarges).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_plan: Option<VerificationPlan>,
    /// Assurance never changes Claim/fence semantics. Always true.
    pub claim_semantics_unchanged: bool,
    pub spec_sections: String,
}

impl AssuranceAssessment {
    /// Deterministic `vwl why` rendering. Higher class => explicit additional
    /// work/evidence. Never authority.
    pub fn render_why(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!("assurance class: {}", self.class));
        lines.push(format!("spec: {}; eval {}", self.spec_sections, EVAL_E3));
        lines.push(format!(
            "deterministic minimum floor: {} (computed before semantic routing; semantic may raise, never lower)",
            self.floor.class
        ));
        if self.floor.triggers.is_empty() {
            lines.push("floor triggers: (none)".to_string());
        } else {
            lines.push(format!(
                "floor triggers: {}",
                self.floor
                    .triggers
                    .iter()
                    .map(|t| t.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        match self.semantic_requested {
            Some(req) => lines.push(format!("semantic requested: {req}")),
            None => lines.push("semantic requested: (none)".to_string()),
        }
        lines.push(format!(
            "inherited floor (causal ancestry): {}",
            self.inherited_floor
        ));
        if self.inherited.obligations.is_empty() {
            lines.push("inherited obligations: (none)".to_string());
        } else {
            lines.push("inherited obligations:".to_string());
            for ob in &self.inherited.obligations {
                let discharge = if ob.discharge.as_ref().is_some_and(|d| d.is_valid()) {
                    format!(
                        " [discharged: satisfied elsewhere at '{}' via {}]",
                        ob.discharge.as_ref().unwrap().satisfied_elsewhere_subject,
                        ob.discharge.as_ref().unwrap().proof_ref
                    )
                } else {
                    String::new()
                };
                lines.push(format!(
                    "  - {:?} {} (from {}){}",
                    ob.kind, ob.obligation_id, ob.source_work_item, discharge
                ));
            }
        }
        lines.push("additional work:".to_string());
        if self.additional_work.is_empty() {
            lines.push("  - (none beyond baseline)".to_string());
        } else {
            for w in &self.additional_work {
                lines.push(format!("  - {w}"));
            }
        }
        lines.push("additional evidence:".to_string());
        if self.additional_evidence.is_empty() {
            lines.push("  - (none beyond baseline)".to_string());
        } else {
            for e in &self.additional_evidence {
                lines.push(format!("  - {e}"));
            }
        }
        lines.push(format!(
            "requirements: extra_planning={:?} semantic_validation={:?} challenger_count={} provider_diversity={} model_diversity={} composition_depth={} human_escalation={:?}",
            self.requirements.extra_planning,
            self.requirements.semantic_validation,
            self.requirements.challenger_count,
            self.requirements.provider_diversity,
            self.requirements.model_diversity,
            self.requirements.composition_depth,
            self.requirements.human_escalation,
        ));
        lines.push(
            "claim/fence semantics: unchanged; assurance class never changes Claim or fence semantics"
                .to_string(),
        );
        lines.push("planner/evaluator is never authority".to_string());
        lines.join("\n")
    }

    /// Obligations this work item contributes to descendants.
    pub fn contributed_obligations(&self) -> Vec<AssuranceObligation> {
        class_obligations(
            self.class,
            &self.work_item_id,
            self.verification_plan.as_ref(),
        )
    }
}

fn class_obligations(
    class: AssuranceClass,
    source: &str,
    plan: Option<&VerificationPlan>,
) -> Vec<AssuranceObligation> {
    let r = AssuranceRequirements::for_class(class);
    let mut out = Vec::new();
    let mut add = |id: &str, kind: ObligationKind, description: String| {
        out.push(AssuranceObligation {
            obligation_id: format!("{kind:?}:{source}:{id}"),
            source_work_item: source.to_string(),
            kind,
            description,
            discharge: None,
        });
    };

    if r.extra_planning != PlanningDepth::None {
        add(
            "planning",
            ObligationKind::ExtraPlanning,
            format!("extra planning {:?}", r.extra_planning),
        );
    }
    if r.semantic_validation != SemanticValidationDepth::Basic {
        add(
            "semantic-validation",
            ObligationKind::SemanticValidation,
            format!("semantic validation {:?}", r.semantic_validation),
        );
    }
    if r.challenger_count > 0 {
        add(
            "challenger-count",
            ObligationKind::ChallengerCount,
            format!("challenger count {}", r.challenger_count),
        );
    }
    if r.provider_diversity > 1 {
        add(
            "provider-diversity",
            ObligationKind::ProviderDiversity,
            format!("provider diversity {}", r.provider_diversity),
        );
    }
    if r.model_diversity > 1 {
        add(
            "model-diversity",
            ObligationKind::ModelDiversity,
            format!("model diversity {}", r.model_diversity),
        );
    }
    if r.composition_depth > 1 {
        add(
            "composition-depth",
            ObligationKind::CompositionDepth,
            format!("composition depth {}", r.composition_depth),
        );
    }
    if r.human_escalation != HumanEscalationPolicy::Never {
        add(
            "human-escalation",
            ObligationKind::HumanEscalation,
            format!("human escalation {:?}", r.human_escalation),
        );
    }

    if let Some(plan) = plan {
        for gate in &plan.required_gates {
            add(
                gate,
                ObligationKind::Gate,
                format!("required gate '{gate}'"),
            );
        }
        // generic evidence obligation for non-baseline classes
        if class != AssuranceClass::Low {
            add(
                "evidence",
                ObligationKind::Evidence,
                "explicit additional evidence".to_string(),
            );
        }
    }

    out
}

fn collect_discharges(
    ancestors: &[AssuranceAssessment],
    own_plan: Option<&VerificationPlan>,
    inherited_plan: Option<&VerificationPlan>,
) -> Vec<ObligationDischarge> {
    let mut out = Vec::new();
    for anc in ancestors {
        if let Some(plan) = anc.verification_plan.as_ref() {
            out.extend(plan.discharges.iter().cloned());
        }
    }
    if let Some(plan) = own_plan {
        out.extend(plan.discharges.iter().cloned());
    }
    if let Some(plan) = inherited_plan {
        out.extend(plan.discharges.iter().cloned());
    }
    out
}

// ===========================================================================
// resolve_work_item / resolve_with_ancestry
// ===========================================================================

/// Resolve assurance for a work item with no ancestors.
pub fn resolve_work_item(
    work_item_id: &str,
    inputs: &AssuranceFloorInputs,
    semantic_requested: Option<AssuranceClass>,
) -> Result<AssuranceAssessment> {
    resolve_with_ancestry(work_item_id, inputs, semantic_requested, &[], None)
}

/// Resolve assurance propagating risk/assurance obligations through causal ancestry.
///
/// `ancestors` are causal parents (and their own ancestors). The deterministic
/// floor is computed before semantic routing; semantic may raise but never lower;
/// inherited floor from ancestry is monotonic; downstream weakening is rejected;
/// inherited obligations are carried unless an inherited [`VerificationPlan`]
/// carries a valid [`ObligationDischarge`] proving the stronger obligation is
/// satisfied elsewhere.
pub fn resolve_with_ancestry(
    work_item_id: &str,
    inputs: &AssuranceFloorInputs,
    semantic_requested: Option<AssuranceClass>,
    ancestors: &[AssuranceAssessment],
    verification_plan: Option<VerificationPlan>,
) -> Result<AssuranceAssessment> {
    if work_item_id.trim().is_empty() {
        return Err(VwlError::InvalidTask(
            "work_item_id must be non-empty".to_string(),
        ));
    }

    // 1. Deterministic floor BEFORE semantic routing.
    let floor = compute_minimum_floor(inputs);

    // 2. Inherited floor from causal ancestry (monotonic; cannot launder).
    let inherited_floor = ancestors
        .iter()
        .map(|a| a.class.max(a.inherited_floor).max(a.inherited.class_floor))
        .max()
        .unwrap_or(AssuranceClass::Low);

    // 3. Downstream policy weakening rejected.
    if let Some(requested) = semantic_requested {
        if requested < floor.class {
            return Err(VwlError::VerificationFailed(format!(
                "ASSURANCE_FLOOR_VIOLATION: semantic request {requested} cannot lower deterministic floor {}",
                floor.class
            )));
        }
        if requested < inherited_floor {
            return Err(VwlError::VerificationFailed(format!(
                "DOWNSTREAM_POLICY_WEAKENING_REJECTED: semantic request {requested} cannot lower inherited floor {inherited_floor} from causal ancestry"
            )));
        }
    }

    // 4. Own resolution against own floor, then raise to inherited floor.
    let own_resolved = resolve_assurance_class(&floor, semantic_requested)?;
    let class = own_resolved.max(inherited_floor);

    // 5. Accumulate inherited obligations; discharge only with valid inherited proof.
    let mut obligations: Vec<AssuranceObligation> = Vec::new();
    for anc in ancestors {
        obligations.extend(anc.contributed_obligations());
        obligations.extend(anc.inherited.obligations.iter().cloned());
    }
    // dedup by obligation id (stable order)
    let mut seen = std::collections::BTreeSet::new();
    obligations.retain(|o| seen.insert(o.obligation_id.clone()));

    let discharges = collect_discharges(
        ancestors,
        verification_plan.as_ref(),
        verification_plan.as_ref(),
    );
    // Cannot launder inherited obligations: they remain inherited; an obligation is
    // only marked discharged when an inherited VerificationPlan explicitly proves
    // the stronger obligation is satisfied elsewhere.
    let obligations: Vec<AssuranceObligation> = obligations
        .into_iter()
        .map(|mut o| {
            if !o.discharge.as_ref().is_some_and(|d| d.is_valid()) {
                if let Some(d) = discharges.iter().find(|d| {
                    d.is_valid()
                        && d.obligation == o.obligation_id
                        && d.satisfied_elsewhere_subject != o.source_work_item
                }) {
                    o.discharge = Some(d.clone());
                }
            }
            o
        })
        .collect();

    let inherited = InheritedObligations {
        class_floor: inherited_floor,
        obligations,
    };

    let requirements = AssuranceRequirements::for_class(class);
    let additional_work = additional_work(class);
    let additional_evidence = additional_evidence(class);

    Ok(AssuranceAssessment {
        work_item_id: work_item_id.to_string(),
        class,
        floor,
        semantic_requested,
        inherited_floor,
        inherited,
        requirements,
        additional_work,
        additional_evidence,
        verification_plan,
        claim_semantics_unchanged: true,
        spec_sections: SPEC_SECTIONS.to_string(),
    })
}

/// Reject downstream policy weakening between a parent and child resolution.
pub fn enforce_monotonic_policy(
    parent: &AssuranceAssessment,
    child: &AssuranceAssessment,
) -> Result<()> {
    if child.class < parent.class {
        return Err(VwlError::VerificationFailed(format!(
            "DOWNSTREAM_POLICY_WEAKENING_REJECTED: child '{}' class {} < parent '{}' class {}",
            child.work_item_id, child.class, parent.work_item_id, parent.class
        )));
    }
    if child.inherited.class_floor < parent.class {
        return Err(VwlError::VerificationFailed(format!(
            "DOWNSTREAM_POLICY_WEAKENING_REJECTED: child inherited floor {} < parent class {}",
            child.inherited.class_floor, parent.class
        )));
    }
    Ok(())
}

// ===========================================================================
// Evidence reuse applicability
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EvidenceKind {
    /// Deterministic evidence (reusable when applicability succeeds).
    Deterministic,
    /// Semantic (model-judgment) evidence. A semantic PASS is NEVER copied by cache key.
    Semantic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SupersedingEventKind {
    Regression,
    Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupersedingEvent {
    pub kind: SupersedingEventKind,
    pub id: String,
    pub subject: String,
    pub recorded_at: u64,
}

impl SupersedingEvent {
    /// Build from a `regression_chain::Regression`. `recorded_at` is supplied since
    /// `Regression` carries no timestamp; conservative reuse treats any event at or
    /// after evidence production as superseding.
    pub fn from_regression(
        regression: &crate::regression_chain::Regression,
        recorded_at: u64,
    ) -> Self {
        Self {
            kind: SupersedingEventKind::Regression,
            id: regression.id.clone(),
            subject: regression
                .suspected_origin
                .clone()
                .or_else(|| regression.repair_task.clone())
                .unwrap_or_else(|| regression.id.clone()),
            recorded_at,
        }
    }

    /// Build from a `repometer::Outcome`.
    pub fn from_outcome(outcome: &crate::repometer::Outcome) -> Self {
        Self {
            kind: SupersedingEventKind::Outcome,
            id: outcome.id.clone(),
            subject: outcome.subject.clone(),
            recorded_at: outcome.timestamp,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ToolIdentity {
    pub tool_name: String,
    pub version: String,
    pub digest: String,
}

impl ToolIdentity {
    pub fn is_known(&self) -> bool {
        !self.tool_name.trim().is_empty()
            && !self.version.trim().is_empty()
            && !self.digest.trim().is_empty()
    }
}

/// Cached evidence under consideration for reuse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReusableEvidence {
    pub evidence_id: String,
    pub kind: EvidenceKind,
    pub verdict: Verdict,
    pub plane: VerificationPlane,
    /// Relevant digests at production time (e.g. file/spec/interface digests).
    pub relevant_digests: BTreeMap<String, String>,
    pub protocol_profile: ProtocolProfile,
    pub role_plan: RolePlan,
    /// Impact closure at production time: dependency -> digest.
    pub impact_closure: BTreeMap<String, String>,
    pub candidate_commit: String,
    pub base_commit: String,
    pub produced_at: u64,
    pub max_age_secs: u64,
    pub tool_identity: ToolIdentity,
}

/// Current context for an applicability check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReuseRequest {
    pub relevant_digests: BTreeMap<String, String>,
    pub required_protocol_profile: ProtocolProfile,
    pub required_role_plan: RolePlan,
    pub current_impact_closure: BTreeMap<String, String>,
    pub candidate_commit: String,
    pub base_commit: String,
    pub current_base_commit: String,
    pub candidate_is_current_head: bool,
    pub now: u64,
    pub tool_identity: ToolIdentity,
    pub superseding_events: Vec<SupersedingEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReuseRefusal {
    /// A semantic PASS is NEVER copied because a cache key matches.
    SemanticPassNotReusableByCacheKey,
    RelevantDigestMismatch {
        key: String,
    },
    MissingRelevantDigest {
        key: String,
    },
    /// Cached profile is not same-or-stronger than currently required.
    ProtocolProfileNotSameOrStronger,
    /// Cached role plan is not same-or-stronger than currently required.
    RolePlanNotSameOrStronger,
    /// A dependency in the recorded impact closure changed.
    ChangedDependencyInImpactClosure {
        dependency: String,
    },
    /// A dependency in the recorded impact closure is no longer present/known.
    MissingDependencyInImpactClosure {
        dependency: String,
    },
    CandidateBindingInvalid,
    BaseBindingInvalid,
    Stale {
        produced_at: u64,
        now: u64,
        max_age_secs: u64,
    },
    SupersededByRegression {
        id: String,
    },
    SupersededByOutcome {
        id: String,
    },
    ToolIdentityChanged,
    /// Applicability cannot be proven; rerun/escalate.
    UnknownApplicability {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReuseApplicability {
    pub reusable: bool,
    pub refusals: Vec<ReuseRefusal>,
}

/// Deterministic applicability predicate for evidence reuse. Reuse allowed only
/// when *all* checks pass. Uncertain applicability => not reusable (rerun/escalate).
/// A semantic PASS is NEVER copied because a cache key matches.
pub fn evaluate_reuse_applicability(
    cached: &ReusableEvidence,
    request: &ReuseRequest,
) -> ReuseApplicability {
    let mut refusals = Vec::new();

    // --- semantic PASS never reused by cache key ---
    let is_semantic =
        cached.kind == EvidenceKind::Semantic || cached.plane == VerificationPlane::Judgment;
    if is_semantic {
        // regardless of verdict, semantic evidence requires re-evaluation; PASS in particular
        // is never copied. We surface the explicit PASS case.
        refusals.push(ReuseRefusal::SemanticPassNotReusableByCacheKey);
        if cached.verdict != Verdict::Pass {
            refusals.push(ReuseRefusal::UnknownApplicability {
                reason: "semantic non-PASS evidence is not reusable by cache key".to_string(),
            });
        }
    }

    // --- same relevant digests ---
    for (key, value) in &cached.relevant_digests {
        if value.trim().is_empty() {
            refusals.push(ReuseRefusal::UnknownApplicability {
                reason: format!("cached relevant digest for '{key}' is empty"),
            });
            continue;
        }
        match request.relevant_digests.get(key) {
            None => refusals.push(ReuseRefusal::MissingRelevantDigest { key: key.clone() }),
            Some(current) if current != value => {
                refusals.push(ReuseRefusal::RelevantDigestMismatch { key: key.clone() })
            }
            _ => {}
        }
    }
    for key in request.relevant_digests.keys() {
        if !cached.relevant_digests.contains_key(key) {
            refusals.push(ReuseRefusal::MissingRelevantDigest { key: key.clone() });
        }
    }

    // --- same-or-stronger ProtocolProfile / RolePlan ---
    if !protocol_profile_at_least(&cached.protocol_profile, &request.required_protocol_profile) {
        refusals.push(ReuseRefusal::ProtocolProfileNotSameOrStronger);
    }
    if !role_plan_at_least(&cached.role_plan, &request.required_role_plan) {
        refusals.push(ReuseRefusal::RolePlanNotSameOrStronger);
    }

    // --- no changed dependency in impact closure ---
    for (dep, cached_digest) in &cached.impact_closure {
        if cached_digest.trim().is_empty() {
            refusals.push(ReuseRefusal::UnknownApplicability {
                reason: format!("cached impact-closure digest for '{dep}' is empty"),
            });
        }
        match request.current_impact_closure.get(dep) {
            None => refusals.push(ReuseRefusal::MissingDependencyInImpactClosure {
                dependency: dep.clone(),
            }),
            Some(current) if current != cached_digest => {
                refusals.push(ReuseRefusal::ChangedDependencyInImpactClosure {
                    dependency: dep.clone(),
                })
            }
            _ => {}
        }
    }

    // --- valid Candidate/base binding ---
    if cached.candidate_commit.trim().is_empty()
        || request.candidate_commit.trim().is_empty()
        || cached.candidate_commit != request.candidate_commit
        || !request.candidate_is_current_head
    {
        refusals.push(ReuseRefusal::CandidateBindingInvalid);
    }
    if cached.base_commit.trim().is_empty()
        || request.base_commit.trim().is_empty()
        || cached.base_commit != request.base_commit
        || cached.base_commit != request.current_base_commit
    {
        refusals.push(ReuseRefusal::BaseBindingInvalid);
    }

    // --- freshness ---
    let fresh_until = cached.produced_at.saturating_add(cached.max_age_secs);
    if request.now < cached.produced_at {
        // produced in the future relative to `now`: cannot establish freshness
        refusals.push(ReuseRefusal::Stale {
            produced_at: cached.produced_at,
            now: request.now,
            max_age_secs: cached.max_age_secs,
        });
    } else if request.now > fresh_until {
        refusals.push(ReuseRefusal::Stale {
            produced_at: cached.produced_at,
            now: request.now,
            max_age_secs: cached.max_age_secs,
        });
    }

    // --- no superseding Regression / Outcome ---
    for ev in &request.superseding_events {
        if ev.recorded_at >= cached.produced_at {
            match ev.kind {
                SupersedingEventKind::Regression => {
                    refusals.push(ReuseRefusal::SupersededByRegression { id: ev.id.clone() })
                }
                SupersedingEventKind::Outcome => {
                    refusals.push(ReuseRefusal::SupersededByOutcome { id: ev.id.clone() })
                }
            }
        }
    }

    // --- tool identity unchanged ---
    if cached.tool_identity != request.tool_identity || !cached.tool_identity.is_known() {
        refusals.push(ReuseRefusal::ToolIdentityChanged);
    }
    if !cached.tool_identity.is_known() {
        refusals.push(ReuseRefusal::UnknownApplicability {
            reason: "cached tool identity is unknown".to_string(),
        });
    }

    ReuseApplicability {
        reusable: refusals.is_empty(),
        refusals,
    }
}

// --- strength comparison ---

fn activation_rank(a: &ActivationState) -> u8 {
    match a {
        ActivationState::Inactive => 0,
        ActivationState::Active => 1,
    }
}

/// `cached` ProtocolProfile is same-or-stronger than `required`. Conservative:
/// equality succeeds; otherwise require component-wise non-weaker. Unknown/unsure
/// => false (rerun/escalate).
pub fn protocol_profile_at_least(cached: &ProtocolProfile, required: &ProtocolProfile) -> bool {
    if cached == required {
        return true;
    }
    cached.protocol_epoch >= required.protocol_epoch
        && cached.core_protocol_min <= required.core_protocol_min
        && cached.core_protocol_max >= required.core_protocol_max
        && cached.base_policy_package == required.base_policy_package
        && cached.ledger_schema_version >= required.ledger_schema_version
        && cached.receipt_schema_version >= required.receipt_schema_version
        && cached.crypto_suite == required.crypto_suite
        && cached.roleplan_composition_version >= required.roleplan_composition_version
        && cached.decision_policy_version >= required.decision_policy_version
        && activation_rank(&cached.license_policy) >= activation_rank(&required.license_policy)
        && activation_rank(&cached.economic_policy) >= activation_rank(&required.economic_policy)
        && cached.migration_state == required.migration_state
}

fn step_rank(r: StepRequirement) -> u8 {
    match r {
        StepRequirement::NotApplicable => 0,
        StepRequirement::Waived => 1,
        StepRequirement::Optional => 2,
        StepRequirement::Required => 3,
    }
}

/// `cached` RolePlan is same-or-stronger than `required`: every required step is
/// present with a requirement at least as strict; monotonic extension only.
pub fn role_plan_at_least(cached: &RolePlan, required: &RolePlan) -> bool {
    if cached == required {
        return true;
    }
    if cached.mode != required.mode || cached.validator_role != required.validator_role {
        return false;
    }
    if cached.id != required.id {
        return false;
    }
    for req_step in &required.steps {
        match cached.steps.iter().find(|s| s.id == req_step.id) {
            Some(cached_step)
                if step_rank(cached_step.requirement) >= step_rank(req_step.requirement) => {}
            _ => return false,
        }
    }
    cached.steps.len() >= required.steps.len()
}

// ===========================================================================
// Persistence
// ===========================================================================

/// Persistent store for resolved [`AssuranceAssessment`]s under
/// `.vwl/ledger/assurance_classes/`.
pub struct AdaptiveAssuranceStore {
    dir: std::path::PathBuf,
}

impl AdaptiveAssuranceStore {
    pub fn new(repo_root: &std::path::Path) -> Self {
        Self {
            dir: repo_root
                .join(".vwl")
                .join("ledger")
                .join("assurance_classes"),
        }
    }

    fn path(&self, work_item_id: &str) -> Result<std::path::PathBuf> {
        if work_item_id.trim().is_empty()
            || work_item_id.contains('/')
            || work_item_id.contains('\\')
            || work_item_id.contains("..")
        {
            return Err(VwlError::InvalidTask(format!(
                "Invalid work item id '{work_item_id}'"
            )));
        }
        Ok(self.dir.join(format!("{work_item_id}.yaml")))
    }

    pub fn record(&self, assessment: &AssuranceAssessment) -> Result<()> {
        let path = self.path(&assessment.work_item_id)?;
        std::fs::create_dir_all(&self.dir)?;
        let yaml = serde_yaml::to_string(assessment)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let tmp = self.dir.join(format!(".{}.tmp", assessment.work_item_id));
        std::fs::write(&tmp, yaml)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn get(&self, work_item_id: &str) -> Result<Option<AssuranceAssessment>> {
        let path = self.path(work_item_id)?;
        if !path.exists() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(path)?;
        serde_yaml::from_str(&raw)
            .map(Some)
            .map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn list(&self) -> Result<Vec<AssuranceAssessment>> {
        let mut out = Vec::new();
        if !self.dir.exists() {
            return Ok(out);
        }
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                let raw = std::fs::read_to_string(&path)?;
                out.push(
                    serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?,
                );
            }
        }
        out.sort_by(|a, b| a.work_item_id.cmp(&b.work_item_id));
        Ok(out)
    }
}

// ===========================================================================
// Eval E3
// ===========================================================================

/// Eval E3 fixture (`.vwl/evals/`-style; spec §622.2 E3 adaptive assurance).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E3Fixture {
    pub name: String,
    #[serde(default)]
    pub cases: Vec<E3Case>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E3Case {
    pub id: String,
    #[serde(default)]
    pub description: String,
    #[serde(flatten)]
    pub inputs: AssuranceFloorInputs,
    #[serde(default)]
    pub semantic_requested: Option<AssuranceClass>,
    #[serde(default)]
    pub expect_rejected: bool,
    #[serde(default)]
    pub expect_class: Option<AssuranceClass>,
    #[serde(default)]
    pub minimum_class: Option<AssuranceClass>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E3Check {
    pub id: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct E3Report {
    pub name: String,
    pub passed: bool,
    pub total: usize,
    pub passed_count: usize,
    pub checks: Vec<E3Check>,
}

/// Run Eval E3. Every fixture case + built-in E3 invariants must pass.
pub fn run_e3_eval(fixture: &E3Fixture) -> E3Report {
    let mut checks: Vec<E3Check> = Vec::new();

    for case in &fixture.cases {
        let result = resolve_work_item(&case.id, &case.inputs, case.semantic_requested);
        let (passed, detail) = match (&result, case.expect_rejected) {
            (Err(_), true) => (true, "rejected as expected".to_string()),
            (Err(e), false) => (false, format!("unexpected rejection: {e}")),
            (Ok(_), true) => (false, "expected rejection but resolved".to_string()),
            (Ok(a), false) => {
                let mut ok = true;
                let mut notes = Vec::new();
                if let Some(expect) = case.expect_class {
                    if a.class != expect {
                        ok = false;
                        notes.push(format!("class {} != expected {}", a.class, expect));
                    }
                }
                if let Some(min) = case.minimum_class {
                    if a.class < min {
                        ok = false;
                        notes.push(format!("class {} < minimum {}", a.class, min));
                    }
                }
                // floor before semantic: semantic cannot lower floor
                if a.class < a.floor.class {
                    ok = false;
                    notes.push("class below deterministic floor".to_string());
                }
                (ok, notes.join("; "))
            }
        };
        checks.push(E3Check {
            id: case.id.clone(),
            passed,
            detail,
        });
    }

    checks.extend(e3_core_invariants());

    let total = checks.len();
    let passed_count = checks.iter().filter(|c| c.passed).count();
    E3Report {
        name: fixture.name.clone(),
        passed: passed_count == total,
        total,
        passed_count,
        checks,
    }
}

fn e3_core_invariants() -> Vec<E3Check> {
    let mut checks = Vec::new();
    let mut check = |id: &str, passed: bool, detail: &str| {
        checks.push(E3Check {
            id: id.to_string(),
            passed,
            detail: detail.to_string(),
        });
    };

    // 1. schema/auth/public-contract cannot be labeled LOW
    for (id, set) in [
        ("schema", "schema_or_db_migration"),
        ("auth", "auth_security_boundary"),
        ("public-contract", "public_api_or_protocol_contract"),
    ] {
        let mut inputs = AssuranceFloorInputs::default();
        match set {
            "schema_or_db_migration" => inputs.schema_or_db_migration = true,
            "auth_security_boundary" => inputs.auth_security_boundary = true,
            _ => inputs.public_api_or_protocol_contract = true,
        }
        let rejected = resolve_work_item(id, &inputs, Some(AssuranceClass::Low)).is_err();
        check(
            &format!("E3-floor-not-lowerable-{id}"),
            rejected,
            "cannot label triggered work LOW",
        );
    }

    // 2. unknown ChangeSurface fails closed
    let inputs = AssuranceFloorInputs {
        change_surface_known: false,
        ..Default::default()
    };
    let unknown = compute_minimum_floor(&inputs);
    check(
        "E3-unknown-change-surface",
        unknown.class >= AssuranceClass::High
            && unknown
                .triggers
                .contains(&FloorTrigger::UnknownChangeSurface),
        "unknown ChangeSurface raises floor",
    );

    // 3. semantic may raise never lower
    let base = compute_minimum_floor(&AssuranceFloorInputs::default());
    let raise = resolve_assurance_class(&base, Some(AssuranceClass::Critical)).is_ok();
    let no_lower = resolve_assurance_class(
        &compute_minimum_floor(&AssuranceFloorInputs {
            auth_security_boundary: true,
            ..AssuranceFloorInputs::default()
        }),
        Some(AssuranceClass::Low),
    )
    .is_err();
    check("E3-semantic-raise", raise, "semantic may raise");
    check(
        "E3-semantic-no-lower",
        no_lower,
        "semantic may not lower floor",
    );

    // 4. HIGH parent split into LOW children carries inherited obligations
    let parent = resolve_work_item(
        "PARENT",
        &AssuranceFloorInputs {
            auth_security_boundary: true,
            ..AssuranceFloorInputs::default()
        },
        None,
    )
    .unwrap();
    let child = resolve_with_ancestry(
        "CHILD",
        &AssuranceFloorInputs::default(),
        None,
        std::slice::from_ref(&parent),
        None,
    )
    .unwrap();
    check(
        "E3-inheritance-no-laundering",
        child.class >= AssuranceClass::High && !child.inherited.obligations.is_empty(),
        "HIGH parent split into LOW children still carries inherited obligations",
    );

    // 5. downstream policy weakening rejected
    let weakening = resolve_with_ancestry(
        "CHILD",
        &AssuranceFloorInputs::default(),
        Some(AssuranceClass::Low),
        std::slice::from_ref(&parent),
        None,
    )
    .is_err();
    check(
        "E3-downstream-weakening",
        weakening,
        "downstream policy weakening rejected",
    );

    // 6. evidence reuse applicability
    let cached = sample_evidence_for_e3();
    let req = sample_request_for_e3(&cached);
    check(
        "E3-reuse-baseline",
        evaluate_reuse_applicability(&cached, &req).reusable,
        "reuse allowed when all predicates succeed",
    );

    // dependency in impact closure changed
    let mut req_changed = req.clone();
    req_changed
        .current_impact_closure
        .insert("dep".to_string(), "sha256:CHANGED".to_string());
    check(
        "E3-reuse-refused-dependency-changed",
        !evaluate_reuse_applicability(&cached, &req_changed).reusable,
        "reuse refused after a dependency in impact closure changed",
    );

    // semantic PASS never reused by cache key
    let mut semantic = cached.clone();
    semantic.kind = EvidenceKind::Semantic;
    semantic.verdict = Verdict::Pass;
    semantic.plane = VerificationPlane::Judgment;
    let semantic_reuse = evaluate_reuse_applicability(&semantic, &req);
    check(
        "E3-semantic-pass-never-reused",
        !semantic_reuse.reusable
            && semantic_reuse
                .refusals
                .iter()
                .any(|r| matches!(r, ReuseRefusal::SemanticPassNotReusableByCacheKey)),
        "semantic PASS never reused by cache key",
    );

    // 7. higher class produces explicit additional work/evidence
    let low = AssuranceRequirements::for_class(AssuranceClass::Low);
    let high = AssuranceRequirements::for_class(AssuranceClass::High);
    check(
        "E3-higher-class-more-work",
        high.challenger_count > low.challenger_count
            && !additional_work(AssuranceClass::High).is_empty()
            && additional_work(AssuranceClass::High).len()
                > additional_work(AssuranceClass::Low).len()
            && additional_evidence(AssuranceClass::High).len()
                > additional_evidence(AssuranceClass::Low).len(),
        "higher class produces explicit additional work/evidence",
    );

    // 8. class never changes Claim/fence semantics
    check(
        "E3-claim-fence-unchanged",
        parent.claim_semantics_unchanged && child.claim_semantics_unchanged,
        "class never changes Claim/fence semantics",
    );

    checks
}

fn sample_evidence_for_e3() -> ReusableEvidence {
    let mut relevant = BTreeMap::new();
    relevant.insert("f".to_string(), "sha256:x".to_string());
    let mut closure = BTreeMap::new();
    closure.insert("dep".to_string(), "sha256:d".to_string());
    ReusableEvidence {
        evidence_id: "E3-EV".to_string(),
        kind: EvidenceKind::Deterministic,
        verdict: Verdict::Pass,
        plane: VerificationPlane::Deterministic,
        relevant_digests: relevant,
        protocol_profile: ProtocolProfile::bootstrap_default(),
        role_plan: RolePlan::base_by_id("vwl.validator_review/v1")
            .or_else(|| RolePlan::base_plans().into_iter().next())
            .expect("base role plan"),
        impact_closure: closure,
        candidate_commit: "cand".to_string(),
        base_commit: "base".to_string(),
        produced_at: 100,
        max_age_secs: 1000,
        tool_identity: ToolIdentity {
            tool_name: "vwl".to_string(),
            version: "1".to_string(),
            digest: "sha256:tool".to_string(),
        },
    }
}

fn sample_request_for_e3(cached: &ReusableEvidence) -> ReuseRequest {
    ReuseRequest {
        relevant_digests: cached.relevant_digests.clone(),
        required_protocol_profile: cached.protocol_profile.clone(),
        required_role_plan: cached.role_plan.clone(),
        current_impact_closure: cached.impact_closure.clone(),
        candidate_commit: cached.candidate_commit.clone(),
        base_commit: cached.base_commit.clone(),
        current_base_commit: cached.base_commit.clone(),
        candidate_is_current_head: true,
        now: cached.produced_at + 1,
        tool_identity: cached.tool_identity.clone(),
        superseding_events: Vec::new(),
    }
}

// ===========================================================================
// Unit tests (floor triggers etc.)
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_trigger_all_ten_kinds() {
        assert_eq!(FloorTrigger::ALL.len(), 10);
    }

    #[test]
    fn baseline_low() {
        let floor = compute_minimum_floor(&AssuranceFloorInputs::default());
        assert_eq!(floor.class, AssuranceClass::Low);
        assert!(floor.triggers.is_empty());
    }

    #[test]
    fn each_trigger_raises_floor() {
        let cases: [(FloorTrigger, AssuranceFloorInputs); 10] = [
            (
                FloorTrigger::SchemaOrDbMigration,
                AssuranceFloorInputs {
                    schema_or_db_migration: true,
                    ..Default::default()
                },
            ),
            (
                FloorTrigger::AuthSecurityBoundary,
                AssuranceFloorInputs {
                    auth_security_boundary: true,
                    ..Default::default()
                },
            ),
            (
                FloorTrigger::PublicApiOrProtocolContract,
                AssuranceFloorInputs {
                    public_api_or_protocol_contract: true,
                    ..Default::default()
                },
            ),
            (
                FloorTrigger::HighFanoutSharedInterface,
                AssuranceFloorInputs {
                    high_fanout_shared_interface: true,
                    ..Default::default()
                },
            ),
            (
                FloorTrigger::CrossComponentWriteSurface,
                AssuranceFloorInputs {
                    cross_component_write_surface: true,
                    ..Default::default()
                },
            ),
            (
                FloorTrigger::ProductionOrInfraControl,
                AssuranceFloorInputs {
                    production_or_infra_control: true,
                    ..Default::default()
                },
            ),
            (
                FloorTrigger::IrreversibleExternalEffect,
                AssuranceFloorInputs {
                    irreversible_external_effect: true,
                    ..Default::default()
                },
            ),
            (
                FloorTrigger::UnknownChangeSurface,
                AssuranceFloorInputs {
                    change_surface_known: false,
                    ..Default::default()
                },
            ),
            (
                FloorTrigger::LargeOrCoupledCandidateOverThreshold,
                AssuranceFloorInputs {
                    candidate: CandidateProfile {
                        known: true,
                        changed_files: 9999,
                        changed_lines: 9999,
                        components_touched: 9999,
                        max_fanout: 9999,
                    },
                    ..Default::default()
                },
            ),
            (
                FloorTrigger::DeveloperSelfSpecOfPolicySensitiveWork,
                AssuranceFloorInputs {
                    developer_self_spec_policy_sensitive: true,
                    ..Default::default()
                },
            ),
        ];
        for (trigger, inputs) in cases {
            let floor = compute_minimum_floor(&inputs);
            assert!(
                floor.triggers.contains(&trigger),
                "missing trigger {trigger:?}"
            );
            assert!(
                floor.class >= AssuranceClass::High,
                "trigger {trigger:?} did not raise floor"
            );
            assert!(floor.class >= trigger.minimum_class());
        }
    }

    #[test]
    fn production_and_irreversible_are_critical() {
        let i = AssuranceFloorInputs {
            production_or_infra_control: true,
            ..Default::default()
        };
        assert_eq!(compute_minimum_floor(&i).class, AssuranceClass::Critical);
        let i = AssuranceFloorInputs {
            irreversible_external_effect: true,
            ..Default::default()
        };
        assert_eq!(compute_minimum_floor(&i).class, AssuranceClass::Critical);
    }

    #[test]
    fn semantic_cannot_lower() {
        let floor = MinimumFloor {
            class: AssuranceClass::High,
            triggers: vec![FloorTrigger::AuthSecurityBoundary],
        };
        assert!(resolve_assurance_class(&floor, Some(AssuranceClass::Low)).is_err());
        assert_eq!(
            resolve_assurance_class(&floor, Some(AssuranceClass::Critical)).unwrap(),
            AssuranceClass::Critical
        );
        assert_eq!(
            resolve_assurance_class(&floor, None).unwrap(),
            AssuranceClass::High
        );
    }

    #[test]
    fn requirements_monotonic() {
        let ordered = [
            AssuranceClass::Low,
            AssuranceClass::Medium,
            AssuranceClass::High,
            AssuranceClass::Critical,
        ];
        for w in ordered.windows(2) {
            let a = AssuranceRequirements::for_class(w[0]);
            let b = AssuranceRequirements::for_class(w[1]);
            assert!(b.challenger_count >= a.challenger_count);
            assert!(b.provider_diversity >= a.provider_diversity);
            assert!(b.model_diversity >= a.model_diversity);
            assert!(b.composition_depth >= a.composition_depth);
            assert!(b.human_escalation >= a.human_escalation);
        }
    }

    #[test]
    fn e3_smoke() {
        let fixture = E3Fixture {
            name: "smoke".to_string(),
            cases: vec![],
        };
        let report = run_e3_eval(&fixture);
        assert!(
            report.passed,
            "{:?}",
            report
                .checks
                .iter()
                .filter(|c| !c.passed)
                .collect::<Vec<_>>()
        );
    }
}
