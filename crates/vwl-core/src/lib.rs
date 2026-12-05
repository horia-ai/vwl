pub mod acceptance;
pub mod adaptive_assurance;
pub mod analytics;
pub mod assurance;
pub mod autonomy;
pub mod canonicalizer;
pub mod chain;
pub mod challenger;
pub mod change_scope;
pub mod claim_lease;
pub mod composition;
pub mod context_builder;
pub mod credential_store;
pub mod decision;
pub mod economics;
pub mod error;
pub mod escalation;
pub mod extensions;
pub mod factory;
pub mod factory_scope;
pub mod gate_runner;
pub mod git;
pub mod git_env;
pub mod github;
pub mod graph;
pub mod handoff;
pub mod harness_refresh;
pub mod host_provenance;
pub mod identity;
pub mod incident;
pub mod independence;
pub mod independent_verifier;
pub mod intake;
pub mod key_custody;
pub mod kit;
pub mod ledger;
pub mod market;
pub mod node_autonomy;
pub mod observability;
pub mod pages;
pub mod project_repo;
pub mod proof;
pub mod protocol_profile;
pub mod provenance;
pub mod queues;
pub mod readiness;
pub mod receipt_verifier;
pub mod regression;
pub mod regression_chain;
pub mod replay;
pub mod repometer;
pub mod report;
pub mod review_target;
pub mod role_plan;
pub mod runtime_crypto;
pub mod runtime_ledger;
pub mod sandbox;
pub mod sanitizer;
pub mod semantic_proof;
pub mod skills;
pub mod spawn_isolation;
pub mod supervisor;
pub mod support_target;
pub mod task;
pub mod taxonomy;
pub mod telemetry;
pub mod triage;
pub mod validation_slots;
pub mod wake;
pub mod work_unit;

pub use adaptive_assurance::{
    additional_evidence, additional_work, compute_minimum_floor, enforce_monotonic_policy,
    evaluate_reuse_applicability, protocol_profile_at_least, resolve_assurance_class,
    resolve_with_ancestry, resolve_work_item, role_plan_at_least, run_e3_eval,
    AdaptiveAssuranceStore, AssuranceAssessment, AssuranceClass, AssuranceFloorInputs,
    AssuranceObligation, AssuranceRequirements, CandidateProfile, ChangeSurface, E3Case, E3Check,
    E3Fixture, E3Report, EvidenceKind, FloorTrigger, HumanEscalationPolicy, InheritedObligations,
    MinimumFloor, ObligationDischarge, ObligationKind, PlanningDepth, ReusableEvidence,
    ReuseApplicability, ReuseRefusal, ReuseRequest, SemanticValidationDepth, SupersedingEvent,
    SupersedingEventKind, ToolIdentity,
};
pub use analytics::{
    calculate_effectiveness, calculate_rep_score, ContributorMetrics, CostAllocationMetrics,
    ProjectLedgerReport,
};
pub use assurance::{
    capture_git_provenance, AssuranceObserver, AssuranceProfile, AssuranceRecord, AssuranceStore,
    ClassAssurance, EffectClass, Enforcement, GitProvenance, Observation, UntrackedManifestEntry,
};
pub use autonomy::{
    AutonomyStore, GithubEventIngress, GithubIntakeEvent, GithubIntakeOutcome, LocalAutonomyMode,
    NodeAutonomyRecord, NodeRunResult, NodeRunner,
};
pub use canonicalizer::{
    BranchStatusReport, CanonicalAdvanceOutcome, CanonicalAdvanceResult, Canonicalizer,
    CanonicalizerStore, CausalLink, GitPublicationPolicy, PromotionEvent, PromotionMode,
    PublicationProfile,
};
pub use challenger::{
    ChallengeReport, ChallengeReportStore, ChallengeSubmission, ChallengerEngine, ChallengerOutcome,
};
pub use claim_lease::{ClaimLease, ClaimLeaseRequest, ClaimLeaseStore, LeaseDecision, SlotKind};
pub use composition::{
    CompositionCandidate, CompositionEngine, CompositionProof, CompositionProofStore,
    CompositionResult, CompositionVerdict,
};
pub use context_builder::{
    validate_agent_surface_policy, validate_agent_surface_policy_for_role,
    validate_capability_request, BoundedContextProjection, ContextBuilder, ContextVisibilityPolicy,
    HeldOutTestCase, LedgerSliceSummary, PdkSession, ProjectionInput, FORBIDDEN_AGENT_CAPABILITIES,
    FORBIDDEN_AGENT_PATH_PREFIXES,
};
pub use decision::{Decision, DecisionEngine, DecisionOutcome};
pub use economics::{
    EconomicLedger, Engagement, EngagementParams, NodeAccount, ProjectAccount, WORK_PER_USD,
};
pub use error::{Result, VwlError};
pub use escalation::{
    EscalationEngine, EscalationReasonCode, EscalationRequest, EscalationResolution,
    EscalationStatus, EscalationStore, HumanDecision, HumanDecisionInput, HumanEscalation,
    ResumeToken,
};
pub use factory::{
    pick_action, round_robin_order, Action, Challenge, ChangeProfile, FactoryState, FactoryStatus,
    FactoryStore, GateDefinition, GateRunResult, GatesManifest, NodeActivity, RiskLevel,
    RiskProfile, ShadowTrafficContract, TestIntegrityGate, VerificationPlan, VerifierArtifact,
    WiringGate,
};
pub use factory_scope::{
    admits, AdmittedBy, Lineage, NewAutonomousClaims, ScopeRecord, ScopeSelector, ScopeState,
    ScopeStatus, ScopeStore,
};
pub use git::{GitInspector, GitRepoInfo};
pub use github::{
    resolve_github_token, GithubClient, GithubComment, GithubIssue, GithubSyncSummary, GithubUser,
};
pub use graph::{Claim, DependencyKind, TaskDependency, TaskGraph};
pub use harness_refresh::{
    HarnessRefreshEngine, HarnessRefreshOptions, HarnessRefreshReport, RefreshHarnessTarget,
    RefreshNodeRole, DEVELOPER_GATES_RULE,
};
pub use host_provenance::HostProvenance;
pub use identity::{
    verify_signature, NodeCredential, NodeKeypair, ProjectCredential, SignedObject,
};
pub use incident::{
    evaluate_node_rep_impact, ContainmentEvent, ContainmentStrategy, IncidentFrontierEngine,
    IncidentRecord, IncidentState, ObligationAssessment, RepairBarrier, RestorationClocks,
    SkillContribution, SlaMetric, ValidatorObligation, WaveProcessingOutcome,
};
pub use independence::{IndependencePolicy, NodeHostInfo};
pub use independent_verifier::{
    reconcile_decision, IndependentReconciliation, IndependentVerdict,
    IndependentVerificationInput, IndependentVerifier,
};
pub use intake::{
    DeveloperDerivedContract, GithubIssueSnapshot, IntakeEvent, IntakeOutcome, IntakeRecord,
    IntakeSlotState, IntakeSlotStatus, IntakeStage, IntakeStatus, IntakeStore, SpecRecord,
    TriageRecord, TriageRouting, DERIVED_BY_DEVELOPER, INTAKE_ID_PREFIX, PROJECTION_LABEL,
    PROJECTION_MARKER, SPEC_SLOT_PREFIX, TRIAGE_SLOT_PREFIX,
};
pub use ledger::LocalLedger;
pub use market::{Offer, ProjectManifest, Role};
pub use observability::{
    AuditSummary, CustomerCapability, CustomerLedgerProjection, CustomerPrincipal, CustomerRole,
    ExecutionView, LedgerProjector, LedgerTarget, SourceSnippet, SupportBundle,
    SupportBundlePreview, SupportBundler, SupportLevel, SupportScope, TraceStage, WhyExplanation,
    WorkUnitView,
};
pub use pages::{
    BridgeRequest, BridgeResponse, GithubAuthResolver, GithubLoginSession, NodeSummary,
    PagesBridge, PagesConfig, PagesInstallOptions, PagesInstallResult, PagesInstaller,
    PagesManifest, RepoPagesProjection, VWL_PAGES_TEMPLATE_VERSION,
};
pub use project_repo::{parse_remote_url, ProjectRepo, ProjectRepoResolution, ProjectRepoSource};
pub use proof::{
    Proof, ProofEvidence, ProofPremises, ProofType, Verdict, VerificationPlane, VisibilityProfile,
};
pub use protocol_profile::{
    ActivationState, CompatibilityVerdict, CryptoSuiteVersion, NodeProtocolCapabilities,
    PolicyPackageRef, ProtocolProfile,
};
pub use provenance::{
    assert_independent_executions, AIExecutionProvenance, ExecutionProvenanceStore,
    HarnessCapabilityMatrix, HarnessInfo, ModelProvenance, ProviderProvenance, ReasoningProvenance,
    UNKNOWN_PROVENANCE,
};
pub use queues::{
    IngestOutcome, ObjectKind, ObjectProvenance, OriginType, QueueItemStatus, QueueKind,
    TypedQueueItem, TypedQueueStore,
};
pub use readiness::{
    AutonomyMode, CapabilityScope, DoctorEngine, DoctorReport, DoctorStatus, EconomicProfile,
    ExistingGithubResource, ExistingGithubState, GitHubIacPlan, GitHubPrincipal, GithubIacPlanner,
    IacAction, IacApplyReport, IacDisposition, IacDriftItem, InitOptions, InitPipeline, InitResult,
    ProjectBindings, ReadinessPredicate, SecurityConfirmation,
};
pub use receipt_verifier::{
    ReceiptExpectation, ReceiptQuarantineStore, ReceiptSecurityEvent, ReceiptVerdictKind,
    ReceiptVerificationResult, ReceiptVerifier,
};
pub use regression::{
    CausalNode, GitWorktreeProbeEvaluator, ProbeAction, ProbeEvaluator, ProbeOutcome, ProbeResult,
    RegressionAttribution, RegressionAttributionClass, RegressionAttributionProof, RegressionProbe,
    RegressionReproduction, RegressionSearchConfig, RegressionStore, RegressionTest,
    RegressionValidator, SEARCH_STRATEGY_VERSION,
};
pub use regression_chain::{
    CrossReference, Regression, RegressionIntake, RegressionSignal, RegressionSignalSource,
    RegressionStatus, RepairSpec, SubmitOutcome, TriageDecision,
    TriageResult as RegressionChainTriageResult,
};
pub use replay::{ReplayEngine, ReplayState};
pub use repometer::{
    Attribution, AttributionConfidence, ImpactAssessment, ImpactGraph, ImpactState, Outcome,
    OutcomeSeverity, OutcomeType, RepometerEngine, RepometerMetrics,
};
pub use role_plan::{
    EvidenceClass, LedgerVerificationReport, LedgerVerifier, PolicyPackageRegistry,
    ProjectPolicyExtensionConfig, RolePlan, RolePlanExtension, RoleStep, RoleStepEntry,
    RoleWorkLedger, RoleWorkLedgerStore, SignedBasePolicyPackage, StepRequirement, WaiverRecord,
};
pub use runtime_crypto::{
    assert_signing_and_encryption_domain_separation, EncryptedPayload, EncryptionKeypair,
    EpochRotationRecord, KeyDomain, KeyEnvelope, KeyEnvelopeRecipient, PdkEpochManager,
    ProjectDataKey,
};
pub use runtime_ledger::{
    CheckpointRecovery, LedgerSegment, RuntimeCheckpoint, RuntimeLedgerStore, SegmentEventInput,
    VerifiedSegmentRecord,
};
pub use sandbox::{
    GitPublicationMode, NetworkPolicy, SandboxDriver, SandboxProfile, TreeStabilityGuard,
    SCRUBBED_SENSITIVE_ENV_VARS,
};
pub use semantic_proof::{
    ChangedBehaviorItem, GroundingOutcome, GroundingReport, RequirementMapping, SemanticConclusion,
    SemanticProof, SemanticProofGroundingChecker, SemanticProofStore,
};
pub use skills::{install_skill, list_skills, SkillDef, SKILLS};
pub use supervisor::{
    compute_workspace_tree_digest, evaluate_receipt_claims, ExecutionReceipt, ExecutionSupervisor,
    ReceiptClaimEvaluation, ReceiptStore, SupervisorConfig, RECEIPT_SCHEMA_VERSION,
};
pub use task::{SkepticReviewVerdict, Task, TaskSkeptic};
pub use taxonomy::{
    ExecutionIdentity, Mode, NodeProfile, NodeRegistryStore, NodeResolutionRequest, ScopeHierarchy,
    ValidatorRole,
};
pub use telemetry::{
    contains_raw_secret, sanitize_telemetry_arg, AssociationRelation, CapabilityKind,
    CapabilityOutcome, CapabilityUse, CostValue, DimensionMetric, ExecutionRecipe, McpUseRecord,
    SkillUseRecord, TelemetryMetricsSummary, TelemetryProjector, TelemetryScope, TelemetryStore,
    TelemetryValue, ToolUseRecord, ASSOCIATION_DISCLAIMER,
};
pub use triage::{
    IssueIntakeProof, IssueIntakeProofStore, TriageEngine, TriageInput, TriageOutcome, TriageResult,
};
pub use validation_slots::{
    status as validation_slot_status, submit as submit_validation_slot, AssuranceLevel, SlotClaim,
    SlotState, SlotStatus, SlotStatusEntry, ValidationSlotSet, ValidationVerdict,
};
pub use wake::{
    recheck_in_claim, PendingWake, ScheduleWindow, WakeEvent, WakeOutcome, WakeSource, WakeStore,
};
pub use work_unit::{CommitEntry, WorkUnit};
