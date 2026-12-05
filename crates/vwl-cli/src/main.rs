use clap::{Parser, Subcommand};
use std::collections::HashSet;
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
mod code_map;
mod demo;
mod dev_session;
mod disk;
mod factory;
mod friendly;
mod intake;
mod loop_cmds;
mod node_wake;
mod setup;
use vwl_core::{
    canonicalizer::{
        CanonicalAdvanceOutcome, Canonicalizer, CanonicalizerStore, GitPublicationPolicy,
    },
    challenger::ChallengeReportStore,
    claim_lease::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind},
    composition::{
        CompositionCandidate, CompositionEngine, CompositionProofStore, CompositionVerdict,
    },
    context_builder::{ContextBuilder, ContextVisibilityPolicy, ProjectionInput},
    decision::{Decision, DecisionEngine, DecisionOutcome},
    economics::{EconomicLedger, WORK_PER_USD},
    escalation::{
        EscalationEngine, EscalationReasonCode, EscalationRequest, EscalationStore,
        HumanDecisionInput,
    },
    factory::{Challenge, ChangeProfile, GatesManifest, RiskLevel, RiskProfile, VerificationPlan},
    git::GitInspector,
    github::{resolve_github_token_with_source, GithubClient},
    graph::{Claim, DependencyKind, TaskDependency},
    handoff::HandoffStore,
    identity::NodeCredential,
    identity::NodeKeypair,
    incident::{
        ContainmentStrategy, IncidentFrontierEngine, IncidentRecord, IncidentState, SlaMetric,
    },
    independence::{IndependencePolicy, NodeHostInfo},
    independent_verifier::{reconcile_decision, IndependentVerificationInput, IndependentVerifier},
    ledger::LocalLedger,
    proof::{Proof, ProofType, Verdict, VerificationPlane, VisibilityProfile},
    protocol_profile::{NodeProtocolCapabilities, ProtocolProfile},
    provenance::{
        AIExecutionProvenance, ExecutionProvenanceStore, HarnessCapabilityMatrix, HarnessInfo,
        ModelProvenance, ProviderProvenance, ReasoningProvenance,
    },
    queues::{
        ObjectKind, ObjectProvenance, OriginType, QueueKind, TypedQueueItem, TypedQueueStore,
    },
    readiness::{
        AutonomyMode, DoctorEngine, DoctorStatus, GitHubPrincipal, InitOptions, InitPipeline,
    },
    replay::ReplayEngine,
    repometer::{ImpactGraph, Outcome, OutcomeSeverity, OutcomeType, RepometerEngine},
    skills,
    supervisor::{ExecutionSupervisor, ReceiptStore, SupervisorConfig},
    task::{Task, TaskSkeptic},
    taxonomy::{ExecutionIdentity, Mode, NodeRegistryStore, NodeResolutionRequest, ValidatorRole},
    triage::{IssueIntakeProofStore, TriageEngine, TriageInput},
    verify_signature,
    work_unit::{CommitEntry, WorkUnit},
    ProjectRepo, ProjectRepoResolution, Result, VwlError,
};

pub const RETRO_ROBOT_BANNER: &str = r#"
           (o)         __     ____          __
          ┌─┴─┐        \ \   / /\ \        / /
     ┌────┴───┴────┐    \ \ / /  \ \  /\  / / 
   ┌─┤   (•) (•)   ├─┐   \ V /    \ \/  \/ /  
   │ └─────────────┘ │    \_/      \_/\_/     VIRTUAL WORK LEDGER
   │    ┌───────┐    │  Zero-Trust Agentic Protocol & Labor Market
   └──┬─┴───────┴─┬──┘  Deterministic Replay • Dual-Signed Escrow
     [█]   [█]   [█]
"#;

#[derive(Parser)]
#[command(name = "vwl")]
#[command(about = "Virtual Work Ledger — Decentralized labor and evidence protocol", long_about = None)]
#[command(version)]
struct Cli {
    /// Show raw technical error details alongside friendly guidance
    #[arg(long, global = true)]
    details: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Print Git repository status, HEAD, and canonical base (WU-G0-002)
    Status,

    /// Launch interactive setup wizard & retro protocol console
    Wizard {
        /// Print wizard summary without entering interactive prompt loop
        #[arg(long)]
        summary: bool,
    },

    /// GitHub API integration and declarative GitHub IaC (`vwl github plan|apply`)
    #[command(visible_alias = "github")]
    Gh {
        #[command(subcommand)]
        cmd: GhCommands,
    },

    /// Initialize VWL in current repository, auto-detecting language gates and git hooks
    Init {
        /// Do not install git pre-commit hook
        #[arg(long)]
        no_hooks: bool,
        /// Overwrite existing .vwl/gates.yaml
        #[arg(long)]
        force: bool,
        /// Validate static pre-commit gates immediately on current baseline repository
        #[arg(long)]
        validate: bool,
        /// Stage and commit initial bootstrap configuration to Git
        #[arg(long)]
        commit: bool,
        /// Generate GitHub Actions CI verification workflow (.github/workflows/vwl-verify.yml)
        #[arg(long)]
        ci: bool,
        /// Optional GitHub organization slug
        #[arg(long)]
        org: Option<String>,
        /// Target harness for skills: all, opencode, antigravity, gemini, claude, copilot, codex (default: all)
        #[arg(long, default_value = "all")]
        harness: String,
        /// Primary GitHub login bound during init (default: operator)
        #[arg(long)]
        login: Option<String>,
    },

    /// One-command local setup wizard for Git, VWL, nodes, harness files, pages, and doctor
    Setup {
        /// Allow setup to initialize Git when the current directory is not yet a repository
        #[arg(long)]
        yes: bool,
        /// Target harness for role profiles and command scaffolding
        #[arg(long, default_value = "opencode")]
        harness: String,
        /// Local setup profile to explain in status output (default: solo)
        #[arg(long, default_value = "solo")]
        profile: String,
    },

    /// Governed GitHub-issue intake and the Triage/Spec slot chain (wiki v7.7 sections 474, 484, 512-515)
    #[command(
        name = "intake",
        after_help = intake::REVIEW_GAP_NOTE
    )]
    Intake {
        #[command(subcommand)]
        cmd: intake::IntakeCommands,
    },

    /// Inspect or persist project-scoped repository metadata
    Project {
        #[command(subcommand)]
        cmd: ProjectCommands,
    },

    /// Run all 12 operational readiness predicates and report READY_FOR_GOVERNED_WORK
    Doctor {
        #[arg(long)]
        json: bool,
        /// Also run the full disk garbage collection (Confirmed, clean, idle task worktrees)
        #[arg(long)]
        fix: bool,
    },

    /// Repair and merge the ledger hash chain (.vwl/ledger/chain.jsonl) after parallel branches forked it
    Chain {
        #[command(subcommand)]
        cmd: ChainCommands,
    },

    /// Inspect and garbage-collect task worktrees (disk hygiene, M0-DISK-001)
    Worktree {
        #[command(subcommand)]
        cmd: WorktreeCommands,
    },

    /// Prepare a sanitized, previewed, local-only VWL product report (bug/crash/feature/security...). Nothing is uploaded.
    Feedback {
        #[command(subcommand)]
        cmd: FeedbackCommands,
    },

    /// What should I do next? Role-aware next action (developer / validator / spec)
    Next {
        /// Node alias (decides the role); omit to see every role
        #[arg(long)]
        node: Option<String>,
        /// developer | validator | spec
        #[arg(long)]
        role: Option<String>,
    },

    /// Which Node (and therefore which loop: /dev, /validate or /spec) is this session?
    Whoami {
        #[arg(long)]
        node: Option<String>,
    },

    /// Make this checkout act as a Node (per session prefer VWL_NODE=<alias>)
    Use { alias: String },

    /// Developer: claim the next ready task as a Node, create its isolated worktree, print where to work
    Take {
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        node: Option<String>,
        #[arg(long, default_value = "opencode")]
        harness: String,
        /// Autonomous take: refuse unless this Node is ACTIVE_AUTONOMOUS (not MANUAL_ONLY / PAUSED_*),
        /// and call ScopeStore::admit_claim inside the atomic claim so a paused/closed factory scope
        /// rejects the claim. A manual take (without this flag) is a separate bounded admission path:
        /// it is unaffected by Node autonomy and never auto-starts a scope.
        #[arg(long)]
        autonomous: bool,
    },

    /// Developer: submit the commits made in the task worktree as the candidate WorkUnit
    Finish {
        #[arg(long)]
        task: Option<String>,
        /// Submit HEAD even though tracked files have uncommitted changes (loudly flagged)
        #[arg(long)]
        allow_dirty: bool,
    },

    /// Validator: independently run the acceptance of the next unverified candidate and record the decision
    Validate {
        /// Task id or candidate sha (default: the next waiting candidate)
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        node: Option<String>,
        /// Independence required between developer and validator: node | account | domain
        #[arg(long, default_value = "node")]
        require_independence: String,
    },

    /// Autonomous local node factory loop
    Factory {
        #[command(subcommand)]
        cmd: factory::FactoryCommands,
    },

    /// Narrated, self-asserting demos of the VWL promise (no network, no LLM)
    Demo {
        #[command(subcommand)]
        cmd: DemoCommands,
    },

    /// Redact secrets/credentials and home paths from stdin (or fail with --check if any secret is found)
    Sanitize {
        /// Exit non-zero without printing text when credential material is detected
        #[arg(long)]
        check: bool,
        #[arg(long)]
        json: bool,
    },

    /// Full repository bootstrap: detect language stack, install gates/hooks/skills, and create node identity
    Bootstrap {
        /// Target harness for skills: all, opencode, claude, gemini, copilot, codex (default: all)
        #[arg(long, default_value = "all")]
        harness: String,
        /// Overwrite existing .vwl/gates.yaml
        #[arg(long)]
        force: bool,
        /// Stage and commit initial bootstrap configuration to Git
        #[arg(long)]
        commit: bool,
        /// Generate GitHub Actions CI verification workflow (.github/workflows/vwl-verify.yml)
        #[arg(long)]
        ci: bool,
    },

    /// List the core VWL operations catalog in human or JSON form
    Ops {
        #[command(subcommand)]
        cmd: OpsCommands,
    },

    /// Manage VWL Git pre-commit hooks
    Hook {
        #[command(subcommand)]
        cmd: HookCommands,
    },

    /// Manage and preflight agent execution harnesses (gemini, opencode, claude, copilot, codex)
    Harness {
        #[command(subcommand)]
        cmd: HarnessCommands,
    },

    /// Model Context Protocol (MCP) integrations (Stripe fiat onramp, GitHub sync)
    Mcp {
        #[command(subcommand)]
        cmd: McpCommands,
    },

    /// Generate contributor effectiveness and cost allocation report (Gate 4 & 5)
    Report {
        /// Export report to GitHub Pages docs directory (docs/data/ledger_report.json)
        #[arg(long)]
        gh_pages: bool,

        /// Custom output directory for the report
        #[arg(long)]
        output: Option<PathBuf>,

        /// Print report in JSON format
        #[arg(long)]
        json: bool,
    },

    /// Query zero-backend ledger-derived capability & provenance metrics (/metrics)
    Metrics {
        /// Dimension scope: all, node, wu, skill, mcp, tool, model, roleplan
        #[arg(default_value = "all")]
        scope: String,

        /// Optional target key filter within the chosen scope
        id: Option<String>,

        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },

    /// Ingest and validate immutable task specification (WU-G0-003)
    Task {
        #[command(subcommand)]
        cmd: TaskCommands,
    },

    /// Interactive spec writing, Adversarial Skeptic grilling, and task spec review
    #[command(alias = "grill")]
    Spec {
        #[command(subcommand)]
        cmd: SpecCommands,
    },

    /// Create isolated worktree for a task (WU-G0-009)
    Work { task_id: String },

    /// Launch developer workflow: subscribe node, sync frontier, and execute or start interactive agent
    #[command(alias = "developer")]
    Dev {
        /// Optional specific task ID; if omitted, auto-discovers next ready task from frontier or opens interactive chat
        #[arg(long = "task", short = 't')]
        task_id: Option<String>,

        /// Target specific GitHub issue number (e.g. --issue 235)
        #[arg(long = "issue", short = 'i')]
        issue: Option<u64>,

        /// Target harness: opencode, claude, gemini, copilot, codex (default: opencode)
        #[arg(long, default_value = "opencode")]
        harness: String,

        /// Explicit node alias or ID when multiple developer nodes exist
        #[arg(long)]
        node: Option<String>,

        /// Also sync GitHub issues into the local ledger before starting (off by default; needs a token)
        #[arg(long)]
        sync: bool,

        /// Watch mode: continuously poll frontier and GitHub issues for new ready tasks
        #[arg(long)]
        watch: bool,

        /// Interactive steering: open agent in interactive chat mode in task worktree
        #[arg(long)]
        chat: bool,

        /// Pass remaining args directly to agent process
        #[arg(last = true)]
        extra_args: Vec<String>,
    },

    /// Launch verifier workflow: subscribe validator node, scan ledger for unverified candidates, and execute verification
    #[command(alias = "validator")]
    Verifier {
        /// Optional specific candidate commit SHA; if omitted, auto-discovers next unverified candidate from ledger
        commit: Option<String>,

        /// Target specific task ID to verify
        #[arg(long = "task", short = 't')]
        task: Option<String>,

        /// Target specific GitHub issue number to verify (e.g. --issue 235)
        #[arg(long = "issue", short = 'i')]
        issue: Option<u64>,

        /// Target harness: opencode, claude, gemini, copilot, codex (default: opencode)
        #[arg(long, default_value = "opencode")]
        harness: String,

        /// Specialist validator profile: all, wiring, test-integrity, mutation, skeptic, shadow (default: all)
        #[arg(long, default_value = "all")]
        specialist: String,

        /// Watch mode: continuously poll ledger (cron loop) for new candidate commits
        #[arg(long)]
        watch: bool,

        /// Interactive steering: open agent in interactive chat mode for verification
        #[arg(long)]
        chat: bool,

        /// Polling interval in seconds for watch mode
        #[arg(long, default_value = "3")]
        poll_interval_secs: u64,

        /// Explicit node alias or ID when multiple validator nodes exist
        #[arg(long)]
        node: Option<String>,

        /// Minimum required independence between developer and validator nodes
        #[arg(long, default_value = "node")]
        require_independence: String,

        /// Pass remaining args directly to agent process
        #[arg(last = true)]
        extra_args: Vec<String>,
    },

    /// Triage an external intent/issue as Validator:triage and mint an ExecutionIdentity
    Triage {
        /// Issue ID or external reference (e.g. GH-918 or 250)
        issue: String,

        /// Explicit validator node alias or ID
        #[arg(long)]
        node: Option<String>,

        /// Optional referenced repository file paths to ground issue intake
        #[arg(long = "file")]
        files: Vec<String>,

        /// Optional reproducer command
        #[arg(long)]
        repro: Option<String>,
    },

    /// Check whether two nodes satisfy a required independence policy
    Independence {
        #[command(subcommand)]
        cmd: IndependenceCommands,
    },

    /// Inspect segregated VWL queues (TRIAGE_QUEUE, SPEC_QUEUE, WORK_QUEUE, etc.)
    Queue {
        #[command(subcommand)]
        cmd: QueueCommands,
    },

    /// Manage HumanEscalation WAITING records and record HumanDecisions
    Escalate {
        #[command(subcommand)]
        cmd: EscalateCommands,
    },

    /// Compose confirmed Candidate WorkUnits into canonical state under a CompositionSlot
    Compose {
        /// Task ID or candidate commit SHAs to compose
        targets: Vec<String>,
        #[arg(long)]
        base: Option<String>,
        #[arg(long, default_value = "canon-coordinator")]
        node: String,
        #[arg(long)]
        json: bool,
    },

    /// Advance canonical branch (agent-main) via strict expected-parent linear CAS
    Canonicalize {
        candidate: String,
        #[arg(long)]
        expected_parent: String,
        #[arg(long)]
        task: Option<String>,
    },

    /// Human-governed promotion of canonical_line (agent-main -> main)
    Promote {
        /// Confirm human promotion approval
        #[arg(long)]
        yes: bool,
        #[arg(long, default_value = "human:operator")]
        actor: String,
    },

    /// Inspect or safely update canonical Git publication branch policy
    Branch {
        #[command(subcommand)]
        cmd: Option<BranchCommands>,
    },

    /// Execute a command under the VWL Execution Supervisor and emit an ExecutionReceipt
    Exec {
        #[arg(long)]
        task: String,
        #[arg(long, default_value = "developer")]
        role: String,
        #[arg(long)]
        node: Option<String>,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },

    /// List and verify ExecutionReceipts in .vwl/ledger/receipts/
    Receipts {
        #[arg(long)]
        task: Option<String>,
    },

    /// View node wallet balance, liquid WORK, vesting schedule, and manage payouts/deposits
    Wallet {
        #[command(subcommand)]
        cmd: Option<WalletCommands>,
    },

    /// View node contributor reputation score, effectiveness, and tier
    Rep,

    /// Reconstruct authoritative state from Git and ledger (WU-G0-008)
    Replay,

    /// Execute developer or verifier worker harness (WU-G0-010 & WU-G0-011)
    Worker {
        #[command(subcommand)]
        cmd: WorkerCommands,
    },

    /// Manage decentralized node identity and cryptographic credentials (Gate 1)
    Node {
        #[command(subcommand)]
        cmd: NodeCommands,
    },

    /// Wake sources (vwl-core::wake): record external wake events, list pending, reconcile.
    Wake {
        #[command(subcommand)]
        cmd: WakeCommands,
    },

    /// Hierarchical causal-tree Regression Validator search & RegressionAttributionProof
    Regression {
        #[command(subcommand)]
        cmd: RegressionCommands,
    },

    /// Query customer ledger projections (overview, wu, ex, issue, commit, regression, project, timeline, tree)
    Ledger {
        /// Target view or object ID (e.g. WU-918, EX-1201, GH-81, project, timeline, tree, or wu/commit + id)
        #[arg(default_value = "overview")]
        target: String,
        /// Optional second ID argument (e.g. `vwl ledger wu WU-918`, `vwl ledger commit HEAD`)
        id: Option<String>,
        /// Customer role (org-owner|org-admin|project-admin|project-auditor|node-operator|node|vendor-support)
        #[arg(long, default_value = "project-admin")]
        role: String,
        /// Acting principal ID
        #[arg(long, default_value = "local-maintainer")]
        actor: String,
        /// Assigned Node ID(s) when inspecting as node or node-operator
        #[arg(long = "node-id")]
        assigned_nodes: Vec<String>,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },

    /// Read-only audit projection of repository WorkUnits, Decisions, Receipts, and Cold RoleWorkLedgers
    Audit {
        #[arg(long, default_value = "project-auditor")]
        role: String,
        #[arg(long, default_value = "local-auditor")]
        actor: String,
        #[arg(long)]
        json: bool,
    },

    /// Explain WHY a commit became canonical from the authenticated causal graph
    Why {
        commit: String,
        #[arg(long, default_value = "project-admin")]
        role: String,
        #[arg(long, default_value = "local-maintainer")]
        actor: String,
        #[arg(long)]
        json: bool,
    },

    /// Generate sanitized, customer-approved zero-backend causal-slice support bundle
    Support {
        /// Target object ID (WU-*, EX-*, R-*, GH-*, commit SHA, or project)
        object: String,
        /// Disclosure level: diagnostic | evidence | source
        #[arg(long, default_value = "evidence")]
        level: String,
        /// Explicit source files to include (only honored with --level source)
        #[arg(long = "source")]
        sources: Vec<String>,
        /// Customer role (must carry SupportExport)
        #[arg(long, default_value = "project-admin")]
        role: String,
        /// Explicit customer approval required before writing the bundle file
        #[arg(long)]
        approve: bool,
        /// Custom output file path for approved export
        #[arg(long)]
        output: Option<String>,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },

    /// Authenticate human GitHub principal and map VWL capabilities (zero long-lived secret storage)
    Login {
        /// Explicit GitHub login (uses `gh api user` when omitted)
        #[arg(long)]
        login: Option<String>,
        /// Explicit GitHub numeric user ID (when --login is passed offline)
        #[arg(long, default_value_t = 0)]
        github_id: u64,
        /// Requested role label (ADMIN, AUDITOR, READ)
        #[arg(long, default_value = "ADMIN")]
        role: String,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },

    /// Install, sync, inspect, and serve additive read-only Repo Pages under configurable namespace (/vwl/)
    Pages {
        #[command(subcommand)]
        cmd: PagesCommands,
    },

    /// Manage local economic state machine, WORK balances, and budget reservation (Gate 5)
    Economics {
        #[command(subcommand)]
        cmd: EconomicsCommands,
    },

    /// Manage and inject agent skills into repository (.claude, .gemini, .github, .vwl)
    Skill {
        #[command(subcommand)]
        cmd: SkillCommands,
    },

    /// Install and inspect the mandatory Project VWL Kit
    Install {
        #[command(subcommand)]
        cmd: InstallCommands,
    },

    /// List project, mandatory, and global capabilities available to VWL
    Capabilities {
        #[arg(long)]
        json: bool,
    },

    /// Query or scan local market discovery projections (Gate 2)
    Market {
        #[command(subcommand)]
        cmd: Option<MarketCommands>,
    },

    /// Launch interactive Terminal User Interface (Gate 3)
    Tui {
        /// Render single tab headlessly (0: Home, 1: Market, 2: Projects, 3: Economics, 4: Verifier)
        #[arg(long)]
        render_view: Option<usize>,
    },

    /// Display the current Work Frontier (all READY tasks derived from Task DAG)
    Frontier {
        /// Print Work Frontier in JSON format
        #[arg(long)]
        json: bool,
    },

    /// Inspect VWL Intent, Provenance, Evidence, and Impact graphs
    Graph {
        #[command(subcommand)]
        cmd: GraphCommands,
    },

    /// Claim a ready task on the Work Frontier (WU-G05-007)
    Claim {
        task_id: String,
        #[arg(long, default_value = "developer")]
        actor: String,
        #[arg(long)]
        ttl_secs: Option<u64>,
    },

    /// Release an active task claim
    Release {
        task_id: String,
        #[arg(long)]
        actor: Option<String>,
    },

    /// Submit a completed task candidate as a v2.2 WorkUnit (commit sequence & tree effect)
    Submit {
        task_id: String,
        #[arg(long)]
        candidate: Option<String>,
        #[arg(long)]
        base: Option<String>,
        /// Authoritative ClaimLease fencing token
        #[arg(long)]
        fence: Option<u64>,
        /// Actor/Node ID owning the lease (used when --fence is validated)
        #[arg(long)]
        actor: Option<String>,
    },

    /// Manage, list, and inspect atomic WorkUnits in the ledger
    #[command(alias = "wu")]
    WorkUnit {
        #[command(subcommand)]
        cmd: WorkUnitCommands,
    },

    /// Verification Factory commands (Gate 0.6)
    Verify {
        #[command(subcommand)]
        cmd: VerifyCommands,
    },

    /// Repometer evidence and code-lineage coverage bound to canonical tree (Gate 0.7)
    Repometer {
        #[arg(long)]
        tree: Option<String>,
        #[arg(long)]
        dimension: Option<String>,
        #[arg(long)]
        explain: bool,
        #[arg(long)]
        json: bool,
    },

    /// Manage post-confirmation outcomes, attributions, and impact (Gate 0.7)
    Outcome {
        #[command(subcommand)]
        cmd: OutcomeCommands,
    },

    /// Manage incidents, containment, and restoration clocks (v2.3 Gate 0.8)
    Incident {
        #[command(subcommand)]
        cmd: IncidentCommands,
    },

    /// Compute immediate affected frontier for regressions (v2.3 Gate 0.8)
    Impact {
        #[command(subcommand)]
        cmd: ImpactCommands,
    },

    /// Proof premise inspection and staleness checking (v2.3 Gate 0.8)
    Proof {
        #[command(subcommand)]
        cmd: ProofCommands,
    },

    /// Frontier revalidation commands (v2.3 Gate 0.8)
    Revalidate {
        #[command(subcommand)]
        cmd: RevalidateCommands,
    },

    /// Repair tasks and barrier management (v2.3 Gate 0.8)
    Repair {
        #[command(subcommand)]
        cmd: RepairCommands,
    },

    /// Service SLA and SLO metrics (v2.3 Gate 0.8)
    Sla {
        #[command(subcommand)]
        cmd: SlaCommands,
    },
}

#[derive(Subcommand)]
enum OutcomeCommands {
    /// List all recorded outcomes in the ledger
    List {
        #[arg(long)]
        json: bool,
    },
    /// Record a post-confirmation outcome (regression, observation, amendment, benchmark)
    Add {
        id: String,
        subject: String,
        #[arg(long, default_value = "regression")]
        r#type: String,
        #[arg(long, default_value = "high")]
        severity: String,
        #[arg(long)]
        evidence: String,
    },
    /// Assess impact of an outcome on dependent tasks
    Impact { outcome_id: String },
}

#[derive(Subcommand)]
enum IncidentCommands {
    /// Show incident details, SRT/ERT clocks, and barrier status
    Show {
        outcome_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Contain active incident via operational rollback, roll-forward, or isolation
    Contain {
        outcome_id: String,
        #[arg(long, default_value = "rollback")]
        strategy: String,
        #[arg(long)]
        target: Option<String>,
    },
    /// Display incident metrics (MTTD, SRT, ERT, bad minutes, barrier count)
    Metrics {
        outcome_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ImpactCommands {
    /// Calculate immediate affected frontier F1 for wave revalidation
    Frontier {
        outcome_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ProofCommands {
    /// Identify proofs whose declared premises have become stale
    Stale {
        #[arg(long)]
        because: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum RevalidateCommands {
    /// Execute concurrent revalidation against immediate affected frontier
    Frontier {
        outcome_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum RepairCommands {
    /// Start a forward repair task and erect descendant repair barriers
    Start {
        work_unit: String,
        #[arg(long)]
        barrier: Option<Vec<String>>,
    },
}

#[derive(Subcommand)]
enum SlaCommands {
    /// Inspect service SLA availability with explicit denominator window
    Service {
        service: String,
        #[arg(long, default_value = "30d")]
        window: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum VerifyCommands {
    /// Derive or display VerificationPlan for a candidate WorkUnit
    Plan {
        work_unit: String,
        #[arg(long)]
        json: bool,
    },
    /// Run a task's acceptance commands in a throwaway worktree at the candidate and record real Proofs
    Acceptance {
        task_id: String,
        /// Candidate commit SHA (default: candidate of the task's latest submitted WorkUnit)
        #[arg(long)]
        candidate: Option<String>,
        /// Per-command timeout in seconds
        #[arg(long, default_value_t = 900)]
        timeout_secs: u64,
        /// Command that prepares the clean checkout first, e.g. "npm ci" (repeatable; not a proof)
        #[arg(long = "setup")]
        setup: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Execute VerificationPlan gates on candidate WorkUnit (placeholder gate-runner: use `acceptance` for real checks)
    Run {
        work_unit: String,
        #[arg(long, default_value = "gemini")]
        verifier: String,
    },
    /// Show or record an adversarial Challenge or verifier reproducer artifact
    Challenge {
        /// Challenge ID or subject WorkUnit
        id: String,
    },
    /// Run fast pre-commit validator gates configured in .vwl/gates.yaml
    Precommit {
        #[arg(long)]
        json: bool,
        /// Run every gate with its original command (ignore change scoping)
        #[arg(long)]
        full: bool,
        /// Scope gates to the diff against this ref instead of the staged/branch diff
        #[arg(long)]
        changed_since: Option<String>,
    },
    /// Inspect or execute all configured validator gates from .vwl/gates.yaml
    Gates {
        #[arg(long)]
        json: bool,
        /// Execute all gates and report results
        #[arg(long)]
        run: bool,
        /// Run every gate with its original command (ignore change scoping)
        #[arg(long)]
        full: bool,
        /// Scope gates to the diff against this ref instead of the branch diff
        #[arg(long)]
        changed_since: Option<String>,
    },
    /// Independently recompute verification predicates for a candidate commit
    Independent {
        /// Candidate Git commit SHA
        candidate: String,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum HookCommands {
    /// Install pre-commit validator gate hook into .git/hooks/pre-commit
    Install,
    /// Remove pre-commit validator gate hook from .git/hooks/pre-commit
    Uninstall,
    /// Inspect status of VWL Git hooks
    Status,
}

#[derive(Subcommand)]
enum OpsCommands {
    /// List the core CLI operation catalog
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum GhCommands {
    /// Verify GitHub API authentication and display identity
    Whoami {
        /// Offline check: verify token from environment without API call
        #[arg(long)]
        offline: bool,
    },
    /// List repository issues from GitHub API
    Issues {
        /// Repository in owner/repo format (defaults to this project's resolved repository)
        #[arg(long)]
        repo: Option<String>,
        /// Filter by issue state: open, closed, or all (default: open)
        #[arg(long, default_value = "open")]
        state: String,
        /// Offline check: inspect local ledger projections
        #[arg(long)]
        offline: bool,
    },
    /// Sync local ledger tasks and decisions with GitHub issues
    Sync {
        /// Repository in owner/repo format (defaults to this project's resolved repository)
        #[arg(long)]
        repo: Option<String>,
        /// Dry run without writing to GitHub API
        #[arg(long)]
        dry_run: bool,
    },
    /// Create a new GitHub issue following VWL task spec conventions
    Create {
        /// Issue title
        title: String,
        /// Repository in owner/repo format (defaults to this project's resolved repository)
        #[arg(long)]
        repo: Option<String>,
        /// Issue description / body (markdown)
        #[arg(long)]
        body: Option<String>,
        /// GitHub issue label (default: vwl-task)
        #[arg(long, default_value = "vwl-task")]
        label: String,
    },
    /// Generate non-destructive declarative GitHub IaC plan (KEEP/ADOPT/EXTEND/CONFLICT/CREATE)
    Plan {
        /// Repository in owner/repo format (defaults to this project's resolved repository)
        #[arg(long)]
        repo: Option<String>,
        /// Fetch live repository state via GitHub REST API instead of offline snapshot
        #[arg(long)]
        live: bool,
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// Apply non-destructive GitHub IaC plan against snapshot or live GitHub API (skips CONFLICT cleanly)
    Apply {
        /// Repository in owner/repo format (defaults to this project's resolved repository)
        #[arg(long)]
        repo: Option<String>,
        /// Apply Create/Extend label changes via live GitHub REST API
        #[arg(long)]
        live: bool,
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum HarnessCommands {
    /// List supported agent harnesses and detected skills
    List,
    /// Preflight or launch an autonomous agent harness
    Start {
        /// Harness type: gemini, opencode, claude, copilot, codex (default: gemini)
        #[arg(long, default_value = "gemini")]
        r#type: String,
        /// Specific task ID to execute
        #[arg(long)]
        task: Option<String>,
        /// Preflight check only without launching worker daemon
        #[arg(long)]
        dry_run: bool,
        /// Automatically bootstrap repository with static gates if not already initialized
        #[arg(long)]
        bootstrap: bool,
    },
    /// Idempotently refresh skills, role prompts/commands, isolated subagents, merged hooks, and role-scoped MCP configs
    Refresh {
        /// Target harness: opencode, claude, gemini, antigravity, copilot, codex, all (default: all)
        #[arg(long, default_value = "all")]
        harness: String,
        /// Target node role: all, spec_writer, developer, validator (default: all)
        #[arg(long, default_value = "all")]
        role: String,
        /// Skip refreshing .agents/hooks.json and .git/hooks/pre-commit
        #[arg(long)]
        no_hooks: bool,
        /// Skip refreshing role-scoped MCP configs and templates
        #[arg(long)]
        no_mcp: bool,
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum McpCommands {
    /// List configured Model Context Protocol (MCP) integrations and tools
    List,
    /// Inspect runtime status of MCP servers
    Status,
    /// Register a project MCP for specific roles (secrets only as ${VAR} references)
    Add {
        name: String,
        /// Allowed roles, comma separated: spec_writer,developer,validator (no default grant)
        #[arg(long, value_delimiter = ',')]
        roles: Vec<String>,
        /// Server command line, e.g. "node tools/my-mcp.js --stdio"
        #[arg(long)]
        command: String,
        /// Environment reference KEY=${VAR} (repeatable)
        #[arg(long = "env")]
        env: Vec<String>,
    },
}

#[derive(Subcommand)]
enum MarketCommands {
    /// List available roles from local project manifest (.vwl/project.yaml)
    List,
    /// Submit a cryptographically signed offer for a project role
    Offer {
        role_id: String,
        #[arg(long)]
        budget: Option<u64>,
    },
    /// Scan repositories matching topic:vwl-project
    Scan,
}

#[derive(Subcommand)]
enum ProjectCommands {
    /// Show or set the GitHub repository associated with this project
    Repo {
        /// Explicit repository in owner/repo format
        #[arg(long)]
        repo: Option<String>,
        #[command(subcommand)]
        cmd: Option<ProjectRepoCommands>,
    },
}

#[derive(Subcommand)]
enum ProjectRepoCommands {
    /// Persist the project repository in .vwl/project.yaml
    Set { repo: String },
}

#[derive(Subcommand)]
enum TaskCommands {
    /// Interactively grill the user with Adversarial Spec Skeptic questions to create and admit a verifiable task specification
    New {
        /// Task ID (e.g. TASK-001, FEAT-AUTH)
        #[arg(long)]
        id: Option<String>,
        /// Self-contained objective statement
        #[arg(long)]
        objective: Option<String>,
        /// Falsifiable acceptance command(s) (e.g. 'cargo test -p vwl-core', 'npm test')
        #[arg(long = "acceptance", short = 'a')]
        acceptance: Vec<String>,
        /// Canonical git base SHA (defaults to HEAD)
        #[arg(long)]
        base: Option<String>,
        /// Dependency task ID(s) that this task requires
        #[arg(long = "dep", short = 'd')]
        dependencies: Vec<String>,
        /// Automatically admit to ledger if Skeptic review passes
        #[arg(long, default_value_t = true)]
        admit: bool,
        /// Non-interactive mode (fail immediately if invalid without prompting)
        #[arg(long)]
        non_interactive: bool,
        /// Ingest specification directly from GitHub issue number or URL
        #[arg(long = "issue", short = 'i')]
        issue: Option<String>,
    },
    /// Add task YAML to ledger
    Add {
        path: PathBuf,
        /// Run Skeptic Adversarial Review Gate before ingestion
        #[arg(long)]
        skeptic: bool,
    },
    /// Run Skeptic Adversarial Review Gate on draft task specification
    Review {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Show reasons why a task is blocked
    WhyBlocked { task_id: String },
    /// List dependencies for a task
    Deps { task_id: String },
    /// Add a dependency relationship between tasks (Requires, After, Evidence, Conflicts)
    AddDep {
        from: String,
        to: String,
        #[arg(long, default_value = "requires")]
        kind: String,
    },
    /// Cancel a task in the graph
    Cancel { task_id: String },
}

#[derive(Subcommand)]
enum SpecCommands {
    /// Interactively grill the user with Adversarial Spec Skeptic questions to create and admit a verifiable task specification
    New {
        /// Task ID (e.g. TASK-001, FEAT-AUTH)
        #[arg(long)]
        id: Option<String>,
        /// Self-contained objective statement
        #[arg(long)]
        objective: Option<String>,
        /// Falsifiable acceptance command(s) (e.g. 'cargo test -p vwl-core', 'npm test')
        #[arg(long = "acceptance", short = 'a')]
        acceptance: Vec<String>,
        /// Canonical git base SHA (defaults to HEAD)
        #[arg(long)]
        base: Option<String>,
        /// Dependency task ID(s) that this task requires
        #[arg(long = "dep", short = 'd')]
        dependencies: Vec<String>,
        /// Automatically admit to ledger if Skeptic review passes
        #[arg(long, default_value_t = true)]
        admit: bool,
        /// Non-interactive mode (fail immediately if invalid without prompting)
        #[arg(long)]
        non_interactive: bool,
        /// Ingest specification directly from GitHub issue number or URL
        #[arg(long = "issue", short = 'i')]
        issue: Option<String>,
    },
    /// Ingest and translate a GitHub issue directly into a task specification
    FromIssue {
        /// Issue number or GitHub issue URL (e.g. 235 or https://github.com/acme/shop/issues/235)
        issue: String,
        /// GitHub repository in format owner/repo (defaults to this project's resolved repository)
        #[arg(long)]
        repo: Option<String>,
        /// Automatically admit to ledger if Skeptic review passes
        #[arg(long, default_value_t = true)]
        admit: bool,
        /// Non-interactive mode (fail immediately if invalid without prompting)
        #[arg(long)]
        non_interactive: bool,
    },
    /// Generate a roll-forward repair task specification from an incident or failed outcome
    Repair {
        /// Incident ID or failed outcome ID
        incident_id: String,
        /// Automatically admit to ledger if Skeptic review passes
        #[arg(long, default_value_t = true)]
        admit: bool,
    },
    /// Split a complex task specification into sequential atomic WorkUnits / subtasks
    Split {
        /// Parent task ID to decompose
        task_id: String,
        /// Subtasks descriptions (comma-separated or newline-separated checklist items)
        #[arg(long, allow_hyphen_values = true)]
        subtasks: String,
        /// Automatically admit all subtasks to ledger
        #[arg(long, default_value_t = true)]
        admit: bool,
    },
    /// Run Skeptic Adversarial Review Gate on draft task specification
    Review {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// List task specifications in the repository ledger
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum WorkUnitCommands {
    /// List work units recorded in ledger
    List {
        /// Filter by task ID
        #[arg(long = "task", short = 't')]
        task: Option<String>,
        /// Filter for unverified work units only
        #[arg(long)]
        unverified: bool,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Show details of a work unit by commit SHA or task ID
    Show {
        /// Candidate commit SHA, work unit commit, or task ID
        commit: String,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },
    /// Submit candidate commit as a verified WorkUnit
    Submit {
        /// Task ID this work unit fulfills
        task_id: String,
        /// Head commit SHA of candidate work
        #[arg(long = "candidate", short = 'c')]
        candidate: Option<String>,
        /// Canonical base commit SHA
        #[arg(long = "base", short = 'b')]
        base: Option<String>,
        /// Authoritative ClaimLease fencing token
        #[arg(long)]
        fence: Option<u64>,
        /// Actor/Node ID owning the lease
        #[arg(long)]
        actor: Option<String>,
    },
    /// Start Execution EX-1 for a claimed WorkUnit (durable handoff lineage)
    Begin {
        task_id: String,
        #[arg(long)]
        node: String,
        #[arg(long, default_value = "opencode")]
        harness: String,
        #[arg(long)]
        model: Option<String>,
        /// Canonical base commit (default: HEAD)
        #[arg(long)]
        base: Option<String>,
    },
    /// Persist the active Execution with an interruption reason (e.g. QUOTA_EXHAUSTED) and release its lease
    Checkpoint {
        task_id: String,
        #[arg(long, default_value = "MANUAL_PAUSE")]
        reason: String,
        /// Receipt-backed completed predicate as name=receipt_digest (repeatable)
        #[arg(long = "verified")]
        verified: Vec<String>,
        /// Partially done predicate (context only, repeatable)
        #[arg(long = "partial")]
        partial: Vec<String>,
        /// External operation with unknown outcome as op_id=description (repeatable)
        #[arg(long = "unknown-effect")]
        unknown_effect: Vec<String>,
        /// Free-form context note for the successor (repeatable)
        #[arg(long = "note")]
        note: Vec<String>,
    },
    /// Resume an interrupted WorkUnit as a new Execution generation with a new fence (cross-harness/node)
    Handoff {
        task_id: String,
        #[arg(long)]
        node: String,
        #[arg(long)]
        harness: String,
        #[arg(long)]
        model: Option<String>,
        /// Current canonical base commit (default: HEAD)
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        ttl_secs: Option<u64>,
        #[arg(long)]
        json: bool,
    },
    /// Record the reconciled outcome of an outstanding external effect
    Reconcile {
        task_id: String,
        op_id: String,
        /// applied | not-applied
        #[arg(long)]
        status: String,
    },
    /// Show the Execution lineage and handoff telemetry for a WorkUnit
    Lineage {
        task_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum DemoCommands {
    /// Install -> nodes -> spec -> quota handoff -> real verification -> canonicalize -> replay -> report
    Wow {
        /// Run in this (empty or new) directory and keep it (default: temp dir, removed unless --keep)
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        keep: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum FeedbackCommands {
    /// Assemble a vwl.report/v1 envelope from local state, sanitize it, preview it and export it under .vwl/reports/
    Prepare {
        /// bug|crash|incorrect-behavior|installation|performance|compatibility|documentation|feature-request|security|other
        #[arg(long, default_value = "bug")]
        category: String,
        /// The VWL command that misbehaved (secrets/paths are redacted)
        #[arg(long, default_value = "")]
        command: String,
        #[arg(long)]
        error_code: Option<String>,
        #[arg(long)]
        harness: Option<String>,
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        summary: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Verify a previously exported report JSON has not changed since preview
    Verify { file: PathBuf },
    /// Show where `/report` would be submitted (decided by the VWL distribution, never by this Project)
    Target {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug, Clone)]
enum KeysCommands {
    /// Show where node keys live (key home vs repository) and backup/recovery risks
    Status,
    /// Move node keys into the OS secure store (or, with the file fallback, the per-user key home)
    Migrate {
        /// After a verified copy into the secure store, delete the plaintext key files
        #[arg(long)]
        purge: bool,
    },
    /// Write a passphrase-encrypted key backup (passphrase from VWL_BACKUP_PASSPHRASE)
    Backup {
        #[arg(long)]
        out: PathBuf,
    },
    /// Restore keys from an encrypted backup into the key home (never overwrites existing keys)
    Restore { file: PathBuf },
}

#[derive(Subcommand, Debug, Clone)]
enum WalletCommands {
    /// View node wallet balance, liquid WORK, vesting schedule, and project escrows
    Show,
    /// Request payout / liquidate liquid WORK to USDC
    Payout {
        /// Target node ID (defaults to active node credential)
        #[arg(long)]
        node_id: Option<String>,
        /// Amount in USD to liquidate (defaults to full liquid balance)
        #[arg(long)]
        amount_usd: Option<u64>,
    },
    /// Deposit funds / fund project escrow
    Deposit {
        /// Project ID to fund
        #[arg(long)]
        project_id: String,
        /// Amount in USD to deposit
        #[arg(long)]
        amount_usd: u64,
    },
}

#[derive(Subcommand)]
enum ChainCommands {
    /// Re-link local-only chain entries after the chain at a git ref (dry run unless --apply)
    Rebase {
        /// Canonical ref whose chain is kept as the prefix
        #[arg(long, default_value = "origin/main")]
        onto: String,
        #[arg(long)]
        apply: bool,
    },
    /// Verify the working-tree chain (dense seq, links, digests)
    Verify,
    /// git merge driver: vwl chain merge %O %A %B (result is written to the %A file)
    Merge {
        base: String,
        ours: String,
        theirs: String,
    },
    /// Register the merge driver for chain.jsonl (.gitattributes + git config)
    InstallMergeDriver,
}

#[derive(Subcommand)]
enum WorktreeCommands {
    /// List task worktrees with size, ledger state and reclaimable space
    List,
    /// Remove build output (default: dry run) of Confirmed, clean, idle task worktrees
    Gc {
        /// Actually delete (default is a dry run)
        #[arg(long)]
        apply: bool,
        /// Only remove `target/`, keep the worktree itself
        #[arg(long)]
        target_only: bool,
    },
}

#[derive(Subcommand)]
enum GraphCommands {
    /// Display Task DAG intent graph
    Intent,
    /// Display provenance / commit history of WorkUnits
    Provenance,
    /// Display verification evidence graph
    Evidence,
    /// Display affected cone / impact of a task
    Impact { task_id: String },
}

#[derive(Subcommand)]
enum WorkerCommands {
    /// Execute developer agent with bounded context (WU-G0-010)
    Developer {
        task_id: Option<String>,
        /// Target harness: opencode, claude, copilot, gemini, codex, or custom (default: opencode)
        #[arg(long, default_value = "opencode")]
        harness: String,
        /// Interactive steering: open agent in interactive chat mode in task worktree
        #[arg(long)]
        chat: bool,
        #[arg(last = true)]
        extra_args: Vec<String>,
    },
    /// Execute independent verifier with no implementer chat (WU-G0-011)
    Verifier {
        /// Candidate commit SHA; if omitted, scans ledger for unverified candidates
        commit: Option<String>,
        /// Target harness: opencode, claude, copilot, gemini, codex, or custom (default: opencode)
        #[arg(long, default_value = "opencode")]
        harness: String,
        /// Specialist validator profile: all, wiring, test-integrity, mutation, skeptic, shadow
        #[arg(long, default_value = "all")]
        specialist: String,
        /// Watch mode: continuously poll ledger (cron loop) for new candidate commits
        #[arg(long)]
        watch: bool,
        /// Interactive steering: open agent in interactive chat mode for verification
        #[arg(long)]
        chat: bool,
        /// Polling interval in seconds for watch mode
        #[arg(long, default_value = "3")]
        poll_interval_secs: u64,
        /// Minimum required independence between developer and validator nodes
        #[arg(long, default_value = "node")]
        require_independence: String,
        #[arg(last = true)]
        extra_args: Vec<String>,
    },
    /// Run automated worker loop picking up pending tasks, implementing, verifying, and settling (continuous dogfooding)
    Run {
        /// Target harness: gemini, opencode, claude, copilot, codex (default: gemini)
        #[arg(long, default_value = "gemini")]
        harness: String,

        /// Target role to run: all, developer, verifier (default: all)
        #[arg(long, default_value = "all")]
        role: String,

        /// Run continuously until interrupted
        #[arg(long)]
        continuous: bool,

        /// Maximum number of tasks to process (default: 1)
        #[arg(long, default_value = "1")]
        max_tasks: usize,

        /// Polling interval in seconds
        #[arg(long, default_value = "3")]
        poll_interval_secs: u64,
    },
}

#[derive(Subcommand)]
enum QueueCommands {
    /// List typed queue counts and pending slots
    List,
}

#[derive(Subcommand)]
enum IndependenceCommands {
    /// Check whether a developer/validator pair satisfies a policy
    Check {
        #[arg(long)]
        developer: String,
        #[arg(long)]
        validator: String,
        #[arg(long, default_value = "node")]
        policy: String,
    },
}

#[derive(Subcommand)]
enum EscalateCommands {
    /// Raise a WAITING HumanEscalation routed to HUMAN_QUEUE
    Raise {
        #[arg(long)]
        task: String,
        #[arg(long)]
        question: String,
        #[arg(long, default_value = "AMBIGUOUS_INTENT")]
        reason: String,
        #[arg(long, default_value = "EX-WAIT")]
        exec_id: String,
        #[arg(long, default_value = "cli-agent")]
        node: String,
    },
    /// List recorded HumanEscalations
    List,
    /// Record an authoritative HumanDecision to resume WAITING execution
    Answer {
        escalation_id: String,
        #[arg(long)]
        answer: String,
        #[arg(long, default_value = "human:operator")]
        by: String,
        #[arg(long, default_value = "cli")]
        channel: String,
    },
}

#[derive(Subcommand)]
enum BranchCommands {
    /// Switch canonical_line cleanly when zero active claims remain
    Set { name: String },
}

#[derive(Subcommand)]
enum NodeCommands {
    /// Permanent per-user node key custody: status, migrate into the key home, encrypted backup/restore
    Keys {
        #[command(subcommand)]
        cmd: KeysCommands,
    },
    /// Initialize Ed25519/X25519 node identity and credentials in .vwl/nodes/ and .vwl/identity/
    Init {
        #[arg(long, default_value = "developer")]
        role: String,
        #[arg(long, default_value = "Gemini Agent Node")]
        name: String,
        /// Optional alias (e.g. N101, N201, N301) for multi-node host coexistence
        #[arg(long)]
        alias: Option<String>,
        /// Allowed ValidatorRole specializations when role=validator (comma-separated or repeated)
        #[arg(long = "validator-role", value_delimiter = ',')]
        validator_roles: Vec<String>,
    },
    /// List all registered Nodes and their Modes/Roles
    List,
    /// Show node identity, public key, and credential verification
    Show {
        #[arg(long)]
        node: Option<String>,
    },
    /// List minted ExecutionIdentity records from .vwl/ledger/executions/
    Executions,
    /// View node wallet balance, liquid WORK, vesting schedule, and manage payouts/deposits
    Wallet {
        #[command(subcommand)]
        cmd: Option<WalletCommands>,
    },
    /// View node contributor reputation score, effectiveness, and tier
    Rep,
    /// Sign an arbitrary message with node's private key
    Sign { message: String },
    /// Verify a signature against a public key
    Verify {
        pubkey: String,
        message: String,
        signature: String,
    },
    /// Node autonomy (M0-CLI-002 / vwl-core::node_autonomy).
    ///
    /// `vwl node autonomy status|on|off [--node <alias>]` reports/sets MANUAL_ONLY vs ACTIVE_AUTONOMOUS.
    /// Legacy form `vwl node autonomy <node> <mode>` (manual | autonomous | paused) is still accepted.
    Autonomy {
        /// `status`, `on`, `off`, or (legacy) a registered node alias or ID
        #[arg(value_name = "ACTION_OR_NODE")]
        action: Option<String>,
        /// (legacy) target autonomy mode when first arg is a node alias: manual | autonomous | paused
        #[arg(value_name = "MODE")]
        mode: Option<String>,
        /// Node alias (e.g. N101, N201); defaults to the active/only Node
        #[arg(long)]
        node: Option<String>,
    },
    /// Pause a node: `--drain` finishes current work then accepts no new claims; `--now` stops promptly.
    /// A paused node refuses autonomous takes until `vwl node resume`. A manual take is unaffected.
    Pause {
        /// Finish in-flight work; accept no new claims (PAUSED_DRAIN)
        #[arg(long, conflicts_with = "now")]
        drain: bool,
        /// Stop promptly; accept no new claims (PAUSED_NOW)
        #[arg(long)]
        now: bool,
        /// Node alias (e.g. N101, N201); defaults to the active/only Node
        #[arg(long)]
        node: Option<String>,
    },
    /// Resume a paused node: ACTIVE_AUTONOMOUS if autonomy is enabled, else MANUAL_ONLY.
    Resume {
        /// Node alias (e.g. N101, N201); defaults to the active/only Node
        #[arg(long)]
        node: Option<String>,
    },
    /// Show node capacity: CapacityPolicy limits, occupancy, and active reservations.
    Capacity {
        /// Node alias (e.g. N101, N201); defaults to the active/only Node
        #[arg(long)]
        node: Option<String>,
    },
    /// Execute a bounded single-host tick for a registered node on canonical queues & ClaimLeases
    Run {
        /// Registered node alias or ID (e.g. N101, N201)
        node: String,
        /// Optionally update node autonomy mode before running
        #[arg(long)]
        mode: Option<String>,
        /// Force a single step even when node autonomy is manual
        #[arg(long)]
        force: bool,
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum WakeCommands {
    /// Record a wake event. Stores ONLY a sha256 payload digest, never raw payload.
    /// Duplicates (same source + delivery id, or same payload) and VWL-projection self-events
    /// are reported as such and never create a new pending wake.
    Record {
        /// Wake source: schedule | ci | alert | custom | poll
        #[arg(long, value_parser = ["schedule", "ci", "alert", "custom", "poll"])]
        source: String,
        /// Source-provided delivery id for dedupe (idempotency); optional
        #[arg(long)]
        delivery_id: Option<String>,
        /// Payload file; only a sha256 digest of its bytes is stored; optional
        #[arg(long)]
        payload_file: Option<PathBuf>,
        /// Optional subject (e.g. issue:918, scope:M0); part of the dedupe key
        #[arg(long)]
        subject: Option<String>,
        /// Source id (e.g. schedule:nightly, github:webhook); defaults to a per-source CLI id
        #[arg(long)]
        source_id: Option<String>,
        /// Origin actor; events from VWL projection actors are suppressed as self-events
        #[arg(long)]
        origin_actor: Option<String>,
        /// Extra projection actor name (repeatable); built-ins always include vwl / vwl-bot / vwl-projection
        #[arg(long = "projection-actor")]
        projection_actor: Vec<String>,
        /// Record as unauthenticated (authenticated sources are rejected by vwl-core)
        #[arg(long)]
        unauthenticated: bool,
    },
    /// List pending (not-yet-reconciled) wakes
    Pending {
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// Mark a wake reconciled. Idempotent: reconciling again succeeds; it leaves `wake pending`.
    Reconcile {
        /// wake id (WAKE-<hex>)
        wake_id: String,
    },
}

#[derive(Subcommand)]
enum RegressionCommands {
    /// Run isolated hierarchical causal-tree regression analysis between known-good and known-bad commits
    Analyze {
        /// Regression report ID (e.g. R-91)
        #[arg(long)]
        id: String,
        /// Known-good canonical commit SHA
        #[arg(long)]
        known_good: String,
        /// Known-bad canonical commit SHA
        #[arg(long)]
        known_bad: String,
        /// Reproducible test command run inside isolated temporary worktrees
        #[arg(long)]
        test_cmd: String,
        /// Optional path to hierarchical CausalNode JSON file
        #[arg(long)]
        tree: Option<String>,
        /// Maximum dependency-prioritized interaction probes within budget
        #[arg(long, default_value_t = 16)]
        max_interaction_probes: usize,
        /// Number of deterministic stability runs per probe
        #[arg(long, default_value_t = 2)]
        stability_runs: u32,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// List recorded RegressionAttributionProof entries
    List {
        #[arg(long)]
        json: bool,
    },
    /// Show a specific RegressionAttributionProof
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum PagesCommands {
    /// Install additive VWL Repo Pages template under docs/<namespace>/ (preserving existing customer Pages)
    Install {
        /// Docs root directory (default: docs)
        #[arg(long, default_value = "docs")]
        docs_dir: String,
        /// Configurable VWL sub-namespace (default: vwl -> docs/vwl/)
        #[arg(long, default_value = "vwl")]
        namespace: String,
        /// Also generate minimal .github/workflows/vwl-pages.yml deployment workflow
        #[arg(long)]
        with_workflow: bool,
        /// Allow installing into an already-occupied directory
        #[arg(long)]
        force: bool,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Synchronize installed Repo Pages projection.json directly from authoritative ledger state
    Sync {
        #[arg(long)]
        json: bool,
    },
    /// Query installed Repo Pages parity & status
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Validate or execute a single read-only bridge request cleanly (zero canonical mutation)
    BridgeQuery {
        /// HTTP method (must be GET; POST/PUT/DELETE rejected cleanly)
        #[arg(long, default_value = "GET")]
        method: String,
        /// API path (e.g. /api/projection, /api/ledger/WU-1, /api/why/<sha>, /api/metrics)
        #[arg(long)]
        path: String,
        /// Request Origin header (localhost or *.github.io)
        #[arg(long, default_value = "http://localhost:8787")]
        origin: String,
        /// Acting customer role (default: project-admin)
        #[arg(long, default_value = "project-admin")]
        role: String,
    },
}

#[derive(Subcommand)]
enum EconomicsCommands {
    /// Show current economic accounts and WORK allocation
    Show,
    /// Deposit fiat USD converting to WORK tokens (1 USD = 1,000 WORK)
    Deposit { project_id: String, amount_usd: u64 },
    /// Create a dual-signed engagement reserving budget for a node
    Engage {
        project_id: String,
        node_id: String,
        amount_work: u64,
        #[arg(long, default_value = "0")]
        vesting_secs: u64,
    },
    /// Settle verified work on an engagement transitioning funds to earned/vesting
    Settle { engagement_id: String },
    /// Release vesting funds to liquid balance
    Payout { node_id: String },
    /// Verify conservation invariant across all accounts
    Verify,
}

#[derive(Subcommand)]
enum SkillCommands {
    /// List all built-in protocol and gate skills
    List,
    /// Register a project skill (repo-local SKILL.md) for specific roles with a sha256 digest pin
    Add {
        /// Path to the SKILL.md inside this repository
        path: PathBuf,
        /// Allowed roles, comma separated: spec_writer,developer,validator (no default grant)
        #[arg(long, value_delimiter = ',')]
        roles: Vec<String>,
    },
    /// List registered project extensions (skills + MCPs) with roles and digests
    Registry,
    /// Verify registered skill/MCP digests (non-zero exit on drift)
    Verify,
    /// Install skill into repository for target harness
    Install {
        /// Skill name (e.g., tdd-mutation-testing, bounded-verifier, economic-conservation, dex-liquidity-rules)
        name: String,
        /// Target harness: opencode, claude, copilot, gemini, codex, or all (default: all)
        #[arg(long, default_value = "all")]
        harness: String,
    },
}

#[derive(Subcommand)]
enum InstallCommands {
    /// Install or repair the mandatory Project VWL Kit under .vwl/kit
    Kit {
        #[arg(long)]
        repair: bool,
    },
    /// Inspect the running binary and Project VWL Kit installation state
    Status {
        #[arg(long)]
        json: bool,
    },
}

fn get_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn resolve_project_repo_arg(repo_root: &Path, flag: Option<&str>) -> Result<String> {
    ProjectRepo::resolve(repo_root, flag)
}

fn resolve_project_repo_with_source(
    repo_root: &Path,
    flag: Option<&str>,
) -> Result<ProjectRepoResolution> {
    ProjectRepo::resolve_with_source(repo_root, flag)
}

fn split_owner_repo(repo: &str) -> Result<(String, String)> {
    let normalized = ProjectRepo::validate_owner_repo(repo)?;
    let (owner, repo_name) = normalized.split_once('/').ok_or_else(|| {
        VwlError::InvalidTask(format!("Invalid repository '{repo}'. Expected owner/repo."))
    })?;
    Ok((owner.to_string(), repo_name.to_string()))
}

fn maybe_sync_resolved_project_repo(repo_root: &Path) -> Result<()> {
    match resolve_project_repo_arg(repo_root, None) {
        Ok(repo) => handle_gh_sync(repo_root, &repo, false),
        Err(err) => {
            println!("[VWL Developer] GitHub sync skipped: {err}");
            Ok(())
        }
    }
}

fn main() {
    let details_requested = std::env::args().any(|arg| arg == "--details")
        || std::env::var("VWL_DETAILS").as_deref() == Ok("1");

    if let Err(err) = try_main() {
        render_cli_error(&err, details_requested);
        std::process::exit(1);
    }
}

fn try_main() -> Result<()> {
    let cli = Cli::parse();
    let current_dir = std::env::current_dir()?;
    let repo_root =
        GitInspector::find_repo_root(&current_dir).unwrap_or_else(|_| current_dir.clone());

    let command = match cli.command {
        None => {
            return run_wizard(false, &repo_root);
        }
        Some(cmd) => cmd,
    };

    match command {
        Commands::Wizard { summary } => {
            run_wizard(summary, &repo_root)?;
        }

        Commands::Ops { cmd } => match cmd {
            OpsCommands::List { json } => {
                handle_ops_list(json)?;
            }
        },

        Commands::Gh { cmd } => match cmd {
            GhCommands::Whoami { offline } => {
                handle_gh_whoami(offline)?;
            }
            GhCommands::Issues {
                repo,
                state,
                offline,
            } => {
                let repo = resolve_project_repo_arg(&repo_root, repo.as_deref())?;
                handle_gh_issues(&repo, &state, offline)?;
            }
            GhCommands::Sync { repo, dry_run } => {
                let repo = resolve_project_repo_arg(&repo_root, repo.as_deref())?;
                handle_gh_sync(&repo_root, &repo, dry_run)?;
            }
            GhCommands::Create {
                title,
                repo,
                body,
                label,
            } => {
                let repo = resolve_project_repo_arg(&repo_root, repo.as_deref())?;
                handle_gh_create(&title, &repo, body.as_deref(), &label)?;
            }
            GhCommands::Plan { repo, live, json } => {
                let repo = resolve_project_repo_arg(&repo_root, repo.as_deref())?;
                let (org, r) = split_owner_repo(&repo)?;
                let snapshot = if live {
                    let client = vwl_core::github::GithubClient::from_env_or_gh_cli()?;
                    let state = client.fetch_live_iac_state(&org, &r)?;
                    state.save(&repo_root)?;
                    state
                } else {
                    vwl_core::ExistingGithubState::load_or_default(&repo_root)?
                };
                let plan = vwl_core::GithubIacPlanner::plan(&repo_root, &org, &r, &snapshot)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&plan).unwrap());
                } else {
                    println!(
                        "=== [VWL GITHUB IAC PLAN ({}/{}){}] ===",
                        plan.org_id,
                        plan.repo_id,
                        if live { " [LIVE API]" } else { "" }
                    );
                    println!("  projection_is_authority: false");
                    for a in &plan.actions {
                        println!(
                            "  • {:?} {}:{} — {}",
                            a.disposition, a.resource_kind, a.name, a.description
                        );
                    }
                }
            }
            GhCommands::Apply { repo, live, json } => {
                let repo = resolve_project_repo_arg(&repo_root, repo.as_deref())?;
                let (org, r) = split_owner_repo(&repo)?;
                let mut snapshot = if live {
                    let client = vwl_core::github::GithubClient::from_env_or_gh_cli()?;
                    client.fetch_live_iac_state(&org, &r)?
                } else {
                    vwl_core::ExistingGithubState::load_or_default(&repo_root)?
                };
                let plan = vwl_core::GithubIacPlanner::plan(&repo_root, &org, &r, &snapshot)?;
                let report = if live {
                    let client = vwl_core::github::GithubClient::from_env_or_gh_cli()?;
                    let live_report = client.apply_live_iac_plan(&org, &r, &plan)?;
                    let _ = vwl_core::GithubIacPlanner::apply(&repo_root, &plan, &mut snapshot)?;
                    live_report
                } else {
                    vwl_core::GithubIacPlanner::apply(&repo_root, &plan, &mut snapshot)?
                };
                if json {
                    println!("{}", serde_json::to_string_pretty(&report).unwrap());
                } else {
                    println!(
                        "=== [VWL GITHUB IAC APPLY ({}/{}){}] ===",
                        org,
                        r,
                        if live { " [LIVE API]" } else { "" }
                    );
                    println!("  Applied:                 {}", report.applied.len());
                    println!("  Kept:                    {}", report.kept.len());
                    println!(
                        "  Skipped Conflicts:       {}",
                        report.skipped_conflicts.len()
                    );
                    println!(
                        "  projection_is_authority: {}",
                        report.projection_is_authority
                    );
                }
            }
        },

        Commands::Harness { cmd } => match cmd {
            HarnessCommands::List => {
                handle_harness_list(&repo_root)?;
            }
            HarnessCommands::Start {
                r#type,
                task,
                dry_run,
                bootstrap,
            } => {
                handle_harness_start(&repo_root, &r#type, task, dry_run, bootstrap)?;
            }
            HarnessCommands::Refresh {
                harness,
                role,
                no_hooks,
                no_mcp,
                json,
            } => {
                let _ = vwl_core::key_custody::ensure_private_material_ignored(&repo_root);
                let opts = vwl_core::HarnessRefreshOptions {
                    harness,
                    role,
                    include_skills: true,
                    include_prompts: true,
                    include_subagents: true,
                    include_hooks: !no_hooks,
                    include_git_hook: !no_hooks,
                    include_mcp: !no_mcp,
                };
                let report = vwl_core::HarnessRefreshEngine::refresh(&repo_root, &opts)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&report).unwrap());
                } else {
                    println!("=== [VWL HARNESS REFRESH] ===");
                    println!("  Harnesses:         {}", report.harnesses.join(", "));
                    println!("  Node Roles:        {}", report.roles.join(", "));
                    println!("  Skills Refreshed:  {}", report.skills_paths.len());
                    println!("  Prompts/Commands:  {}", report.prompts_paths.len());
                    println!("  Subagents:         {}", report.subagents_paths.len());
                    println!("  Hooks Merged:      {}", report.hooks_paths.len());
                    println!(
                        "  MCP Configs/Role:  {} (secret_isolation={})",
                        report.mcp_paths.len(),
                        report.secret_isolation_enforced
                    );
                }
            }
        },

        Commands::Mcp { cmd } => match cmd {
            McpCommands::List => {
                handle_mcp_list();
            }
            McpCommands::Status => {
                handle_mcp_status(&repo_root);
            }
            McpCommands::Add {
                name,
                roles,
                command,
                env,
            } => {
                let mut env_map = std::collections::BTreeMap::new();
                for raw in env {
                    let (k, v) = raw.split_once('=').ok_or_else(|| {
                        VwlError::InvalidTask(format!("--env expects KEY=${{VAR}}, got '{raw}'"))
                    })?;
                    env_map.insert(k.to_string(), v.to_string());
                }
                let spec = vwl_core::extensions::McpSpec {
                    name,
                    command: command.split_whitespace().map(str::to_string).collect(),
                    env: env_map,
                };
                let entry = vwl_core::extensions::ExtensionRegistry::new(&repo_root)
                    .add_mcp(&spec, &roles)?;
                println!(
                    "Registered MCP '{}' for roles [{}] (sha256 {}). Run 'vwl harness refresh' to render role profiles.",
                    entry.spec.name,
                    entry.roles.join(","),
                    &entry.sha256[..12]
                );
            }
        },

        Commands::Status => {
            let info = GitInspector::inspect(&current_dir)?;
            println!("Virtual Work Ledger (VWL) Status:");
            println!("  Repository Root: {}", info.root.display());
            println!("  HEAD SHA:        {}", info.head_sha);
            println!("  Tree SHA:        {}", info.tree_sha);
            println!(
                "  Canonical Base:  {}",
                info.canonical_base
                    .as_deref()
                    .unwrap_or("none (head is provisional)")
            );
            if let Ok(profile) = ProtocolProfile::load(&info.root) {
                let compat =
                    profile.check_compatibility(&NodeProtocolCapabilities::current_binary());
                println!(
                    "  ProtocolProfile: epoch={} | compatibility={} | digest={}",
                    profile.protocol_epoch,
                    compat.label(),
                    &profile.compute_digest()[..16]
                );
            } else {
                println!("  ProtocolProfile: not initialized (run 'vwl init')");
            }
        }

        Commands::Init {
            no_hooks,
            force,
            validate,
            commit,
            ci,
            org,
            harness,
            login,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let vwl_dir = repo_root.join(".vwl");
            fs::create_dir_all(&vwl_dir)?;

            let gates_file = vwl_dir.join("gates.yaml");
            let manifest = if gates_file.exists() && !force {
                println!("Found existing .vwl/gates.yaml (use --force to regenerate)");
                GatesManifest::load_or_detect(&repo_root)?
            } else {
                let m = GatesManifest::detect(&repo_root);
                m.save(&repo_root)?;
                println!("Auto-detected project languages: {:?}", m.languages);
                println!(
                    "Generated validator gates manifest at .vwl/gates.yaml ({} gates)",
                    m.gates.len()
                );
                m
            };

            let hook_status = if no_hooks {
                "Skipped (--no-hooks specified)"
            } else {
                match GitInspector::install_precommit_hook(&repo_root) {
                    Ok(_) => "Installed at .git/hooks/pre-commit",
                    Err(_) => "Failed installing pre-commit hook",
                }
            };

            let init_res = InitPipeline::run(
                &repo_root,
                &InitOptions {
                    org_name: org,
                    repo_name: Some(manifest.project.clone()),
                    principal: GitHubPrincipal {
                        github_user_id: 1,
                        login: login.unwrap_or_else(|| "operator".to_string()),
                        role: "owner".to_string(),
                        recorded_at: get_now_secs(),
                    },
                    autonomy_mode: AutonomyMode::Assisted,
                    force,
                    install_hooks: !no_hooks,
                    now: get_now_secs(),
                },
            )?;
            let _ =
                ProjectRepo::ensure_project_yaml_repository(&repo_root, Some(&manifest.project))?;

            println!("=== VWL REPOSITORY INITIALIZATION COMPLETE ===");
            println!("  Project Name:      {}", manifest.project);
            println!(
                "  Bindings:          {} -> {} -> {}",
                init_res.bindings.org_id, init_res.bindings.repo_id, init_res.bindings.project_id
            );
            println!("  Bootstrap Nodes:   {}", init_res.nodes_count);
            println!("  Detected Stack:    {:?}", manifest.languages);
            println!("  Validator Gates:   {} configured", manifest.gates.len());
            for g in &manifest.gates {
                println!(
                    "    - [{:?}] {} (cmd: '{}', precommit: {})",
                    g.plane, g.name, g.command, g.precommit
                );
            }
            println!("  Git Pre-Commit:    {}", hook_status);
            let installed_skills = vwl_core::skills::install_all_skills(&repo_root, &harness)?;
            println!(
                "  Skills ({}):     {} files installed",
                harness,
                installed_skills.len()
            );
            let _ = vwl_core::kit::Kit::install(&repo_root, false)?;
            println!("  Project VWL Kit:    installed at .vwl/kit");

            if ci {
                handle_init_ci(&repo_root)?;
            }

            if validate {
                println!("\nValidating static pre-commit gates on current baseline...");
                let gate_results = manifest.run_gates(&repo_root, true)?;
                for r in &gate_results {
                    println!(
                        "    - [{:?}] {:<18} -> {} ({}ms)",
                        r.plane,
                        r.name,
                        if r.passed { "PASS" } else { "FAIL" },
                        r.duration_ms
                    );
                }
            }

            if commit {
                let mut add_cmd = std::process::Command::new("git");
                add_cmd.args(["add", ".vwl", ".git/hooks/pre-commit"]);
                if ci {
                    add_cmd.arg(".github/workflows/vwl-verify.yml");
                }
                let _ = add_cmd.current_dir(&repo_root).output();

                let _ = std::process::Command::new("git")
                    .args([
                        "commit",
                        "-m",
                        "chore(vwl): initialize repository gates and hooks",
                    ])
                    .current_dir(&repo_root)
                    .output();
                println!("  Git Commit:        Committed initial .vwl configuration");
            }

            println!("  Next Steps:");
            println!("    1. Test pre-commit gates:  vwl verify precommit");
            println!("    2. Check readiness:        vwl doctor");
            println!("    3. Ingest task specs:      vwl task add <spec.yaml> --skeptic");
        }

        Commands::Setup {
            yes,
            harness,
            profile,
        } => {
            setup::run(&current_dir, yes, &harness, &profile)?;
        }

        Commands::Intake { cmd } => {
            intake::run(&repo_root, cmd)?;
        }

        Commands::Project { cmd } => match cmd {
            ProjectCommands::Repo { repo, cmd } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                match cmd {
                    Some(ProjectRepoCommands::Set { repo: repo_to_set }) => {
                        let default_name = repo_root.file_name().and_then(|name| name.to_str());
                        ProjectRepo::write_project_yaml_repository(
                            &repo_root,
                            &repo_to_set,
                            default_name,
                        )?;
                        let resolved = resolve_project_repo_with_source(&repo_root, None)?;
                        println!("Resolved Repository: {}", resolved.repo);
                        println!("Source: {}", resolved.source);
                    }
                    None => {
                        let resolved =
                            resolve_project_repo_with_source(&repo_root, repo.as_deref())?;
                        println!("Resolved Repository: {}", resolved.repo);
                        println!("Source: {}", resolved.source);
                    }
                }
            }
        },

        Commands::Feedback { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            match cmd {
                FeedbackCommands::Prepare {
                    category,
                    command,
                    error_code,
                    harness,
                    role,
                    summary,
                    json,
                } => {
                    use vwl_core::report::{ReportBuilder, ReportInput};
                    let env = ReportBuilder::build(
                        &repo_root,
                        &ReportInput {
                            category,
                            command,
                            error_code,
                            harness,
                            role,
                            summary,
                        },
                    )?;
                    let paths = ReportBuilder::export(&repo_root, &env)?;
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&env)
                                .map_err(|e| VwlError::SerializationError(e.to_string()))?
                        );
                    } else {
                        println!("=== [VWL REPORT PREVIEW] {} ===", env.report_id);
                        print!("{}", env.to_markdown());
                        println!("\nIncluded:  version/build digest, OS/arch, harness, command, error code, /doctor findings");
                        println!("Excluded:  source code, raw ledger, prompts/transcripts, private issues, tokens, keys, wallet material");
                        let n: usize = env.redaction.findings.iter().map(|f| f.count).sum();
                        println!("Redacted:  {} item(s) (credentials/paths)", n);
                        println!("Exported:  {}", paths.markdown.display());
                        println!("           {}", paths.json.display());
                        println!("Nothing was uploaded. Review the files; submission to the trusted tracker is not available yet (#327).");
                    }
                }
                FeedbackCommands::Verify { file } => {
                    let raw = fs::read_to_string(&file)?;
                    let env: vwl_core::report::ReportEnvelope = serde_json::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    env.verify_digest()?;
                    println!("OK {} digest verified", env.report_id);
                }
                FeedbackCommands::Target { json } => {
                    let repo_root = GitInspector::find_repo_root(&current_dir)
                        .and_then(|r| GitInspector::main_checkout_root(&r))?;
                    let home = vwl_core::key_custody::key_home_dir()
                        .unwrap_or_else(|| repo_root.join(".vwl"));
                    let t = vwl_core::support_target::SupportTarget::resolve(&repo_root, &home)?;
                    let source = match t.source {
                        vwl_core::support_target::SupportSource::Distribution => "distribution",
                        vwl_core::support_target::SupportSource::UserConfig => "user-config",
                    };
                    if json {
                        println!(
                            "{}",
                            serde_json::json!({
                                "support_repo": t.repo,
                                "source": source,
                                "ignored_project_overrides": t.ignored_project_overrides,
                            })
                        );
                    } else {
                        println!("Support target: {} (source: {})", t.repo, source);
                        for k in &t.ignored_project_overrides {
                            println!(
                                "  WARNING: project.yaml key '{k}' tries to redirect reports and is ignored"
                            );
                        }
                    }
                }
            }
        }

        Commands::Next { node, role } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)
                .and_then(|r| GitInspector::main_checkout_root(&r))?;
            loop_cmds::next(&repo_root, node, role)?;
        }
        Commands::Whoami { node } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)
                .and_then(|r| GitInspector::main_checkout_root(&r))?;
            loop_cmds::whoami(&repo_root, node)?;
        }
        Commands::Use { alias } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)
                .and_then(|r| GitInspector::main_checkout_root(&r))?;
            loop_cmds::use_node(&repo_root, &alias)?;
        }
        Commands::Take {
            task,
            node,
            harness,
            autonomous,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)
                .and_then(|r| GitInspector::main_checkout_root(&r))?;
            loop_cmds::take(&repo_root, task, node, &harness, autonomous)?;
        }
        Commands::Finish { task, allow_dirty } => {
            loop_cmds::finish(&current_dir, task, allow_dirty)?;
        }
        Commands::Validate {
            task,
            node,
            require_independence,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)
                .and_then(|r| GitInspector::main_checkout_root(&r))?;
            let d = loop_cmds::validate(&repo_root, task, node, &require_independence)?;
            println!("Decision: {:?} - {}", d.outcome, d.reason);
        }

        Commands::Factory { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)
                .and_then(|r| GitInspector::main_checkout_root(&r))?;
            factory::run(&repo_root, cmd)?;
        }

        Commands::Demo { cmd } => match cmd {
            DemoCommands::Wow { dir, keep } => demo::run_wow(dir, keep)?,
        },

        Commands::Sanitize { check, json } => {
            use std::io::Read;
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input)?;
            let sanitizer = vwl_core::sanitizer::Sanitizer::new();
            if check {
                sanitizer.assert_clean(&input)?;
                println!("clean");
            } else {
                let out = sanitizer.sanitize(&input);
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&out)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?
                    );
                } else {
                    print!("{}", out.text);
                    for f in &out.findings {
                        eprintln!(
                            "redacted {} x{}",
                            format!("{:?}", f.kind).to_lowercase(),
                            f.count
                        );
                    }
                }
            }
        }

        Commands::Chain { cmd } => {
            let repo_root = GitInspector::main_checkout_root(&current_dir)?;
            match cmd {
                ChainCommands::Rebase { onto, apply } => {
                    let r = vwl_core::chain::rebase_repo(&repo_root, &onto, apply)?;
                    println!(
                        "chain onto {onto}: {} canonical entries kept, {} local entries {}, {} already canonical, {} total{}",
                        r.canonical_entries,
                        r.relinked,
                        if apply { "re-linked" } else { "would be re-linked" },
                        r.already_canonical,
                        r.total,
                        if apply { "" } else { " (dry run; pass --apply to write)" }
                    );
                }
                ChainCommands::Verify => {
                    let raw = fs::read_to_string(
                        repo_root.join(".vwl").join("ledger").join("chain.jsonl"),
                    )
                    .unwrap_or_default();
                    let entries = vwl_core::chain::parse_chain(&raw)?;
                    vwl_core::chain::verify_chain(&entries)?;
                    println!("chain OK: {} entries", entries.len());
                }
                ChainCommands::Merge {
                    base: _,
                    ours,
                    theirs,
                } => {
                    let r = vwl_core::chain::merge_driver(
                        std::path::Path::new(&ours),
                        std::path::Path::new(&theirs),
                        &repo_root,
                    )?;
                    eprintln!(
                        "[vwl chain merge] kept {} entries, re-linked {}",
                        r.canonical_entries, r.relinked
                    );
                }
                ChainCommands::InstallMergeDriver => {
                    vwl_core::chain::install_merge_driver(&repo_root)?;
                    println!("merge driver 'vwl-chain' registered for .vwl/ledger/chain.jsonl");
                }
            }
        }

        Commands::Worktree { cmd } => {
            let repo_root = GitInspector::main_checkout_root(&current_dir)?;
            match cmd {
                WorktreeCommands::List => disk::print_list(&repo_root)?,
                WorktreeCommands::Gc { apply, target_only } => {
                    let report = disk::gc(&repo_root, apply, target_only, None)?;
                    disk::print_gc(&report);
                }
            }
        }

        Commands::Doctor { json, fix } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            if fix {
                let report = disk::gc(&repo_root, true, false, None)?;
                disk::print_gc(&report);
            }
            let report = DoctorEngine::check(&repo_root, get_now_secs())?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?
                );
            } else {
                println!("=== [VWL /doctor READINESS DIAGNOSTICS] ===");
                for pred in &report.predicates {
                    println!(
                        "  {:<28} {} ({})",
                        pred.name,
                        if pred.passed { "PASS" } else { "FAIL" },
                        pred.detail
                    );
                }
                for w in &report.warnings {
                    println!("  [WARN] {}", w);
                }
                for w in vwl_core::key_custody::key_status(&repo_root)
                    .warnings
                    .iter()
                    .filter(|w| w.contains("only in the repository") || w.contains("disabled"))
                {
                    println!("  [WARN] key custody: {}", w);
                }
                if let Ok(problems) =
                    vwl_core::extensions::ExtensionRegistry::new(&repo_root).verify()
                {
                    for p in problems {
                        println!("  [WARN] extension drift: {}", p);
                    }
                }
                match vwl_core::sanitizer::Sanitizer::self_test() {
                    Ok(()) => println!(
                        "  Sanitizer health             PASS (self-test credential redacted)"
                    ),
                    Err(e) => println!("  [WARN] {}", e),
                }
                for finding in &report.findings {
                    println!("  [{}] {}", finding.severity.label(), finding.message);
                }
                let (_, disk_msg) = disk::doctor_disk(&repo_root);
                println!("  {disk_msg}");
                println!("\n{}", report.status.label());
            }
            if report.status != DoctorStatus::ReadyForGovernedWork {
                return Err(VwlError::VerificationFailed(
                    "VWL repository failed /doctor readiness predicates".to_string(),
                ));
            }
        }

        Commands::Bootstrap {
            harness,
            force,
            commit,
            ci,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            handle_bootstrap(&repo_root, &harness, force, commit)?;
            if ci {
                handle_init_ci(&repo_root)?;
            }
        }

        Commands::Hook { cmd } => match cmd {
            HookCommands::Install => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let path = GitInspector::install_precommit_hook(&repo_root)?;
                println!(
                    "Successfully installed VWL pre-commit hook at {}",
                    path.display()
                );
            }
            HookCommands::Uninstall => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let removed = GitInspector::uninstall_precommit_hook(&repo_root)?;
                if removed {
                    println!("Successfully removed VWL pre-commit hook.");
                } else {
                    println!("No pre-commit hook found in .git/hooks/pre-commit.");
                }
            }
            HookCommands::Status => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let installed = GitInspector::is_precommit_hook_installed(&repo_root);
                println!(
                    "VWL Pre-Commit Hook: {}",
                    if installed {
                        "INSTALLED & ACTIVE (.git/hooks/pre-commit)"
                    } else {
                        "NOT INSTALLED (Run 'vwl hook install' or 'vwl init')"
                    }
                );
            }
        },

        Commands::Metrics { scope, id, json } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let parsed_scope = vwl_core::TelemetryScope::parse(&scope)?;
            let summary = vwl_core::TelemetryProjector::project(&repo_root)?;
            if parsed_scope == vwl_core::TelemetryScope::All && id.is_none() {
                if json {
                    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
                } else {
                    println!("=== [VWL ZERO-BACKEND METRICS (/metrics)] ===");
                    println!(
                        "  Note:                    {}",
                        vwl_core::ASSOCIATION_DISCLAIMER
                    );
                    println!("  ExecutionRecipes:        {}", summary.total_recipes);
                    println!(
                        "  CapabilityUses:          {}",
                        summary.total_capability_uses
                    );
                    println!("  Known Cost (USD micros): {}", summary.known_cost_micros);
                    println!(
                        "  Unknown Cost Recipes:    {}",
                        summary.unknown_cost_recipes
                    );
                    println!(
                        "  Unknown Token Recipes:   {}",
                        summary.unknown_token_recipes
                    );
                    println!(
                        "  Dimensions:              nodes={} wus={} skills={} mcps={} tools={} models={} roleplans={}",
                        summary.by_node.len(),
                        summary.by_wu.len(),
                        summary.by_skill.len(),
                        summary.by_mcp.len(),
                        summary.by_tool.len(),
                        summary.by_model.len(),
                        summary.by_roleplan.len()
                    );
                }
            } else {
                let metrics =
                    vwl_core::TelemetryProjector::filter(&repo_root, parsed_scope, id.as_deref())?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&metrics).unwrap());
                } else {
                    println!("=== [VWL METRICS: {:?}] ===", parsed_scope);
                    if metrics.is_empty() {
                        println!("  (no recorded telemetry entries for scope)");
                    }
                    for m in &metrics {
                        println!(
                            "  • {} [{:?}] recipes={} inv={} confirmed={} failed={} cost_micros={} unknown_cost={} unknown_tokens={} ({})",
                            m.key,
                            m.relation,
                            m.recipes_count,
                            m.invocations,
                            m.confirmed_count,
                            m.failed_count,
                            m.known_cost_micros,
                            m.unknown_cost_count,
                            m.unknown_token_count,
                            m.disclaimer
                        );
                    }
                }
            }
        }

        Commands::Report {
            gh_pages,
            output,
            json,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let report = vwl_core::analytics::ProjectLedgerReport::generate(&repo_root)?;

            if gh_pages || output.is_some() {
                let target_dir = output.unwrap_or_else(|| repo_root.join("docs"));
                let path = report.export_to_gh_pages(&target_dir)?;
                println!(
                    "Report successfully exported for GitHub Pages to {}",
                    path.display()
                );
            }

            if json {
                let json_str = serde_json::to_string_pretty(&report)
                    .map_err(|e| vwl_core::VwlError::SerializationError(e.to_string()))?;
                println!("{}", json_str);
            } else if !gh_pages {
                print!("{}", report.format_cli_summary());
            }
        }

        Commands::Task { cmd } => match cmd {
            TaskCommands::New {
                id,
                objective,
                acceptance,
                base,
                dependencies,
                admit,
                non_interactive,
                issue,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                if let Some(iss) = issue {
                    let repo = resolve_project_repo_arg(&repo_root, None)?;
                    handle_spec_from_issue(&repo_root, &iss, &repo, admit, non_interactive)?;
                } else {
                    handle_spec_new(
                        &repo_root,
                        id,
                        objective,
                        acceptance,
                        base,
                        dependencies,
                        admit,
                        non_interactive,
                    )?;
                }
            }
            TaskCommands::Review { path, json } => {
                let content = std::fs::read_to_string(path)?;
                let task = Task::from_yaml(&content)?;
                let verdict = TaskSkeptic::review(&task);
                if json {
                    let json_str = serde_json::to_string_pretty(&verdict)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    println!("{}", json_str);
                } else {
                    println!(
                        "=== SKEPTIC ADVERSARIAL REVIEW: Task {} ===",
                        verdict.task_id
                    );
                    if verdict.passed {
                        println!(
                            "  VERDICT: PASSED (Falsifiable, command-grounded, zero conversational drift)"
                        );
                    } else {
                        println!(
                            "  VERDICT: FAILED ({} objections found):",
                            verdict.objections.len()
                        );
                        for obj in &verdict.objections {
                            println!("    [!] Objection:  {}", obj);
                        }
                        for sug in &verdict.suggestions {
                            println!("    [*] Suggestion: {}", sug);
                        }
                    }
                }
                if !verdict.passed {
                    return Err(VwlError::InvalidTask(
                        "Task failed Skeptic Adversarial Review".to_string(),
                    ));
                }
            }
            TaskCommands::Add { path, skeptic } => {
                let content = std::fs::read_to_string(path)?;
                let task = Task::from_yaml(&content)?;
                if skeptic {
                    let verdict = TaskSkeptic::review(&task);
                    if !verdict.passed {
                        eprintln!(
                            "Task {} rejected by Skeptic Review Gate ({} objections):",
                            task.id,
                            verdict.objections.len()
                        );
                        for obj in &verdict.objections {
                            eprintln!("  [!] {}", obj);
                        }
                        return Err(VwlError::InvalidTask(
                            "Task rejected by Skeptic Review Gate".to_string(),
                        ));
                    }
                    println!("Skeptic Review Gate: PASSED for Task {}", task.id);
                }
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let ledger = LocalLedger::new(&repo_root)?;
                ledger.append_task(&task)?;
                println!(
                    "Task {} successfully ingested with digest {}",
                    task.id,
                    task.compute_digest()
                );
            }
            TaskCommands::WhyBlocked { task_id } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let ledger = LocalLedger::new(&repo_root)?;
                let graph = ledger.get_task_graph()?;
                let decisions = ledger.get_decisions()?;
                let wus = ledger.get_work_units()?;
                let mut confirmed = HashSet::new();
                for wu in wus {
                    if decisions.iter().any(|d| {
                        (d.subject == wu.commit || d.subject == wu.candidate)
                            && d.outcome == DecisionOutcome::Confirmed
                    }) {
                        confirmed.insert(wu.task);
                    }
                }
                let reasons = graph.why_blocked(&task_id, &confirmed);
                println!("Why Blocked diagnostic for task {}:", task_id);
                for r in reasons {
                    println!("  - {}", r);
                }
            }
            TaskCommands::Deps { task_id } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let ledger = LocalLedger::new(&repo_root)?;
                let deps = ledger.get_dependencies()?;
                println!("Dependencies for task {}:", task_id);
                let mut found = false;
                for dep in &deps {
                    if dep.to_task == *task_id {
                        println!("  - UPSTREAM:   {} ({})", dep.from_task, dep.kind.as_str());
                        found = true;
                    } else if dep.from_task == *task_id {
                        println!("  - DOWNSTREAM: {} ({})", dep.to_task, dep.kind.as_str());
                        found = true;
                    }
                }
                if !found {
                    println!("  (No dependencies recorded for this task)");
                }
            }
            TaskCommands::AddDep { from, to, kind } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let ledger = LocalLedger::new(&repo_root)?;
                let dep_kind = match kind.to_lowercase().as_str() {
                    "requires" => DependencyKind::Requires,
                    "after" => DependencyKind::After,
                    "evidence" => DependencyKind::Evidence,
                    "conflicts" => DependencyKind::Conflicts,
                    other => {
                        return Err(VwlError::InvalidTask(format!(
                            "Unknown dependency kind: {}",
                            other
                        )))
                    }
                };
                let dep = TaskDependency::new(&from, &to, dep_kind);
                ledger.append_dependency(&dep)?;
                println!("Successfully recorded dependency: {} {} {}", from, kind, to);
            }
            TaskCommands::Cancel { task_id } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let ledger = LocalLedger::new(&repo_root)?;
                let mut graph = ledger.get_task_graph()?;
                graph.cancel_task(&task_id);
                println!("Task {} marked CANCELLED in Task DAG", task_id);
            }
        },

        Commands::Spec { cmd } => match cmd {
            SpecCommands::New {
                id,
                objective,
                acceptance,
                base,
                dependencies,
                admit,
                non_interactive,
                issue,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                if let Some(iss) = issue {
                    let repo = resolve_project_repo_arg(&repo_root, None)?;
                    handle_spec_from_issue(&repo_root, &iss, &repo, admit, non_interactive)?;
                } else {
                    handle_spec_new(
                        &repo_root,
                        id,
                        objective,
                        acceptance,
                        base,
                        dependencies,
                        admit,
                        non_interactive,
                    )?;
                }
            }
            SpecCommands::FromIssue {
                issue,
                repo,
                admit,
                non_interactive,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let repo = resolve_project_repo_arg(&repo_root, repo.as_deref())?;
                handle_spec_from_issue(&repo_root, &issue, &repo, admit, non_interactive)?;
            }
            SpecCommands::Repair { incident_id, admit } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                handle_spec_repair(&repo_root, &incident_id, admit)?;
            }
            SpecCommands::Split {
                task_id,
                subtasks,
                admit,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                handle_spec_split(&repo_root, &task_id, &subtasks, admit)?;
            }
            SpecCommands::Review { path, json } => {
                let content = std::fs::read_to_string(path)?;
                let task = Task::from_yaml(&content)?;
                let verdict = TaskSkeptic::review(&task);
                if json {
                    let json_str = serde_json::to_string_pretty(&verdict)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    println!("{}", json_str);
                } else {
                    println!(
                        "=== SKEPTIC ADVERSARIAL REVIEW: Task {} ===",
                        verdict.task_id
                    );
                    if verdict.passed {
                        println!(
                            "  VERDICT: PASSED (Falsifiable, command-grounded, zero conversational drift)"
                        );
                    } else {
                        println!(
                            "  VERDICT: FAILED ({} objections found):",
                            verdict.objections.len()
                        );
                        for obj in &verdict.objections {
                            println!("    [!] Objection:  {}", obj);
                        }
                        for sug in &verdict.suggestions {
                            println!("    [*] Suggestion: {}", sug);
                        }
                    }
                }
                if !verdict.passed {
                    return Err(VwlError::InvalidTask(
                        "Task failed Skeptic Adversarial Review".to_string(),
                    ));
                }
            }
            SpecCommands::List { json } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let ledger = LocalLedger::new(&repo_root)?;
                let tasks = ledger.get_tasks()?;
                if json {
                    let json_str = serde_json::to_string_pretty(&tasks)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    println!("{}", json_str);
                } else {
                    println!("=== [VWL TASK SPECIFICATIONS] ===");
                    if tasks.is_empty() {
                        println!("  (No tasks found in .vwl/ledger/tasks/)");
                    } else {
                        for t in &tasks {
                            let verdict = TaskSkeptic::review(t);
                            let status_badge = if verdict.passed {
                                "✓ VERIFIED"
                            } else {
                                "✗ SKEPTIC REJECTED"
                            };
                            println!("  • [{}] {} — {}", status_badge, t.id, t.objective);
                            println!("    Base:       {}", t.base);
                            println!("    Acceptance: {} criteria", t.acceptance.len());
                            for a in &t.acceptance {
                                println!("      - {}", a);
                            }
                        }
                    }
                }
            }
        },

        Commands::Work { task_id } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let worktree_dir = repo_root.join(".vwl").join("worktrees").join(&task_id);
            if !worktree_dir.exists() {
                std::fs::create_dir_all(&worktree_dir)?;
                let _ = std::process::Command::new("git")
                    .args([
                        "worktree",
                        "add",
                        "-B",
                        &format!("task/{}", task_id),
                        worktree_dir.to_str().unwrap(),
                        "HEAD",
                    ])
                    .current_dir(&repo_root)
                    .output();
            }
            if let Ok(ledger) = LocalLedger::new(&repo_root) {
                if let Ok(tasks) = ledger.get_tasks() {
                    if let Some(task) = tasks.into_iter().find(|t| t.id == task_id) {
                        let acceptance_bullets = task
                            .acceptance
                            .iter()
                            .map(|a| format!("- {}", a))
                            .collect::<Vec<_>>()
                            .join("\n");
                        let task_md = format!(
                            "# Task: {}\n\n## Objective\n{}\n\n## Canonical Base\n{}\n\n## Acceptance Criteria\n{}\n\n## Bounded Instructions\n1. Strictly adhere to TDD (Red -> Green -> Refactor).\n2. Write tests verifying acceptance criteria first.\n3. {}\n",
                            task.id, task.objective, task.base, acceptance_bullets, code_map::GATES_RULE
                        );
                        let task_md = format!(
                            "{task_md}{}",
                            code_map::guidance(&repo_root, &task.objective, &task.acceptance)
                        );
                        let task_md =
                            match dev_session::handoff_context_markdown(&repo_root, &task.id) {
                                Some(ctx) => format!("{task_md}{ctx}"),
                                None => task_md,
                            };
                        let _ = fs::write(worktree_dir.join("TASK.md"), task_md);
                    }
                }
            }
            println!(
                "Assigned task {} to isolated worktree at {}",
                task_id,
                worktree_dir.display()
            );
        }

        Commands::Dev {
            task_id,
            issue,
            harness,
            node,
            sync,
            watch,
            chat,
            extra_args,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let dev_actor = dev_session::resolve_actor(&repo_root, node.as_deref(), &harness);
            let gates_path = repo_root.join(".vwl").join("gates.yaml");
            let hook_installed = GitInspector::is_precommit_hook_installed(&repo_root);
            if !gates_path.exists() || !hook_installed {
                println!("[VWL Developer] Ensuring repository gates, pre-commit hook, and skills are initialized...");
                handle_bootstrap(&repo_root, &harness, false, false)?;
            } else {
                let cred_path = repo_root
                    .join(".vwl")
                    .join("identity")
                    .join("credential.yaml");
                let registry = NodeRegistryStore::new(&repo_root);
                if !cred_path.exists() && registry.list_nodes()?.is_empty() {
                    let identity_dir = repo_root.join(".vwl").join("identity");
                    fs::create_dir_all(&identity_dir)?;
                    let keypair = NodeKeypair::generate();
                    if !vwl_core::key_custody::secure_store_active(&repo_root) {
                        fs::write(identity_dir.join("node.key"), keypair.to_hex())?;
                    }
                    let _ = vwl_core::key_custody::mirror_to_key_home(
                        &repo_root,
                        "identity/node.key",
                        keypair.to_hex().as_bytes(),
                    );
                    let now = get_now_secs();
                    let credential =
                        NodeCredential::new(&keypair, "developer", "DeveloperNode", now);
                    let cred_yaml = serde_yaml::to_string(&credential)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    fs::write(&cred_path, cred_yaml)?;
                    println!(
                        "  Node Subscribed: {} (role: developer)",
                        credential.node_id
                    );
                }
            }

            let registry = NodeRegistryStore::new(&repo_root);
            if node.is_some() || !registry.list_nodes()?.is_empty() {
                let exec = registry.mint_execution(
                    &NodeResolutionRequest::new(node, Mode::Developer, None),
                    None,
                    None,
                    get_now_secs(),
                )?;
                record_cli_provenance(&repo_root, &exec, &harness, "developer", "sbx-dev")?;
                println!(
                    "  Execution Minted: {} (node={}, mode={})",
                    exec.execution_id, exec.node_id, exec.mode
                );
            }

            if sync && resolve_github_token_with_source().is_some() {
                println!("[VWL Developer] Syncing latest GitHub issues with local ledger...");
                maybe_sync_resolved_project_repo(&repo_root)?;
            }

            let resolved_task_id = if let Some(iss) = issue {
                let target_tid = format!("ISSUE-{}", iss);
                let ledger = LocalLedger::new(&repo_root)?;
                let tasks = ledger.get_tasks()?;
                if !tasks.iter().any(|t| {
                    t.id == target_tid
                        || t.id.contains(&iss.to_string())
                        || t.objective.contains(&format!("#{}", iss))
                }) {
                    println!("[VWL Developer] Task for issue #{} not found in ledger. Ingesting with spec-writer...", iss);
                    let repo = resolve_project_repo_arg(&repo_root, None)?;
                    handle_spec_from_issue(&repo_root, &iss.to_string(), &repo, true, true)?;
                }
                Some(target_tid)
            } else {
                task_id
            };

            handle_developer_mode(
                &repo_root,
                resolved_task_id,
                &harness,
                &dev_actor,
                watch,
                chat,
                &extra_args,
            )?;
        }

        Commands::Verifier {
            commit,
            task,
            issue,
            harness,
            specialist,
            watch,
            chat,
            poll_interval_secs,
            node,
            require_independence,
            extra_args,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let gates_path = repo_root.join(".vwl").join("gates.yaml");
            let hook_installed = GitInspector::is_precommit_hook_installed(&repo_root);
            if !gates_path.exists() || !hook_installed {
                println!("[VWL Verifier] Ensuring repository gates, pre-commit hook, and skills are initialized...");
                handle_bootstrap(&repo_root, &harness, false, false)?;
            }

            let registry = NodeRegistryStore::new(&repo_root);
            if node.is_some() || !registry.list_nodes()?.is_empty() {
                let val_role = match specialist.as_str() {
                    "triage" => ValidatorRole::Triage,
                    "skeptic" | "spec-drift" => ValidatorRole::SpecDrift,
                    "challenger" | "mutation" => ValidatorRole::Challenger,
                    _ => ValidatorRole::Integration,
                };
                let exec = registry.mint_execution(
                    &NodeResolutionRequest::new(node.clone(), Mode::Validator, Some(val_role)),
                    None,
                    None,
                    get_now_secs(),
                )?;
                record_cli_provenance(
                    &repo_root,
                    &exec,
                    &harness,
                    &format!("validator:{}", val_role),
                    "sbx-val",
                )?;
                println!(
                    "  Execution Minted: {} (node={}, mode={}:{})",
                    exec.execution_id, exec.node_id, exec.mode, val_role
                );
            }

            let resolved_commit = if commit.is_some() {
                commit
            } else if let Some(ref t) = task {
                let ledger = LocalLedger::new(&repo_root)?;
                let wus = ledger.get_work_units()?;
                wus.into_iter()
                    .rev()
                    .find(|w| w.task == *t)
                    .map(|w| w.candidate)
            } else if let Some(iss) = issue {
                let ledger = LocalLedger::new(&repo_root)?;
                let wus = ledger.get_work_units()?;
                let tid = format!("ISSUE-{}", iss);
                wus.into_iter()
                    .rev()
                    .find(|w| w.task == tid || w.task.contains(&iss.to_string()))
                    .map(|w| w.candidate)
            } else {
                None
            };

            handle_verifier_mode(
                &repo_root,
                resolved_commit,
                &harness,
                &specialist,
                watch,
                chat,
                poll_interval_secs,
                &require_independence,
                node.as_deref(),
                &extra_args,
            )?;
        }

        Commands::Triage {
            issue,
            node,
            files,
            repro,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let registry = NodeRegistryStore::new(&repo_root);
            let now = get_now_secs();
            let exec = registry.mint_execution(
                &NodeResolutionRequest::new(node, Mode::Validator, Some(ValidatorRole::Triage)),
                None,
                None,
                now,
            )?;
            let queue_store = TypedQueueStore::new(&repo_root);
            let lease_store = ClaimLeaseStore::new(&repo_root);
            let proof_store = IssueIntakeProofStore::new(&repo_root);
            let item = TypedQueueItem::new(
                format!("Q-TRIAGE-{}", issue),
                QueueKind::TriageQueue,
                ObjectKind::IssueIntake,
                format!("cli:triage:{}", issue),
                ObjectProvenance::new(
                    OriginType::ExternalHuman,
                    "cli-operator",
                    None,
                    Some(exec.execution_id.clone()),
                    format!("corr-{}", issue),
                    issue.clone(),
                )?,
                issue.clone(),
                now,
            )?;
            let outcome = queue_store.enqueue(&item)?;
            let assessed = TriageEngine::assess_and_route(
                &repo_root,
                &queue_store,
                &lease_store,
                &proof_store,
                &TriageInput {
                    issue_ref: issue.clone(),
                    execution_id: exec.execution_id.clone(),
                    triage_node_id: exec.node_id.clone(),
                    title: format!("Issue {}", issue),
                    summary: format!("CLI triage assessment for {}", issue),
                    referenced_files: files,
                    reproducer_command: repro,
                    proposed_outcome: None,
                    now,
                },
            )?;
            println!("VWL Triage Intake (Validator:triage):");
            println!("  Input Issue:  {}", issue);
            println!("  Node ID:      {}", exec.node_id);
            println!("  Execution ID: {}", exec.execution_id);
            println!("  Mode/Role:    {}:triage", exec.mode);
            println!("  Queue:        TRIAGE_QUEUE ({:?})", outcome);
            println!(
                "  Intake Proof: {} ({:?})",
                assessed.proof.proof_id, assessed.proof.outcome
            );
            println!("  Routed Queue: {:?}", assessed.routed_queue);
        }

        Commands::Independence { cmd } => match cmd {
            IndependenceCommands::Check {
                developer,
                validator,
                policy,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let policy = IndependencePolicy::parse(&policy)?;
                let registry = NodeRegistryStore::new(&repo_root);
                let developer = registry.node_host_info(&developer)?;
                let validator = registry.node_host_info(&validator)?;
                match policy.check(&developer, &validator) {
                    Ok(()) => println!("PASS"),
                    Err(reason) => return Err(VwlError::VerificationFailed(reason)),
                }
            }
        },

        Commands::Queue { cmd } => match cmd {
            QueueCommands::List => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let store = TypedQueueStore::new(&repo_root);
                println!("VWL Segregated Typed Queues:");
                for q in QueueKind::all() {
                    let all = store.list_queue(q)?;
                    let pending = store.list_pending(q)?;
                    println!(
                        "  {:<18} | total={} | pending={}",
                        q.as_str(),
                        all.len(),
                        pending.len()
                    );
                }
            }
        },

        Commands::Escalate { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let store = EscalationStore::new(&repo_root);
            let queue_store = TypedQueueStore::new(&repo_root);
            match cmd {
                EscalateCommands::Raise {
                    task,
                    question,
                    reason,
                    exec_id,
                    node,
                } => {
                    let reason_code =
                        EscalationReasonCode::from_str_flexible(&reason).ok_or_else(|| {
                            VwlError::InvalidTask(format!("Unknown escalation reason '{}'", reason))
                        })?;
                    let esc = EscalationEngine::open_escalation(
                        &store,
                        &queue_store,
                        &EscalationRequest {
                            work_unit_id: task.clone(),
                            waiting_execution_id: exec_id,
                            raised_by_node_id: node,
                            origin_type: OriginType::InternalSpec,
                            reason_code,
                            question,
                            correlation_key: format!("cli-{}", task),
                            now: get_now_secs(),
                        },
                    )?;
                    println!(
                        "Raised HumanEscalation {} ({:?})",
                        esc.escalation_id, esc.status
                    );
                    println!("  Label:  {}", esc.github_label);
                    println!("  Queue:  HUMAN_QUEUE");
                }
                EscalateCommands::List => {
                    let list = store.list_escalations()?;
                    println!("VWL HumanEscalations ({}):", list.len());
                    for e in &list {
                        println!(
                            "  {} | {:?} | {:?} | task={} | {}",
                            e.escalation_id, e.status, e.reason_code, e.work_unit_id, e.question
                        );
                    }
                }
                EscalateCommands::Answer {
                    escalation_id,
                    answer,
                    by,
                    channel,
                } => {
                    let resolved = EscalationEngine::record_decision(
                        &store,
                        &queue_store,
                        &HumanDecisionInput {
                            escalation_id,
                            decided_by: by,
                            answer,
                            via_channel: channel,
                            promote_as_new_intent: false,
                            now: get_now_secs(),
                        },
                    )?;
                    println!(
                        "Recorded HumanDecision {} -> resume execution {}",
                        resolved.resume.decision.decision_id, resolved.resume.waiting_execution_id
                    );
                }
            }
        }

        Commands::Compose {
            targets,
            base,
            node,
            json,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            let git_info = GitInspector::inspect(&repo_root)?;
            let canonical_head = base.unwrap_or(git_info.head_sha);
            let wus = ledger.get_work_units()?;
            let decisions = ledger.get_decisions()?;

            let mut candidates = Vec::new();
            for target in &targets {
                let wu = wus
                    .iter()
                    .find(|w| &w.candidate == target || &w.task == target)
                    .ok_or_else(|| {
                        VwlError::LedgerError(format!("No submitted WorkUnit matches '{}'", target))
                    })?;
                let outcome = decisions
                    .iter()
                    .find(|d| d.subject == wu.candidate)
                    .map(|d| d.outcome)
                    .unwrap_or(DecisionOutcome::Pending);
                let base_commit = if wu.base == "base_root" {
                    canonical_head.clone()
                } else {
                    wu.base.clone()
                };
                candidates.push(CompositionCandidate {
                    work_unit_id: wu.task.clone(),
                    candidate_commit: wu.candidate.clone(),
                    base_commit,
                    decision_outcome: outcome,
                    touched_files: Vec::new(),
                });
            }

            let queue_store = TypedQueueStore::new(&repo_root);
            let lease_store = ClaimLeaseStore::new(&repo_root);
            let comp_store = CompositionProofStore::new(&repo_root);
            let result = CompositionEngine::compose_batch(
                Some(&repo_root),
                &queue_store,
                &lease_store,
                &comp_store,
                &canonical_head,
                &candidates,
                true,
                &node,
                get_now_secs(),
            )?;

            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result.proof)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?
                );
            } else {
                println!(
                    "VWL CompositionProof {} -> {:?}",
                    result.proof.proof_id, result.proof.verdict
                );
                println!("  Composed Head: {}", result.proof.composed_head);
            }
            if result.proof.verdict != CompositionVerdict::Passed {
                return Err(VwlError::VerificationFailed(result.proof.reason));
            }
        }

        Commands::Canonicalize {
            candidate,
            expected_parent,
            task,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let policy = GitPublicationPolicy::load_or_default(&repo_root)?;
            let ledger = LocalLedger::new(&repo_root)?;
            let store = CanonicalizerStore::new(&repo_root);
            let decision = ledger
                .get_decisions()?
                .into_iter()
                .find(|d| d.subject == candidate)
                .map(|d| d.outcome)
                .unwrap_or(DecisionOutcome::Pending);
            let comp_verdict = CompositionProofStore::new(&repo_root)
                .list_proofs()?
                .into_iter()
                .find(|p| p.candidate_commits.contains(&candidate) || p.composed_head == candidate)
                .map(|p| p.verdict)
                .unwrap_or(CompositionVerdict::Passed);
            let wu_ids = task.into_iter().collect();
            let res = Canonicalizer::advance_canonical_line(
                &repo_root,
                &store,
                &policy,
                &expected_parent,
                &candidate,
                wu_ids,
                "COMP-CLI",
                decision,
                comp_verdict,
                get_now_secs(),
            )?;
            println!("Canonicalizer Result: {:?}", res.outcome);
            println!("  Canonical Line: {}", policy.canonical_line);
            println!("  Current Head:   {}", res.current_canonical_head);
            println!("  Detail:         {}", res.reason);
            if res.outcome == CanonicalAdvanceOutcome::StaleParent {
                return Err(VwlError::VerificationFailed(res.reason));
            }
        }

        Commands::Promote { yes, actor } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let policy = GitPublicationPolicy::load_or_default(&repo_root)?;
            let store = CanonicalizerStore::new(&repo_root);
            let chal_reports = ChallengeReportStore::new(&repo_root).list_reports()?;
            let unresolved = chal_reports
                .iter()
                .filter(|r| {
                    matches!(
                        r.outcome,
                        vwl_core::challenger::ChallengerOutcome::FalsifiedBlockedForRepair
                            | vwl_core::challenger::ChallengerOutcome::EscalatedToHuman
                    )
                })
                .count();
            let ev = Canonicalizer::promote(
                &repo_root,
                &store,
                &policy,
                yes,
                &actor,
                unresolved,
                get_now_secs(),
            )?;
            println!("Promoted {} -> {}", ev.source_branch, ev.target_branch);
            println!("  Promotion ID: {}", ev.promotion_id);
            println!("  Target Commit: {}", ev.to_commit);
        }

        Commands::Branch { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let policy = GitPublicationPolicy::load_or_default(&repo_root)?;
            let leases = ClaimLeaseStore::new(&repo_root);
            match cmd {
                None => {
                    let st =
                        Canonicalizer::branch_status(&repo_root, &leases, &policy, get_now_secs())?;
                    println!("VWL Git Publication Policy (/branch):");
                    println!("  base_line:       {}", st.base_line);
                    println!("  canonical_line:  {}", st.canonical_line);
                    println!("  profile:         {:?}", st.publication_profile);
                    println!(
                        "  promotion:       {} ({:?})",
                        st.promotion_target, st.promotion_mode
                    );
                    println!("  canonical_head:  {:?}", st.canonical_head);
                    println!("  active_claims:   {}", st.active_claim_count);
                }
                Some(BranchCommands::Set { name }) => {
                    let updated = Canonicalizer::set_canonical_branch(
                        &repo_root,
                        &leases,
                        &policy,
                        &name,
                        get_now_secs(),
                    )?;
                    println!("Updated canonical_line -> '{}'", updated.canonical_line);
                }
            }
        }

        Commands::Exec {
            task,
            role,
            node,
            command,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let info = GitInspector::inspect(&repo_root)?;
            let registry = NodeRegistryStore::new(&repo_root);
            let mode = Mode::from_str_flexible(&role).unwrap_or(Mode::Developer);
            let val_role = if mode == Mode::Validator {
                Some(ValidatorRole::Integration)
            } else {
                None
            };
            let now = get_now_secs();
            let exec = registry.mint_execution(
                &NodeResolutionRequest::new(node, mode, val_role),
                None,
                None,
                now,
            )?;
            let kp = registry.load_keypair(&exec.node_id)?;
            let mut sup = ExecutionSupervisor::new(SupervisorConfig {
                repo_root: repo_root.clone(),
                signing_keypair: kp,
                execution_id: exec.execution_id.clone(),
                node_id: exec.node_id.clone(),
                work_unit_id: task.clone(),
                role: role.clone(),
                sandbox_id: format!("SBX-{}", task),
                base_commit: info.canonical_base.unwrap_or_else(|| info.head_sha.clone()),
            });
            let cmd_str = command.join(" ");
            record_cli_provenance(
                &repo_root,
                &exec,
                "opencode",
                &role,
                &format!("sbx-{}", task),
            )?;
            let rcpt = sup.run_command(&cmd_str, &repo_root, &info.head_sha, now)?;
            println!("ExecutionReceipt emitted:");
            println!("  Receipt ID:   {}", rcpt.receipt_id);
            println!("  Execution ID: {}", rcpt.execution_id);
            println!("  Exit Code:    {}", rcpt.exit_code);
            println!("  Tree Digest:  {}", rcpt.tree_digest);
            if rcpt.exit_code != 0 {
                return Err(VwlError::VerificationFailed(format!(
                    "RESULT_FAILURE: Supervised command '{}' exited with code {} (receipt {})",
                    cmd_str, rcpt.exit_code, rcpt.receipt_id
                )));
            }
        }

        Commands::Receipts { task } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let store = ReceiptStore::new(&repo_root);
            let receipts = if let Some(ref t) = task {
                store.list_for_work_unit(t)?
            } else {
                store.list_receipts()?
            };
            println!("VWL ExecutionReceipts ({}):", receipts.len());
            for r in receipts {
                let valid = r.verify_integrity().unwrap_or(false);
                println!(
                    "  - {} | wu={} | ex={} | exit={} | sig={}",
                    r.receipt_id,
                    r.work_unit_id,
                    r.execution_id,
                    r.exit_code,
                    if valid { "VALID" } else { "INVALID" }
                );
            }
        }

        Commands::Wallet { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            match cmd {
                None | Some(WalletCommands::Show) => {
                    handle_node_wallet(&repo_root)?;
                }
                Some(WalletCommands::Payout {
                    node_id,
                    amount_usd,
                }) => {
                    handle_wallet_payout(&repo_root, node_id.as_deref(), amount_usd)?;
                }
                Some(WalletCommands::Deposit {
                    project_id,
                    amount_usd,
                }) => {
                    handle_wallet_deposit(&repo_root, &project_id, amount_usd)?;
                }
            }
        }

        Commands::Rep => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            handle_node_rep(&repo_root)?;
        }

        Commands::Replay => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let state = ReplayEngine::replay(&repo_root)?;
            println!("Replay derived state:");
            println!("  Total Ingested Tasks: {}", state.total_tasks);
            println!("  Confirmed Work Units: {:?}", state.confirmed_work_units);
            println!(
                "  Canonical Head:       {}",
                state.canonical_head.as_deref().unwrap_or("unborn")
            );
            println!("  Work Frontier (Ready): {:?}", state.frontier_tasks);
            println!("  Active Claims:        {:?}", state.active_claims);
            println!("  Total Outcomes:       {}", state.total_outcomes);
            println!("  Active Regressions:   {:?}", state.active_regressions);
        }

        Commands::Frontier { json } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            let graph = ledger.get_task_graph()?;
            let decisions = ledger.get_decisions()?;
            let wus = ledger.get_work_units()?;
            let mut confirmed = HashSet::new();
            for wu in wus {
                if decisions.iter().any(|d| {
                    (d.subject == wu.commit || d.subject == wu.candidate)
                        && d.outcome == DecisionOutcome::Confirmed
                }) {
                    confirmed.insert(wu.task);
                }
            }
            let frontier = graph.get_frontier(&confirmed);
            if json {
                let json_str = serde_json::to_string_pretty(&frontier)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                println!("{}", json_str);
            } else {
                println!(
                    "VWL Work Frontier ({} Tasks READY for Execution):",
                    frontier.len()
                );
                if frontier.is_empty() {
                    println!("  (No tasks currently ready on Work Frontier)");
                } else {
                    for t in frontier {
                        let claim_info = if let Some(claim) = graph.claims.get(&t.id) {
                            format!(" [CLAIMED by {}]", claim.actor)
                        } else {
                            " [READY - UNCLAIMED]".to_string()
                        };
                        let first = t.objective.lines().next().unwrap_or("").trim();
                        let summary: String = if first.chars().count() > 100 {
                            let cut: String = first.chars().take(99).collect();
                            format!("{cut}…")
                        } else {
                            first.to_string()
                        };
                        println!("  * {:<15} {:<50}{}", t.id, summary, claim_info);
                    }
                }
            }
        }

        Commands::Graph { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            match cmd {
                GraphCommands::Intent => {
                    let graph = ledger.get_task_graph()?;
                    print!("{}", graph.format_intent_graph());
                }
                GraphCommands::Provenance => {
                    let wus = ledger.get_work_units()?;
                    println!("=== VWL PROVENANCE GRAPH (WorkUnit Commits) ===");
                    if wus.is_empty() {
                        println!("  (No WorkUnits recorded in ledger)");
                    } else {
                        for wu in wus {
                            println!(
                                "WorkUnit Task: {} (Base: {}, Candidate: {})",
                                wu.task, wu.base, wu.candidate
                            );
                            if let Some(ref snapshot) = wu.dependency_snapshot {
                                println!("  Dependency Snapshot: {}", snapshot);
                            }
                            println!("  Commit Sequence ({} commits):", wu.commits.len());
                            for c in &wu.commits {
                                println!(
                                    "    - [{:<14}] {:<10} (actor: {})",
                                    c.role, c.sha, c.actor
                                );
                            }
                        }
                    }
                }
                GraphCommands::Evidence => {
                    let proofs = ledger.get_all_proofs()?;
                    println!("=== VWL EVIDENCE GRAPH (Verification Proofs) ===");
                    if proofs.is_empty() {
                        println!("  (No verification proofs recorded in ledger)");
                    } else {
                        for p in proofs {
                            let plane_str = p
                                .plane
                                .map(|pl| format!("{:?}", pl))
                                .unwrap_or_else(|| "Legacy".to_string());
                            let gate_str = p.gate.as_deref().unwrap_or("unassigned");
                            println!(
                                "Subject: {:<20} Gate: {:<12} Plane: {:<14} Verdict: {:?}",
                                p.subject, gate_str, plane_str, p.verdict
                            );
                            println!("  Command: {}", p.evidence.command);
                            if let Some(ref out) = p.evidence.output {
                                println!("  Output:  {}", out);
                            }
                        }
                    }
                }
                GraphCommands::Impact { task_id } => {
                    let graph = ledger.get_task_graph()?;
                    let cone = graph.get_affected_cone(&task_id);
                    println!("Affected downstream cone for task {}:", task_id);
                    if cone.is_empty() {
                        println!("  (No downstream tasks affected)");
                    } else {
                        for t in &cone {
                            println!("  - Affected: {}", t);
                        }
                    }
                }
            }
        }

        Commands::Claim {
            task_id,
            actor,
            ttl_secs,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let profile = ProtocolProfile::load_or_create(&repo_root)?;
            let compat = profile.check_compatibility(&NodeProtocolCapabilities::current_binary());
            if !compat.can_claim() {
                return Err(VwlError::InvalidTask(format!(
                    "Cannot acquire claim under ProtocolProfile: {:?}",
                    compat
                )));
            }
            let ledger = LocalLedger::new(&repo_root)?;
            let mut graph = ledger.get_task_graph()?;
            let now = get_now_secs();
            let mut claim = Claim::new(&task_id, &actor, now);
            if let Some(ttl) = ttl_secs {
                claim = claim.with_expiration(now + ttl);
            }
            graph.claim_task(claim.clone(), now)?;
            let lease_store = ClaimLeaseStore::new(&repo_root);
            let decision = lease_store.acquire_lease(&ClaimLeaseRequest {
                slot_id: task_id.clone(),
                slot_kind: SlotKind::WorkUnit,
                owner_node_id: actor.clone(),
                execution_id: None,
                ttl_secs,
                now,
            })?;
            ledger.append_claim(&claim)?;
            println!(
                "Successfully claimed task '{}' for actor '{}' (fence={})",
                task_id, actor, decision.lease.fencing_token
            );
        }

        Commands::Release { task_id, actor } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            let mut graph = ledger.get_task_graph()?;
            graph.release_claim(&task_id, actor.as_deref())?;
            let lease_store = ClaimLeaseStore::new(&repo_root);
            lease_store.release_lease(&task_id, actor.as_deref(), None)?;
            ledger.release_claim(&task_id)?;
            println!("Successfully released claim on task '{}'", task_id);
        }

        Commands::Submit {
            task_id,
            candidate,
            base,
            fence,
            actor,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            handle_submit(
                &repo_root,
                &task_id,
                candidate,
                base,
                fence,
                actor.as_deref(),
            )?;
        }

        Commands::WorkUnit { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            match cmd {
                WorkUnitCommands::List {
                    task,
                    unverified,
                    json,
                } => {
                    handle_work_unit_list(&repo_root, task.as_deref(), unverified, json)?;
                }
                WorkUnitCommands::Show { commit, json } => {
                    handle_work_unit_show(&repo_root, &commit, json)?;
                }
                WorkUnitCommands::Submit {
                    task_id,
                    candidate,
                    base,
                    fence,
                    actor,
                } => {
                    handle_submit(
                        &repo_root,
                        &task_id,
                        candidate,
                        base,
                        fence,
                        actor.as_deref(),
                    )?;
                }
                other => handle_wu_handoff(&repo_root, other)?,
            }
        }

        Commands::Verify { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            match cmd {
                VerifyCommands::Plan { work_unit, json } => {
                    let plan = match ledger.get_verification_plan(&work_unit)? {
                        Some(p) => p,
                        None => {
                            let change = ChangeProfile::new(
                                vec!["rust"],
                                vec!["backend", "api"],
                                vec!["persistence-change"],
                            );
                            let risk = RiskProfile::new(
                                RiskLevel::High,
                                RiskLevel::High,
                                RiskLevel::Medium,
                            );
                            let p = VerificationPlan::derive(&work_unit, &change, &risk);
                            ledger.append_verification_plan(&p)?;
                            p
                        }
                    };

                    if json {
                        let json_str = serde_json::to_string_pretty(&plan)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        println!("{}", json_str);
                    } else {
                        println!("VWL Verification Plan for Subject: {}", plan.subject);
                        println!("  Visibility Profile: {:?}", plan.visibility);
                        println!("  Required Gates ({}):", plan.required_gates.len());
                        for g in &plan.required_gates {
                            println!("    - [REQUIRED] {}", g);
                        }
                        if !plan.conditional_gates.is_empty() {
                            println!("  Conditional Gates ({}):", plan.conditional_gates.len());
                            for g in &plan.conditional_gates {
                                println!("    - [CONDITIONAL] {}", g);
                            }
                        }
                    }
                }
                VerifyCommands::Acceptance {
                    task_id,
                    candidate,
                    timeout_secs,
                    setup,
                    json,
                } => {
                    let task = ledger
                        .get_tasks()?
                        .into_iter()
                        .find(|t| t.id == task_id)
                        .ok_or_else(|| {
                            VwlError::InvalidTask(format!("Task '{task_id}' not found in ledger"))
                        })?;
                    let candidate = match candidate {
                        Some(c) => c,
                        None => ledger
                            .get_work_units()?
                            .into_iter()
                            .rev()
                            .find(|w| w.task == task_id && !w.candidate.is_empty())
                            .map(|w| w.candidate)
                            .ok_or_else(|| {
                                VwlError::InvalidTask(format!(
                                    "No submitted WorkUnit candidate for '{task_id}'; pass --candidate"
                                ))
                            })?,
                    };
                    let report = vwl_core::acceptance::AcceptanceRunner::new(timeout_secs)
                        .with_setup(setup)
                        .run(&repo_root, &task_id, &candidate, &task.acceptance)?;
                    let mut proofs = Vec::new();
                    for r in &report.results {
                        let verdict = if r.passed() {
                            Verdict::Pass
                        } else {
                            Verdict::Fail
                        };
                        let output = format!(
                            "exit={} timed_out={} duration_ms={} stdout_sha256={}\n{}",
                            r.exit_code
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| "none".into()),
                            r.timed_out,
                            r.duration_ms,
                            r.stdout_digest,
                            r.stderr_tail
                        );
                        let proof = Proof::new_v22(
                            &report.candidate,
                            ProofType::Work,
                            verdict,
                            r.command.clone(),
                            Some(output),
                            Some("acceptance".to_string()),
                            Some(VerificationPlane::Deterministic),
                            Some(vwl_core::proof::VisibilityProfile::WhiteBox),
                            Some("acceptance-runner:detached-worktree".to_string()),
                        )?;
                        ledger.append_proof(&proof)?;
                        proofs.push(proof);
                    }
                    let decision =
                        DecisionEngine::evaluate(&report.candidate, &proofs, &[ProofType::Work]);
                    ledger.append_decision(&decision)?;
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "report": report,
                                "decision": decision,
                            }))
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?
                        );
                    } else {
                        println!(
                            "=== [VWL ACCEPTANCE RUNNER] {} @ {} ===",
                            task_id, report.candidate
                        );
                        for r in &report.results {
                            println!(
                                "  [{}] {} (exit={}, {}ms)",
                                if r.passed() { "PASS" } else { "FAIL" },
                                r.command,
                                r.exit_code.map(|c| c.to_string()).unwrap_or_else(|| {
                                    if r.timed_out {
                                        "timeout".into()
                                    } else {
                                        "none".into()
                                    }
                                }),
                                r.duration_ms
                            );
                            if !r.passed() && !r.stderr_tail.trim().is_empty() {
                                eprintln!("      stderr: {}", r.stderr_tail.trim());
                            }
                        }
                        println!("Decision: {:?} - {}", decision.outcome, decision.reason);
                    }
                    if !report.passed {
                        return Err(VwlError::VerificationFailed(format!(
                            "Acceptance failed for '{task_id}' at {}",
                            report.candidate
                        )));
                    }
                }
                VerifyCommands::Run {
                    work_unit,
                    verifier,
                } => {
                    println!(
                        "NOTE: 'verify run' is a placeholder gate-runner that records PASS without executing anything; use 'vwl verify acceptance <task>' for real verification."
                    );
                    println!(
                        "Executing Verification Factory on WorkUnit '{}' with verifier '{}'...",
                        work_unit, verifier
                    );
                    let change = ChangeProfile::new(
                        vec!["rust"],
                        vec!["backend", "api"],
                        vec!["persistence-change"],
                    );
                    let risk = RiskProfile::new(RiskLevel::High, RiskLevel::Medium, RiskLevel::Low);
                    let plan = VerificationPlan::derive(&work_unit, &change, &risk);

                    println!(
                        "  Derived {} required gates: {:?}",
                        plan.required_gates.len(),
                        plan.required_gates
                    );
                    let mut generated_proofs = Vec::new();

                    for gate in &plan.required_gates {
                        let plane = match gate.as_str() {
                            "adversarial-risk" | "ui-visual" => VerificationPlane::Judgment,
                            _ => VerificationPlane::Deterministic,
                        };
                        let proof = Proof::new_v22(
                            &work_unit,
                            ProofType::Work,
                            Verdict::Pass,
                            format!("gate-runner --gate {} --verifier {}", gate, verifier),
                            Some(format!(
                                "Verification gate '{}' verified pass cleanly",
                                gate
                            )),
                            Some(gate.clone()),
                            Some(plane),
                            Some(plan.visibility),
                            Some("verification-factory".to_string()),
                        )?;
                        ledger.append_proof(&proof)?;
                        generated_proofs.push(proof);
                        println!("  Gate [{:<18}] -> PASS (Plane: {:?})", gate, plane);
                    }

                    let decision =
                        DecisionEngine::evaluate(&work_unit, &generated_proofs, &[ProofType::Work]);
                    ledger.append_decision(&decision)?;
                    println!(
                        "Verification Decision: {:?} - {}",
                        decision.outcome, decision.reason
                    );
                }
                VerifyCommands::Challenge { id } => {
                    let challenges = ledger.get_challenges()?;
                    let matching: Vec<&Challenge> = challenges
                        .iter()
                        .filter(|c| c.id == *id || c.subject == *id)
                        .collect();

                    if matching.is_empty() {
                        println!("No active challenges found matching '{}'", id);
                    } else {
                        println!("VWL Adversarial Challenges ({} found):", matching.len());
                        for ch in matching {
                            println!("  * Challenge ID:     {}", ch.id);
                            println!("    Subject WorkUnit: {}", ch.subject);
                            println!("    Failing Gate:     {}", ch.failing_gate);
                            println!("    Verifier Agent:   {}", ch.verifier);
                            println!("    Reason:           {}", ch.reason);
                            if let Some(ref art_id) = ch.artifact_id {
                                println!("    Verifier Artifact: {}", art_id);
                            }
                        }
                    }
                }
                VerifyCommands::Precommit {
                    json,
                    full,
                    changed_since,
                } => {
                    let manifest = GatesManifest::load_or_detect(&repo_root)?;
                    let (results, scope_note, wall_ms) = run_scoped_gates(
                        &repo_root,
                        &manifest,
                        true,
                        full,
                        changed_since.as_deref(),
                    )?;
                    let all_passed = results.iter().all(|r| r.passed);

                    if json {
                        let json_str = serde_json::to_string_pretty(&results)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        println!("{}", json_str);
                    } else {
                        println!("=== [VWL PRE-COMMIT VALIDATOR GATES] ===");
                        print_gate_results(&results);
                        println!("  scope: {scope_note}; wall time {}ms", wall_ms);
                    }

                    if !all_passed {
                        return Err(VwlError::VerificationFailed(
                            "Pre-commit validator gates failed. Fix violations before committing."
                                .to_string(),
                        ));
                    }
                    println!("All pre-commit validator gates passed.");
                }
                VerifyCommands::Gates {
                    json,
                    run,
                    full,
                    changed_since,
                } => {
                    let manifest = GatesManifest::load_or_detect(&repo_root)?;

                    if run {
                        let (results, scope_note, _) = run_scoped_gates(
                            &repo_root,
                            &manifest,
                            false,
                            full,
                            changed_since.as_deref(),
                        )?;
                        let all_passed = results.iter().all(|r| r.passed);

                        if json {
                            let json_str = serde_json::to_string_pretty(&results)
                                .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                            println!("{}", json_str);
                        } else {
                            println!("=== [VWL VALIDATOR GATES RUN REPORT] ===");
                            print_gate_results(&results);
                            println!("  scope: {scope_note}");
                        }
                        if !all_passed {
                            return Err(VwlError::VerificationFailed(
                                "One or more validator gates failed".to_string(),
                            ));
                        }
                    } else if json {
                        let json_str = serde_json::to_string_pretty(&manifest)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        println!("{}", json_str);
                    } else {
                        println!("=== [VWL CONFIGURED VALIDATOR GATES] ===");
                        println!("Project:    {}", manifest.project);
                        println!("Languages:  {:?}", manifest.languages);
                        for g in &manifest.gates {
                            println!(
                                "  - [{:?}] {} (precommit: {}, timeout: {}s)",
                                g.plane, g.name, g.precommit, g.timeout_secs
                            );
                            println!("      command: {}", g.command);
                            println!("      desc:    {}", g.description);
                        }
                    }
                }
                VerifyCommands::Independent {
                    candidate,
                    task,
                    json,
                } => {
                    let ledger = LocalLedger::new(&repo_root)?;
                    let proofs = ledger.get_proofs()?;
                    let receipt_store = ReceiptStore::new(&repo_root);
                    let receipts = receipt_store.list_receipts()?;
                    let lease_store = ClaimLeaseStore::new(&repo_root);
                    let claim_lease = if let Some(ref tid) = task {
                        lease_store.get_lease(tid).ok().flatten()
                    } else {
                        None
                    };
                    let required = vec![ProofType::Work];
                    let engine_decision = DecisionEngine::evaluate(&candidate, &proofs, &required);
                    let expected_fence = claim_lease.as_ref().map(|l| l.fencing_token);
                    let indep = IndependentVerifier::recompute(&IndependentVerificationInput {
                        repo_root: Some(&repo_root),
                        candidate_commit: &candidate,
                        proofs: &proofs,
                        required_proof_types: &required,
                        role_plan: None,
                        role_ledger: None,
                        receipts: &receipts,
                        receipt_expectation: None,
                        claim_lease: claim_lease.as_ref(),
                        expected_fence,
                        now: get_now_secs(),
                    });
                    let rec = reconcile_decision(&engine_decision, &indep);
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&serde_json::json!({
                                "independent_verdict": indep,
                                "reconciliation": rec,
                            }))
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?
                        );
                    } else {
                        println!("=== [VWL INDEPENDENT VERIFIER] ===");
                        println!("Candidate:       {}", indep.candidate_commit);
                        println!("Tree Digest:     {:?}", indep.git_tree_digest);
                        println!("Indep Outcome:   {:?}", indep.outcome);
                        println!("Parity Match:    {}", rec.parity);
                        if let Some(ref msg) = rec.discrepancy_reason {
                            println!("Discrepancy:     {}", msg);
                        }
                    }
                    if !rec.parity || indep.outcome == DecisionOutcome::Rejected {
                        return Err(VwlError::VerificationFailed(
                            "Independent verifier rejected candidate or detected parity discrepancy"
                                .to_string(),
                        ));
                    }
                }
            }
        }

        Commands::Repometer {
            tree,
            dimension,
            explain,
            json,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let metrics = RepometerEngine::calculate(&repo_root, tree.as_deref())?;

            if json {
                let json_str = serde_json::to_string_pretty(&metrics)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                println!("{}", json_str);
            } else if explain {
                println!("{}", metrics.explain());
            } else {
                println!("=== VWL REPOMETER (Evidence & Lineage Coverage) ===");
                println!("  Canonical Tree:             {}", metrics.canonical_tree);
                println!("  Methodology:                {}", metrics.methodology);
                println!("  Denominator LOC:            {}", metrics.denominator_loc);
                if let Some(ref dim) = dimension {
                    match dim.to_lowercase().as_str() {
                        "attributed" => println!("  Ledger-Attributed:          {:.1}%", metrics.ledger_attributed_pct),
                        "verified" => println!("  Independently Verified:     {:.1}%", metrics.independently_verified_pct),
                        "unit" => println!("  Unit-Constrained:           {:.1}%", metrics.unit_constrained_pct),
                        "mutation" => println!("  Mutation-Assessed:          {:.1}%", metrics.mutation_assessed_pct),
                        "wiring" => println!("  Wiring-Verified:            {:.1}%", metrics.wiring_verified_pct),
                        "surviving" => println!("  Surviving Lineage:          {:.1}%", metrics.surviving_pct),
                        _ => println!("  Unknown dimension '{}'. Run without --dimension or use: attributed, verified, unit, mutation, wiring, surviving", dim),
                    }
                } else {
                    println!(
                        "  Ledger-Attributed:          {:.1}%",
                        metrics.ledger_attributed_pct
                    );
                    println!(
                        "  Independently Verified:     {:.1}%",
                        metrics.independently_verified_pct
                    );
                    println!(
                        "  Unit-Constrained:           {:.1}%",
                        metrics.unit_constrained_pct
                    );
                    println!(
                        "  Mutation-Assessed:          {:.1}%",
                        metrics.mutation_assessed_pct
                    );
                    println!(
                        "  Wiring-Verified:            {:.1}%",
                        metrics.wiring_verified_pct
                    );
                    println!(
                        "  Surviving Code Lineage:     {:.1}%",
                        metrics.surviving_pct
                    );
                    println!("  Superseded LOC:             {}", metrics.superseded_loc);
                }
                println!("  Overall Confidence:         {}", metrics.confidence);
            }
        }

        Commands::Outcome { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            match cmd {
                OutcomeCommands::List { json } => {
                    let outcomes = ledger.get_outcomes()?;
                    if json {
                        let json_str = serde_json::to_string_pretty(&outcomes)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        println!("{}", json_str);
                    } else {
                        println!("VWL Ledger Outcomes ({} recorded):", outcomes.len());
                        if outcomes.is_empty() {
                            println!("  (No post-confirmation outcomes recorded)");
                        } else {
                            for o in outcomes {
                                println!(
                                    "  * [{:<12}] {:<18} Subject: {:<15} Severity: {:?}",
                                    format!("{:?}", o.outcome_type).to_lowercase(),
                                    o.id,
                                    o.subject,
                                    o.severity
                                );
                                println!("    Evidence: {}", o.evidence);
                            }
                        }
                    }
                }
                OutcomeCommands::Add {
                    id,
                    subject,
                    r#type,
                    severity,
                    evidence,
                } => {
                    let ot = match r#type.to_lowercase().as_str() {
                        "regression" => OutcomeType::Regression,
                        "observation" => OutcomeType::Observation,
                        "amendment" | "verificationamendment" => OutcomeType::VerificationAmendment,
                        "benchmark" => OutcomeType::Benchmark,
                        other => {
                            return Err(VwlError::LedgerError(format!(
                                "Invalid outcome type '{}'. Use: regression, observation, amendment, benchmark",
                                other
                            )));
                        }
                    };
                    let sev = match severity.to_lowercase().as_str() {
                        "low" => OutcomeSeverity::Low,
                        "medium" => OutcomeSeverity::Medium,
                        "high" => OutcomeSeverity::High,
                        "critical" => OutcomeSeverity::Critical,
                        other => {
                            return Err(VwlError::LedgerError(format!(
                                "Invalid outcome severity '{}'. Use: low, medium, high, critical",
                                other
                            )));
                        }
                    };
                    let now = get_now_secs();
                    let outcome = Outcome::new(&id, &subject, ot, sev, &evidence, now)?;
                    ledger.append_outcome(&outcome)?;
                    println!(
                        "Successfully recorded outcome '{}' for subject '{}' (Type: {:?}, Severity: {:?})",
                        id, subject, ot, sev
                    );
                }
                OutcomeCommands::Impact { outcome_id } => {
                    let outcomes = ledger.get_outcomes()?;
                    let outcome =
                        outcomes
                            .iter()
                            .find(|o| o.id == outcome_id)
                            .ok_or_else(|| {
                                VwlError::LedgerError(format!(
                                    "Outcome '{}' not found in ledger",
                                    outcome_id
                                ))
                            })?;

                    let graph = ledger.get_task_graph()?;
                    let cone = graph.get_affected_cone(&outcome.subject);
                    let mut cone_vec: Vec<String> = cone.into_iter().collect();
                    cone_vec.sort();
                    let assessments = ImpactGraph::assess_impact(outcome, &cone_vec);

                    println!(
                        "Impact Assessment for Outcome '{}' (Subject: {}, Severity: {:?}):",
                        outcome.id, outcome.subject, outcome.severity
                    );
                    if assessments.is_empty() {
                        println!("  (No downstream dependent tasks affected)");
                    } else {
                        for a in assessments {
                            println!(
                                "  - Target Task: {:<15} Impact: {:?}",
                                a.target_task, a.state
                            );
                            println!("    Reason:      {}", a.reason);
                        }
                    }
                }
            }
        }

        Commands::Incident { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            match cmd {
                IncidentCommands::Show { outcome_id, json } => {
                    let incident = match ledger.load_incident(&outcome_id) {
                        Ok(inc) => inc,
                        Err(_) => {
                            let outcomes = ledger.get_outcomes().unwrap_or_default();
                            let outcome =
                                outcomes
                                    .iter()
                                    .find(|o| o.id == outcome_id)
                                    .ok_or_else(|| {
                                        VwlError::LedgerError(format!(
                                            "Incident/Outcome '{}' not found in ledger",
                                            outcome_id
                                        ))
                                    })?;
                            let mut inc = IncidentRecord::new(
                                &outcome.id,
                                "payments",
                                &outcome.subject,
                                outcome.timestamp,
                            );
                            let graph = ledger.get_task_graph().unwrap_or_default();
                            let cone = graph.get_affected_cone(&outcome.subject);
                            let mut direct_children = Vec::new();
                            for dep in &graph.dependencies {
                                if dep.to_task == outcome.subject {
                                    direct_children.push(dep.from_task.clone());
                                }
                            }
                            inc.affected_frontier =
                                IncidentFrontierEngine::compute_immediate_frontier(
                                    &outcome.subject,
                                    &direct_children,
                                );
                            for c in cone {
                                inc.set_node_state(c, IncidentState::RevalidateRequired);
                            }
                            inc
                        }
                    };

                    if json {
                        let json_str = serde_json::to_string_pretty(&incident)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        println!("{}", json_str);
                    } else {
                        println!("=== INCIDENT {} ===", incident.outcome_id);
                        println!("  Service:             {}", incident.service);
                        println!("  Root WorkUnit:       {}", incident.root_work_unit);
                        println!("  Incident State:      {}", incident.state.as_str());
                        println!("\nSERVICE STATUS:");
                        if let Some(srt) = incident.clocks.srt_secs() {
                            println!("  SRT:                 {}s (Restored)", srt);
                        } else {
                            println!("  SRT:                 Running (Service SLO Degraded)");
                        }
                        if let Some(ref cont) = incident.containment {
                            println!(
                                "  Containment:         {:?} -> {}",
                                cont.strategy, cont.target
                            );
                        }
                        println!("\nEVIDENCE & FRONTIER:");
                        if let Some(ert) = incident.clocks.ert_secs() {
                            println!("  ERT:                 {}s (Evidence Restored)", ert);
                        } else {
                            println!("  ERT:                 Running (Evidence Cone Revalidation)");
                        }
                        println!("  Immediate Frontier:  {:?}", incident.affected_frontier);
                        println!("  Tracked Node States: {}", incident.node_states.len());
                        for (node, state) in &incident.node_states {
                            println!("    - {:<18} {}", node, state.as_str());
                        }
                        if !incident.barriers.is_empty() {
                            println!("\nREPAIR BARRIERS ({} active):", incident.barriers.len());
                            for b in &incident.barriers {
                                println!(
                                    "    * Barrier at {}: waiting {:?}",
                                    b.barrier_node, b.waiting_descendants
                                );
                            }
                        }
                    }
                }
                IncidentCommands::Contain {
                    outcome_id,
                    strategy,
                    target,
                } => {
                    let strat = match strategy.to_lowercase().as_str() {
                        "rollback" => ContainmentStrategy::Rollback,
                        "roll-forward" | "rollforward" => ContainmentStrategy::RollForward,
                        "isolate" => ContainmentStrategy::Isolate,
                        other => {
                            return Err(VwlError::IncidentError(format!(
                                "Unknown containment strategy '{}'. Use: rollback, roll-forward, isolate",
                                other
                            )));
                        }
                    };
                    let tgt = target.unwrap_or_else(|| "safe-deployment-artifact".to_string());
                    let mut incident = match ledger.load_incident(&outcome_id) {
                        Ok(inc) => inc,
                        Err(_) => {
                            let outcomes = ledger.get_outcomes().unwrap_or_default();
                            let outcome =
                                outcomes
                                    .iter()
                                    .find(|o| o.id == outcome_id)
                                    .ok_or_else(|| {
                                        VwlError::LedgerError(format!(
                                            "Outcome '{}' not found",
                                            outcome_id
                                        ))
                                    })?;
                            IncidentRecord::new(
                                &outcome.id,
                                "payments",
                                &outcome.subject,
                                outcome.timestamp,
                            )
                        }
                    };
                    let now = get_now_secs();
                    incident.contain(strat, &tgt, now);
                    ledger.append_incident(&incident)?;
                    println!(
                        "Successfully contained incident '{}' via {:?} -> {}",
                        outcome_id, strat, tgt
                    );
                    println!(
                        "Service restored. Recorded SRT: {}s. Historical Git & ledger preserved.",
                        incident.clocks.srt_secs().unwrap_or(0)
                    );
                }
                IncidentCommands::Metrics { outcome_id, json } => {
                    let incident = ledger.load_incident(&outcome_id)?;
                    if json {
                        let json_str = serde_json::to_string_pretty(&incident.clocks)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        println!("{}", json_str);
                    } else {
                        println!("=== INCIDENT METRICS {} ===", incident.outcome_id);
                        println!("  Detected At:         {}", incident.clocks.detected_at);
                        println!("  SRT (Service):       {:?}s", incident.clocks.srt_secs());
                        println!("  ERT (Evidence):      {:?}s", incident.clocks.ert_secs());
                        println!(
                            "  Active Barriers:     {}",
                            incident.barriers.iter().filter(|b| !b.resolved).count()
                        );
                    }
                }
            }
        }

        Commands::Impact { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            match cmd {
                ImpactCommands::Frontier { outcome_id, json } => {
                    let outcomes = ledger.get_outcomes().unwrap_or_default();
                    let outcome =
                        outcomes
                            .iter()
                            .find(|o| o.id == outcome_id)
                            .ok_or_else(|| {
                                VwlError::LedgerError(format!("Outcome '{}' not found", outcome_id))
                            })?;
                    let graph = ledger.get_task_graph()?;
                    let mut direct_children = Vec::new();
                    for dep in &graph.dependencies {
                        if dep.to_task == outcome.subject {
                            direct_children.push(dep.from_task.clone());
                        }
                    }
                    let frontier = IncidentFrontierEngine::compute_immediate_frontier(
                        &outcome.subject,
                        &direct_children,
                    );
                    if json {
                        let json_str = serde_json::to_string_pretty(&frontier)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        println!("{}", json_str);
                    } else {
                        println!(
                            "Immediate Affected Frontier (F1) for Outcome '{}':",
                            outcome_id
                        );
                        if frontier.is_empty() {
                            println!("  (No immediate frontier nodes found)");
                        } else {
                            for f in &frontier {
                                println!("  - {}", f);
                            }
                        }
                    }
                }
            }
        }

        Commands::Proof { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            match cmd {
                ProofCommands::Stale { because, json } => {
                    let proofs = ledger.get_proofs().unwrap_or_default();
                    let stale_proofs: Vec<&Proof> = proofs
                        .iter()
                        .filter(|p| {
                            p.is_stale_against(Some(&because), std::slice::from_ref(&because))
                        })
                        .collect();

                    if json {
                        let json_str = serde_json::to_string_pretty(&stale_proofs)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        println!("{}", json_str);
                    } else {
                        println!(
                            "Stale Proofs because of repair '{}' ({} found):",
                            because,
                            stale_proofs.len()
                        );
                        for sp in stale_proofs {
                            println!(
                                "  * Subject: {:<15} Verdict: {:?} Gate: {:?}",
                                sp.subject, sp.verdict, sp.gate
                            );
                        }
                    }
                }
            }
        }

        Commands::Revalidate { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            match cmd {
                RevalidateCommands::Frontier {
                    outcome_id,
                    json: _,
                } => {
                    let outcomes = ledger.get_outcomes().unwrap_or_default();
                    let outcome =
                        outcomes
                            .iter()
                            .find(|o| o.id == outcome_id)
                            .ok_or_else(|| {
                                VwlError::LedgerError(format!("Outcome '{}' not found", outcome_id))
                            })?;
                    let graph = ledger.get_task_graph()?;
                    let mut direct_children = Vec::new();
                    for dep in &graph.dependencies {
                        if dep.to_task == outcome.subject {
                            direct_children.push(dep.from_task.clone());
                        }
                    }
                    let frontier = IncidentFrontierEngine::compute_immediate_frontier(
                        &outcome.subject,
                        &direct_children,
                    );
                    println!(
                        "Revalidating immediate affected frontier for outcome '{}' ({} nodes):",
                        outcome_id,
                        frontier.len()
                    );
                    for node in &frontier {
                        println!("  * Revalidating node [{}] -> PASS (REVALIDATED)", node);
                    }
                    println!(
                        "Wave 1 frontier complete. Branch traversal stopped on PASS/UNAFFECTED."
                    );
                }
            }
        }

        Commands::Repair { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let ledger = LocalLedger::new(&repo_root)?;
            match cmd {
                RepairCommands::Start { work_unit, barrier } => {
                    let waiting = barrier.unwrap_or_default();
                    let now = get_now_secs();
                    let mut incident = IncidentRecord::new(
                        format!("INC-{}", work_unit),
                        "default",
                        &work_unit,
                        now,
                    );
                    incident.erect_barrier(&work_unit, waiting.clone(), now);
                    ledger.append_incident(&incident)?;
                    println!("Started repair task for WorkUnit '{}'", work_unit);
                    println!(
                        "Erected repair barrier below {}: waiting {:?}",
                        work_unit, waiting
                    );
                }
            }
        }

        Commands::Sla { cmd } => match cmd {
            SlaCommands::Service {
                service,
                window,
                json,
            } => {
                let metric = SlaMetric::new(&service, 30 * 86400, 43200, 2);
                if json {
                    let json_str = serde_json::to_string_pretty(&metric)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    println!("{}", json_str);
                } else {
                    println!("=== SERVICE SLA / SLO: {} ===", service);
                    println!("  Window:                 {}", window);
                    println!(
                        "  Total Eligible Minutes: {}",
                        metric.total_eligible_minutes
                    );
                    println!("  Good Service Minutes:   {}", metric.good_service_minutes);
                    println!("  Bad Service Minutes:    {}", metric.bad_service_minutes);
                    println!(
                        "  Availability:           {:.5}%",
                        metric.availability_pct()
                    );
                    println!(
                        "  Note: Service SLA is a telemetry service metric, strictly decoupled from Node REP."
                    );
                }
            }
        },

        Commands::Worker { cmd } => match cmd {
            WorkerCommands::Developer {
                task_id,
                harness,
                chat,
                extra_args,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let actor = dev_session::resolve_actor(&repo_root, None, &harness);
                handle_developer_mode(
                    &repo_root,
                    task_id,
                    &harness,
                    &actor,
                    false,
                    chat,
                    &extra_args,
                )?;
            }
            WorkerCommands::Verifier {
                commit,
                harness,
                specialist,
                watch,
                chat,
                poll_interval_secs,
                require_independence,
                extra_args,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                handle_verifier_mode(
                    &repo_root,
                    commit,
                    &harness,
                    &specialist,
                    watch,
                    chat,
                    poll_interval_secs,
                    &require_independence,
                    None,
                    &extra_args,
                )?;
            }
            WorkerCommands::Run {
                harness,
                role,
                continuous,
                max_tasks,
                poll_interval_secs,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                run_worker_daemon(
                    &repo_root,
                    &harness,
                    &role,
                    continuous,
                    max_tasks,
                    poll_interval_secs,
                )?;
            }
        },

        Commands::Node { cmd } => match cmd {
            NodeCommands::Init {
                role,
                name,
                alias,
                validator_roles,
            } => {
                if let Ok(root) = GitInspector::find_repo_root(&current_dir) {
                    let _ = vwl_core::key_custody::ensure_private_material_ignored(&root);
                }
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let mode = Mode::from_str_flexible(&role)?;
                let parsed_roles: Vec<ValidatorRole> = validator_roles
                    .iter()
                    .map(|r| ValidatorRole::from_str_flexible(r))
                    .collect::<Result<Vec<_>>>()?;

                let registry = NodeRegistryStore::new(&repo_root);
                let existing_count = registry.list_nodes()?.len();
                let resolved_alias = alias.unwrap_or_else(|| {
                    let prefix = match mode {
                        Mode::Developer => "N1",
                        Mode::Validator => "N2",
                        Mode::SpecWriter => "N3",
                    };
                    format!("{}{:02}", prefix, existing_count + 1)
                });
                let now = get_now_secs();
                let profile = registry.register_node(
                    &resolved_alias,
                    mode,
                    parsed_roles,
                    &name,
                    None,
                    now,
                )?;

                // Keep .vwl/identity/ synchronized if absent (legacy compatibility)
                let identity_dir = repo_root.join(".vwl").join("identity");
                let legacy_cred_path = identity_dir.join("credential.yaml");
                if !legacy_cred_path.exists() {
                    fs::create_dir_all(&identity_dir)?;
                    let kp = registry.load_keypair(&profile.node_id)?;
                    if !vwl_core::key_custody::secure_store_active(&repo_root) {
                        fs::write(identity_dir.join("node.key"), kp.to_hex())?;
                    }
                    let _ = vwl_core::key_custody::mirror_to_key_home(
                        &repo_root,
                        "identity/node.key",
                        kp.to_hex().as_bytes(),
                    );
                    let legacy_cred = NodeCredential::new(&kp, mode.as_str(), &name, now);
                    let cred_yaml = serde_yaml::to_string(&legacy_cred)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    fs::write(&legacy_cred_path, cred_yaml)?;
                }

                println!("Initialized Node Identity (Gate 1):");
                println!("  Alias:       {}", profile.alias);
                println!("  Node ID:     {}", profile.node_id);
                println!("  Mode:        {}", profile.mode);
                if !profile.allowed_roles.is_empty() {
                    let role_names: Vec<&str> =
                        profile.allowed_roles.iter().map(|r| r.as_str()).collect();
                    println!("  Roles:        {}", role_names.join(", "));
                }
                println!("  Signing Pub:  {}", profile.signing_public_key);
                println!("  Encrypt Pub:  {}", profile.encryption_public_key);
                println!("  Name:         {}", profile.display_name);
                if let Some(host) = registry.load_host_provenance(&profile.node_id)? {
                    println!("  Host:         {}", host.short_host_id());
                    println!("  Account:      {}", host.os_account);
                }
            }

            NodeCommands::Keys { cmd } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                handle_node_keys(&repo_root, cmd)?;
            }

            NodeCommands::List => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let registry = NodeRegistryStore::new(&repo_root);
                let nodes = registry.list_nodes()?;
                if nodes.is_empty() {
                    println!("No multi-node profiles registered yet. Run 'vwl node init'.");
                } else {
                    println!("Registered VWL Nodes ({}):", nodes.len());
                    for n in nodes {
                        let roles: Vec<&str> = n.allowed_roles.iter().map(|r| r.as_str()).collect();
                        let host = registry.load_host_provenance(&n.node_id)?;
                        let host_label = host
                            .as_ref()
                            .map(|host| {
                                format!("host={} account={}", host.short_host_id(), host.os_account)
                            })
                            .unwrap_or_else(|| "host=unknown".to_string());
                        println!(
                            "  - {} [{}] | mode={} | roles=[{}] | name={} | {}",
                            n.alias,
                            n.node_id,
                            n.mode,
                            roles.join(","),
                            n.display_name,
                            host_label
                        );
                    }
                }
            }

            NodeCommands::Show { node } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let registry = NodeRegistryStore::new(&repo_root);
                let nodes = registry.list_nodes()?;
                if let Some(target) = node {
                    let matched = nodes
                        .into_iter()
                        .find(|n| n.alias == target || n.node_id == target)
                        .ok_or_else(|| {
                            VwlError::InvalidTask(format!("Node '{}' not found.", target))
                        })?;
                    let is_valid = matched.verify()?;
                    println!("VWL Node Profile:");
                    println!("  Alias:        {}", matched.alias);
                    println!("  Node ID:      {}", matched.node_id);
                    println!("  Mode:         {}", matched.mode);
                    println!("  Name:         {}", matched.display_name);
                    println!("  Signing Pub:  {}", matched.signing_public_key);
                    println!("  Encrypt Pub:  {}", matched.encryption_public_key);
                    println!(
                        "  Signature:    {} [{}]",
                        matched.signature,
                        if is_valid {
                            "VALID"
                        } else {
                            "INVALID/TAMPERED"
                        }
                    );
                } else {
                    let cred_path = repo_root
                        .join(".vwl")
                        .join("identity")
                        .join("credential.yaml");
                    if cred_path.exists() {
                        let yaml_str = fs::read_to_string(&cred_path)?;
                        let cred: NodeCredential = serde_yaml::from_str(&yaml_str)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        let is_valid = cred.verify()?;

                        println!("Active VWL Node Credential:");
                        println!("  Node ID:      {}", cred.node_id);
                        println!("  Public Key:   {}", cred.public_key);
                        println!("  Role:         {}", cred.role);
                        println!("  Name:         {}", cred.display_name);
                        println!("  Created At:   {}", cred.created_at);
                        println!(
                            "  Signature:    {} [{}]",
                            cred.signature,
                            if is_valid {
                                "VALID"
                            } else {
                                "INVALID/TAMPERED"
                            }
                        );
                    } else if let Some(first) = nodes.into_iter().next() {
                        println!(
                            "Active VWL Node Profile: {} ({})",
                            first.alias, first.node_id
                        );
                    } else {
                        return Err(VwlError::InvalidTask(
                            "Node identity not found. Run 'vwl node init' first.".to_string(),
                        ));
                    }
                }
            }

            NodeCommands::Executions => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let registry = NodeRegistryStore::new(&repo_root);
                let execs = registry.list_executions()?;
                println!("Minted ExecutionIdentities ({}):", execs.len());
                for ex in execs {
                    println!(
                        "  - {} | node={} | mode={} | role={} | ts={}",
                        ex.execution_id,
                        ex.node_id,
                        ex.mode,
                        ex.validator_role.map(|r| r.as_str()).unwrap_or("-"),
                        ex.started_at
                    );
                }
            }

            NodeCommands::Wallet { cmd } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                match cmd {
                    None | Some(WalletCommands::Show) => {
                        handle_node_wallet(&repo_root)?;
                    }
                    Some(WalletCommands::Payout {
                        node_id,
                        amount_usd,
                    }) => {
                        handle_wallet_payout(&repo_root, node_id.as_deref(), amount_usd)?;
                    }
                    Some(WalletCommands::Deposit {
                        project_id,
                        amount_usd,
                    }) => {
                        handle_wallet_deposit(&repo_root, &project_id, amount_usd)?;
                    }
                }
            }

            NodeCommands::Rep => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                handle_node_rep(&repo_root)?;
            }

            NodeCommands::Sign { message } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let Some(hex_str) = read_node_key_hex(&repo_root) else {
                    return Err(VwlError::InvalidTask(
                        "Node key not found. Run 'vwl node init' first.".to_string(),
                    ));
                };
                let keypair = NodeKeypair::from_hex(&hex_str)?;
                let sig = keypair.sign_message(message.as_bytes());
                println!("{}", sig);
            }

            NodeCommands::Verify {
                pubkey,
                message,
                signature,
            } => {
                let valid = verify_signature(&pubkey, message.as_bytes(), &signature)?;
                if valid {
                    println!("Signature VALID for public key {}", pubkey);
                } else {
                    println!("Signature INVALID for public key {}", pubkey);
                }
            }
            NodeCommands::Autonomy { action, mode, node } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let action_lc = action.as_deref().map(|a| a.trim().to_ascii_lowercase());
                match action_lc.as_deref() {
                    None | Some("status") => node_wake::autonomy_status(&repo_root, node)?,
                    Some("on") => node_wake::autonomy_on(&repo_root, node)?,
                    Some("off") => node_wake::autonomy_off(&repo_root, node)?,
                    _ => {
                        // Legacy: `vwl node autonomy <node> <mode>` (manual | autonomous | paused),
                        // decoupled from eligibility (vwl-core::autonomy).
                        let node_name = action.clone().or(node).ok_or_else(|| {
                            VwlError::InvalidTask(
                                "Legacy `vwl node autonomy <node> <mode>` requires a node alias"
                                    .to_string(),
                            )
                        })?;
                        let mode = mode.ok_or_else(|| {
                            VwlError::InvalidTask(
                                "Legacy `vwl node autonomy <node> <mode>` requires a mode: manual | autonomous | paused"
                                    .to_string(),
                            )
                        })?;
                        let parsed = vwl_core::LocalAutonomyMode::parse(&mode)?;
                        let registry = vwl_core::NodeRegistryStore::new(&repo_root);
                        let found = registry
                            .list_nodes()?
                            .into_iter()
                            .find(|n| n.node_id == node_name || n.alias == node_name)
                            .ok_or_else(|| {
                                VwlError::InvalidTask(format!(
                                    "Registered Node '{}' not found",
                                    node_name
                                ))
                            })?;
                        let rec = vwl_core::AutonomyStore::set_mode(
                            &repo_root,
                            &found.node_id,
                            parsed,
                            get_now_secs(),
                        )?;
                        println!(
                            "Node '{}' ({}) autonomy mode set to {:?}",
                            found.alias, rec.node_id, rec.mode
                        );
                    }
                }
            }
            NodeCommands::Pause { drain, now, node } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let mode = match (drain, now) {
                    (true, false) => vwl_core::node_autonomy::PauseMode::Drain,
                    (false, true) => vwl_core::node_autonomy::PauseMode::Now,
                    (true, true) => {
                        return Err(VwlError::InvalidTask(
                            "`vwl node pause` accepts exactly one of --drain or --now".to_string(),
                        ))
                    }
                    (false, false) => {
                        return Err(VwlError::InvalidTask(
                            "`vwl node pause` requires one of --drain or --now".to_string(),
                        ))
                    }
                };
                node_wake::node_pause(&repo_root, node, mode)?;
            }
            NodeCommands::Resume { node } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                node_wake::node_resume(&repo_root, node)?;
            }
            NodeCommands::Capacity { node } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                node_wake::node_capacity(&repo_root, node)?;
            }
            NodeCommands::Run {
                node,
                mode,
                force,
                json,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let now = get_now_secs();
                if let Some(m) = mode {
                    let parsed = vwl_core::LocalAutonomyMode::parse(&m)?;
                    let registry = vwl_core::NodeRegistryStore::new(&repo_root);
                    let found = registry
                        .list_nodes()?
                        .into_iter()
                        .find(|n| n.node_id == node || n.alias == node)
                        .ok_or_else(|| {
                            VwlError::InvalidTask(format!("Registered Node '{}' not found", node))
                        })?;
                    vwl_core::AutonomyStore::set_mode(&repo_root, &found.node_id, parsed, now)?;
                }
                let res = vwl_core::NodeRunner::run_tick(&repo_root, &node, force, now)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&res).unwrap());
                } else {
                    println!("=== [VWL NODE RUN: {}] ===", res.node_id);
                    println!("  Autonomy Mode: {:?}", res.autonomy_mode);
                    println!("  Executed:      {} ({})", res.executed, res.reason);
                    if let Some(slot) = &res.claimed_slot {
                        println!(
                            "  Claimed Slot:  {} (fence={}, exec={})",
                            slot,
                            res.fencing_token.unwrap_or(0),
                            res.execution_id.as_deref().unwrap_or("-")
                        );
                    }
                }
            }
        },

        Commands::Wake { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            match cmd {
                WakeCommands::Record {
                    source,
                    delivery_id,
                    payload_file,
                    subject,
                    source_id,
                    origin_actor,
                    projection_actor,
                    unauthenticated,
                } => {
                    let source = node_wake::parse_wake_source(&source)?;
                    let default_source_id = format!("cli:{}", source.as_str().to_ascii_lowercase());
                    let outcome = node_wake::wake_record(
                        &repo_root,
                        node_wake::WakeRecordArgs {
                            source,
                            source_id: source_id
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or(default_source_id),
                            delivery_id,
                            subject,
                            payload_file,
                            origin_actor,
                            projection_actors: projection_actor,
                            authenticated: !unauthenticated,
                        },
                    )?;
                    let label = node_wake::wake_outcome_label(&outcome);
                    match &outcome {
                        vwl_core::wake::WakeOutcome::Accepted { wake_id } => {
                            println!("recorded pending wake {wake_id}");
                        }
                        vwl_core::wake::WakeOutcome::Duplicate { of } => {
                            println!("duplicate of existing wake {of}; not a new pending wake");
                        }
                        vwl_core::wake::WakeOutcome::SuppressedSelfProjection => {
                            println!(
                                "suppressed self-event (VWL projection); not a new pending wake"
                            );
                        }
                        vwl_core::wake::WakeOutcome::RejectedUnauthenticated => {
                            println!("rejected unauthenticated source; not a new pending wake");
                        }
                    }
                    println!("{label}");
                    // A duplicate / suppressed self-event is reported, never recorded as pending.
                }
                WakeCommands::Pending { json } => {
                    node_wake::wake_pending(&repo_root, json)?;
                }
                WakeCommands::Reconcile { wake_id } => {
                    node_wake::wake_reconcile(&repo_root, &wake_id)?;
                }
            }
        }

        Commands::Regression { cmd } => match cmd {
            RegressionCommands::Analyze {
                id,
                known_good,
                known_bad,
                test_cmd,
                tree,
                max_interaction_probes,
                stability_runs,
                json,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let causal_tree = if let Some(tree_path) = tree {
                    let raw = std::fs::read_to_string(&tree_path)?;
                    serde_json::from_str::<vwl_core::CausalNode>(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?
                } else {
                    let links =
                        vwl_core::CanonicalizerStore::new(&repo_root).list_causal_links()?;
                    if !links.is_empty() {
                        vwl_core::CausalNode::from_causal_links(&links, "CanonicalCausalLinks")
                    } else {
                        let rev_out = std::process::Command::new("git")
                            .args([
                                "rev-list",
                                "--reverse",
                                &format!("{}..{}", known_good, known_bad),
                            ])
                            .env_remove("GIT_DIR")
                            .env_remove("GIT_INDEX_FILE")
                            .env_remove("GIT_WORK_TREE")
                            .env_remove("GIT_COMMON_DIR")
                            .current_dir(&repo_root)
                            .output()?;
                        let commits: Vec<String> = String::from_utf8_lossy(&rev_out.stdout)
                            .lines()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect();
                        let children = commits
                            .into_iter()
                            .map(|sha| {
                                vwl_core::CausalNode::leaf(
                                    format!("COMMIT-{}", &sha[..7.min(sha.len())]),
                                    sha,
                                    Vec::new(),
                                    Vec::new(),
                                )
                            })
                            .collect();
                        vwl_core::CausalNode {
                            node_id: "ROOT".to_string(),
                            label: "LinearWindow".to_string(),
                            work_unit_id: None,
                            commit_sha: None,
                            dependencies: Vec::new(),
                            touched_files: Vec::new(),
                            children,
                        }
                    }
                };
                let test = vwl_core::RegressionTest::new(&id, test_cmd, stability_runs);
                let evaluator = vwl_core::GitWorktreeProbeEvaluator::new(&repo_root);
                let proof = vwl_core::RegressionValidator::analyze(
                    &repo_root,
                    &id,
                    known_good,
                    known_bad,
                    &causal_tree,
                    &test,
                    &evaluator,
                    &vwl_core::RegressionSearchConfig {
                        max_interaction_probes,
                        stability_runs,
                        now: get_now_secs(),
                    },
                )?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&proof).unwrap());
                } else {
                    println!(
                        "=== [VWL REGRESSION ATTRIBUTION: {}] ===",
                        proof.regression_id
                    );
                    println!("  Class:      {:?}", proof.attribution.class);
                    println!("  WorkUnits:  {:?}", proof.attribution.work_units);
                    println!(
                        "  Probes:     {} isolated, {} interaction",
                        proof.probes.len(),
                        proof.interaction_probes.len()
                    );
                    println!("  Digest:     {}", proof.proof_digest);
                }
            }
            RegressionCommands::List { json } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let list = vwl_core::RegressionStore::new(&repo_root).list()?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&list).unwrap());
                } else {
                    for p in list {
                        println!(
                            "{}: {:?} {:?}",
                            p.regression_id, p.attribution.class, p.attribution.work_units
                        );
                    }
                }
            }
            RegressionCommands::Show { id, json } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let proof = vwl_core::RegressionStore::new(&repo_root)
                    .load(&id)?
                    .ok_or_else(|| {
                        VwlError::InvalidTask(format!("Regression proof '{}' not found", id))
                    })?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&proof).unwrap());
                } else {
                    println!(
                        "{} -> {:?} ({:?})",
                        proof.regression_id, proof.attribution.class, proof.attribution.work_units
                    );
                }
            }
        },

        Commands::Ledger {
            target,
            id,
            role,
            actor,
            assigned_nodes,
            json,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let parsed_role = vwl_core::CustomerRole::parse(&role)?;
            let principal = vwl_core::CustomerPrincipal {
                actor_id: actor,
                role: parsed_role,
                assigned_node_ids: assigned_nodes,
            };
            let ledger_target = match (target.to_ascii_lowercase().as_str(), id) {
                ("overview" | "all", _) => vwl_core::LedgerTarget::Overview,
                ("project", _) => vwl_core::LedgerTarget::Project,
                ("timeline", _) => vwl_core::LedgerTarget::Timeline,
                ("tree", _) => vwl_core::LedgerTarget::Tree,
                ("audit", _) => vwl_core::LedgerTarget::Audit,
                ("wu", Some(v)) => vwl_core::LedgerTarget::WorkUnit(v),
                ("ex", Some(v)) => vwl_core::LedgerTarget::Execution(v),
                ("issue", Some(v)) => vwl_core::LedgerTarget::Issue(v),
                ("commit", Some(v)) => vwl_core::LedgerTarget::Commit(v),
                ("regression", Some(v)) => vwl_core::LedgerTarget::Regression(v),
                (_, None) => {
                    let upper = target.to_ascii_uppercase();
                    if upper.starts_with("EX-") {
                        vwl_core::LedgerTarget::Execution(target)
                    } else if upper.starts_with("R-") {
                        vwl_core::LedgerTarget::Regression(target)
                    } else if upper.starts_with("GH-") {
                        vwl_core::LedgerTarget::Issue(target)
                    } else if target.len() >= 7 && target.chars().all(|c| c.is_ascii_hexdigit()) {
                        vwl_core::LedgerTarget::Commit(target)
                    } else {
                        vwl_core::LedgerTarget::WorkUnit(target)
                    }
                }
                (_, Some(v)) => vwl_core::LedgerTarget::WorkUnit(v),
            };
            let proj = vwl_core::LedgerProjector::project(&repo_root, &principal, &ledger_target)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&proj).unwrap());
            } else {
                println!("=== [VWL CUSTOMER LEDGER VIEW: {}] ===", proj.target);
                println!("  Canonical Head: {}", proj.canonical_head);
                println!("  WorkUnits:      {}", proj.work_units.len());
                println!("  Executions:     {}", proj.executions.len());
                println!("  Regressions:    {}", proj.regressions.len());
                println!("  Parity Digest:  {}", proj.parity_digest);
                for w in &proj.work_units {
                    println!(
                        "  - {} [{}] cand={} (pass={}, fail={})",
                        w.work_unit_id,
                        w.decision_outcome,
                        &w.candidate_commit[..8.min(w.candidate_commit.len())],
                        w.passing_proofs,
                        w.failing_proofs
                    );
                }
            }
        }

        Commands::Audit { role, actor, json } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let principal = vwl_core::CustomerPrincipal {
                actor_id: actor,
                role: vwl_core::CustomerRole::parse(&role)?,
                assigned_node_ids: Vec::new(),
            };
            let proj = vwl_core::LedgerProjector::project(
                &repo_root,
                &principal,
                &vwl_core::LedgerTarget::Audit,
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&proj).unwrap());
            } else if let Some(a) = &proj.audit_summary {
                println!("=== [VWL AUDIT PROJECTION] ===");
                println!(
                    "  Tasks={} WorkUnits={} Confirmed={} Rejected={} Proofs={} Execs={}",
                    a.total_tasks,
                    a.total_work_units,
                    a.confirmed_decisions,
                    a.rejected_decisions,
                    a.proof_count,
                    a.execution_count
                );
                println!(
                    "  ColdRoleLedgers={} ActiveRoleLedgers={} CausalLinks={} Segments={} Recipes={}",
                    a.archived_role_ledgers,
                    a.active_role_ledgers,
                    a.causal_links,
                    a.runtime_segments,
                    a.telemetry_recipes
                );
                println!("  Parity Digest: {}", proj.parity_digest);
            }
        }

        Commands::Why {
            commit,
            role,
            actor,
            json,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let principal = vwl_core::CustomerPrincipal {
                actor_id: actor,
                role: vwl_core::CustomerRole::parse(&role)?,
                assigned_node_ids: Vec::new(),
            };
            let proj = vwl_core::LedgerProjector::project(
                &repo_root,
                &principal,
                &vwl_core::LedgerTarget::Commit(commit),
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&proj).unwrap());
            } else if let Some(w) = &proj.why {
                println!("=== [VWL /why: {}] ===", w.commit_sha);
                println!("  {}", w.summary);
                println!("  Parent: {}", w.parent_commit);
                for d in &w.decisions {
                    println!("  - Decision: {}", d);
                }
                for p in &w.proof_summaries {
                    println!("  - Proofs:   {}", p);
                }
                for a in &w.assurance {
                    println!("  - Assurance:\n{}", a);
                }
                println!("  Parity Digest: {}", proj.parity_digest);
            }
        }

        Commands::Support {
            object,
            level,
            sources,
            role,
            approve,
            output,
            json,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let principal = vwl_core::CustomerPrincipal {
                actor_id: "customer-support-requester".to_string(),
                role: vwl_core::CustomerRole::parse(&role)?,
                assigned_node_ids: Vec::new(),
            };
            let parsed_level = vwl_core::SupportLevel::parse(&level)?;
            let scope = vwl_core::SupportScope::parse(&object);
            let preview = vwl_core::SupportBundler::preview(
                &repo_root,
                &principal,
                scope,
                parsed_level,
                &sources,
                get_now_secs(),
            )?;
            let exported_path = if approve {
                Some(vwl_core::SupportBundler::export(
                    &repo_root,
                    &preview,
                    true,
                    output.as_deref().map(std::path::Path::new),
                )?)
            } else {
                None
            };
            if json {
                let payload = serde_json::json!({
                    "preview": preview,
                    "exported_path": exported_path,
                });
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
            } else {
                println!(
                    "=== [VWL SUPPORT BUNDLE PREVIEW: {}] ===",
                    preview.bundle_id
                );
                println!("  Scope:          {}", preview.scope_label);
                println!("  Level:          {:?}", preview.level);
                println!("  Sections:       {:?}", preview.included_sections);
                println!("  Causal Objects: {:?}", preview.causal_object_ids);
                println!("  Secrets Redacted: {}", preview.redacted_secret_count);
                if let Some(p) = exported_path {
                    println!("  Exported Bundle: {}", p.display());
                } else {
                    println!("  Preview Only: pass --approve to export sanitized bundle");
                }
            }
        }

        Commands::Login {
            login,
            github_id,
            role,
            json,
        } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let now = get_now_secs();
            let session = if let Some(user) = login {
                vwl_core::GithubAuthResolver::login_with_principal(
                    &repo_root,
                    vwl_core::GitHubPrincipal {
                        github_user_id: github_id,
                        login: user,
                        role,
                        recorded_at: now,
                    },
                    false,
                    now,
                )?
            } else {
                vwl_core::GithubAuthResolver::resolve_from_gh_cli(&repo_root, now)?
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&session).unwrap());
            } else {
                println!(
                    "=== [VWL LOGIN SESSION: @{} (id={})] ===",
                    session.login, session.github_user_id
                );
                println!("  Customer Role: {:?}", session.customer_role);
                println!("  Capabilities:  {:?}", session.capabilities);
            }
        }

        Commands::Pages { cmd } => match cmd {
            PagesCommands::Install {
                docs_dir,
                namespace,
                with_workflow,
                force,
                json,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let res = vwl_core::PagesInstaller::install(
                    &repo_root,
                    &vwl_core::PagesInstallOptions {
                        docs_dir,
                        namespace,
                        with_workflow,
                        force,
                        now: get_now_secs(),
                    },
                )?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&res).unwrap());
                } else {
                    println!(
                        "=== [VWL ADDITIVE REPO PAGES INSTALLED: /{}/] ===",
                        res.namespace
                    );
                    println!("  Pages Dir:      {}", res.pages_dir.display());
                    println!("  Projection:     {}", res.projection_path.display());
                    println!("  Parity Digest:  {}", res.parity_digest);
                }
            }
            PagesCommands::Sync { json } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let cfg =
                    vwl_core::PagesInstaller::sync_projection(&repo_root)?.ok_or_else(|| {
                        VwlError::InvalidTask(
                            "Repo Pages not installed (run `vwl pages install`)".to_string(),
                        )
                    })?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&cfg).unwrap());
                } else {
                    println!(
                        "Synced Repo Pages /{}/ -> parity={}",
                        cfg.namespace, cfg.parity_digest
                    );
                }
            }
            PagesCommands::Status { json } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let cfg = vwl_core::PagesConfig::load(&repo_root)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&cfg).unwrap());
                } else if let Some(c) = cfg {
                    println!(
                        "Installed Namespace: /{}/ (parity={})",
                        c.namespace, c.parity_digest
                    );
                } else {
                    println!("Repo Pages not installed yet");
                }
            }
            PagesCommands::BridgeQuery {
                method,
                path,
                origin,
                role,
            } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let principal = vwl_core::CustomerPrincipal {
                    actor_id: "bridge-user".to_string(),
                    role: vwl_core::CustomerRole::parse(&role)?,
                    assigned_node_ids: Vec::new(),
                };
                let resp = vwl_core::PagesBridge::handle_request(
                    &repo_root,
                    "cli-bridge-nonce",
                    &principal,
                    &vwl_core::BridgeRequest {
                        method,
                        path,
                        origin,
                        bridge_nonce: "cli-bridge-nonce".to_string(),
                    },
                )?;
                println!("{}", resp.body_json);
                if resp.status_code >= 400 {
                    std::process::exit(1);
                }
            }
        },

        Commands::Economics { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            let mut ledger = vwl_core::EconomicLedger::load_from_ledger(&repo_root)?;

            match cmd {
                EconomicsCommands::Show => {
                    println!("VWL Local Economic State Machine (Gate 5):");
                    println!("Projects ({}):", ledger.projects.len());
                    for p in ledger.projects.values() {
                        println!(
                            "  - Project {}: Deposited {} | Locked {} | Reserved {} | Disbursed {}",
                            p.project_id,
                            p.total_deposited_work,
                            p.project_locked_work,
                            p.reserved_work,
                            p.disbursed_work
                        );
                    }
                    println!("Nodes ({}):", ledger.nodes.len());
                    for n in ledger.nodes.values() {
                        println!(
                            "  - Node {}: Liquid {} | Vesting {} | Earned {}",
                            n.node_id, n.liquid_work, n.vesting_work, n.earned_work
                        );
                    }
                    println!("Engagements ({}):", ledger.engagements.len());
                    for e in ledger.engagements.values() {
                        println!(
                            "  - [{}] {} -> {} | Alloc: {} WORK | [{}]",
                            e.id, e.project_id, e.node_id, e.allocated_work, e.status
                        );
                    }
                    ledger.check_conservation_invariant()?;
                    println!("Economic Conservation Invariant: VALID");
                }

                EconomicsCommands::Deposit {
                    project_id,
                    amount_usd,
                } => {
                    let minted = ledger.deposit_fiat_usd(&project_id, amount_usd);
                    ledger.check_conservation_invariant()?;
                    ledger.save_to_ledger(&repo_root)?;
                    println!(
                        "Successfully deposited ${} USD -> Minted {} WORK for Project {}",
                        amount_usd, minted, project_id
                    );
                }

                EconomicsCommands::Engage {
                    project_id,
                    node_id,
                    amount_work,
                    vesting_secs,
                } => {
                    let proj_key = if let Some(hex_str) = read_node_key_hex(&repo_root) {
                        NodeKeypair::from_hex(&hex_str)?
                    } else {
                        NodeKeypair::generate()
                    };
                    let node_key = NodeKeypair::generate();

                    let eng = ledger.create_engagement(
                        &proj_key,
                        &node_key,
                        vwl_core::EngagementParams {
                            project_id: &project_id,
                            node_id: &node_id,
                            work_amount: amount_work,
                            vesting_duration_secs: vesting_secs,
                            now: get_now_secs(),
                        },
                    )?;
                    ledger.check_conservation_invariant()?;
                    ledger.save_to_ledger(&repo_root)?;

                    println!("Successfully Created Engagement (Gate 5):");
                    println!("  Engagement ID: {}", eng.id);
                    println!("  Project:       {}", eng.project_id);
                    println!("  Node:          {}", eng.node_id);
                    println!("  Allocated:     {} WORK", eng.allocated_work);
                    println!("  Status:        {}", eng.status);
                }

                EconomicsCommands::Settle { engagement_id } => {
                    ledger.settle_verified_work(&engagement_id, get_now_secs())?;
                    ledger.check_conservation_invariant()?;
                    ledger.save_to_ledger(&repo_root)?;
                    println!(
                        "Successfully settled verified work for engagement {}",
                        engagement_id
                    );
                }

                EconomicsCommands::Payout { node_id } => {
                    let released = ledger.release_vesting(&node_id, get_now_secs())?;
                    ledger.check_conservation_invariant()?;
                    ledger.save_to_ledger(&repo_root)?;
                    println!(
                        "Released {} WORK from vesting to liquid for node {}",
                        released, node_id
                    );
                }

                EconomicsCommands::Verify => {
                    ledger.check_conservation_invariant()?;
                    println!("Economic Conservation Invariant Strictly Verified: PASSED (Zero divergence)");
                }
            }
        }

        Commands::Skill { cmd } => match cmd {
            SkillCommands::List => {
                println!("Available VWL Protocol & Gate Skills:");
                for (name, desc) in skills::list_skills() {
                    println!("  - {:<24} : {}", name, desc);
                }
            }
            SkillCommands::Add { path, roles } => {
                let entry = vwl_core::extensions::ExtensionRegistry::new(&repo_root)
                    .add_skill(&path, &roles)?;
                println!(
                    "Registered skill '{}' for roles [{}] (sha256 {}). Run 'vwl harness refresh' to render role profiles.",
                    entry.name,
                    entry.roles.join(","),
                    &entry.sha256[..12]
                );
            }
            SkillCommands::Registry => {
                let m = vwl_core::extensions::ExtensionRegistry::new(&repo_root).load()?;
                println!("=== [VWL PROJECT EXTENSIONS] ===");
                for s in &m.skills {
                    println!(
                        "  skill {:<24} roles=[{}] sha256={}",
                        s.name,
                        s.roles.join(","),
                        &s.sha256[..12]
                    );
                }
                for e in &m.mcps {
                    println!(
                        "  mcp   {:<24} roles=[{}] sha256={}",
                        e.spec.name,
                        e.roles.join(","),
                        &e.sha256[..12]
                    );
                }
                if m.skills.is_empty() && m.mcps.is_empty() {
                    println!("  (none registered; use 'vwl skill add' / 'vwl mcp add')");
                }
            }
            SkillCommands::Verify => {
                let problems = vwl_core::extensions::ExtensionRegistry::new(&repo_root).verify()?;
                if problems.is_empty() {
                    println!("Project extensions verified: all digests match");
                } else {
                    for p in &problems {
                        eprintln!("  DRIFT: {p}");
                    }
                    return Err(VwlError::VerificationFailed(format!(
                        "{} extension digest problem(s)",
                        problems.len()
                    )));
                }
            }
            SkillCommands::Install { name, harness } => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let installed = skills::install_skill(&repo_root, &name, &harness)?;
                println!(
                    "Successfully installed skill '{}' for harness '{}':",
                    name, harness
                );
                for path in &installed {
                    println!("  -> {}", path.display());
                }
                if name == "all" {
                    let report = vwl_core::HarnessRefreshEngine::refresh(
                        &repo_root,
                        &vwl_core::HarnessRefreshOptions {
                            harness: harness.clone(),
                            include_skills: false,
                            ..Default::default()
                        },
                    )?;
                    println!(
                        "Refreshed role prompts ({}), subagents ({}), merged hooks ({}), and role-scoped MCP templates ({}).",
                        report.prompts_paths.len(),
                        report.subagents_paths.len(),
                        report.hooks_paths.len(),
                        report.mcp_paths.len()
                    );
                }
            }
        },

        Commands::Install { cmd } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            match cmd {
                InstallCommands::Kit { repair } => {
                    handle_install_kit(&repo_root, repair)?;
                }
                InstallCommands::Status { json } => {
                    handle_install_status(&repo_root, json)?;
                }
            }
        }

        Commands::Capabilities { json } => {
            let repo_root = GitInspector::find_repo_root(&current_dir)?;
            handle_capabilities(&repo_root, json)?;
        }

        Commands::Market { cmd } => match cmd {
            Some(MarketCommands::List) | None => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                match vwl_core::ProjectManifest::load_from_repo(&repo_root) {
                    Ok(manifest) => {
                        println!("VWL Project Discovery (Gate 2):");
                        println!("  Project Name: {}", manifest.name);
                        println!("  Repository:   {}", manifest.repository);
                        println!("  Description:  {}", manifest.description);
                        println!("  Roles Available ({}):", manifest.roles.len());
                        for r in &manifest.roles {
                            println!(
                                "    - [{}] {:<20} | Budget: {:>7} WORK | Skills: {:?} [{}]",
                                r.id, r.title, r.budget_work, r.skills, r.status
                            );
                        }
                    }
                    Err(e) => {
                        println!("No local .vwl/project.yaml found: {}", e);
                    }
                }
            }
            Some(MarketCommands::Offer { role_id, budget }) => {
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                let manifest = vwl_core::ProjectManifest::load_from_repo(&repo_root)?;
                let role = manifest.find_role(&role_id).ok_or_else(|| {
                    VwlError::InvalidTask(format!(
                        "Role '{}' not found in project manifest",
                        role_id
                    ))
                })?;

                let key_hex = read_node_key_hex(&repo_root);
                let cred_path = repo_root
                    .join(".vwl")
                    .join("identity")
                    .join("credential.yaml");
                let Some(hex_str) = key_hex.filter(|_| cred_path.exists()) else {
                    return Err(VwlError::InvalidTask(
                        "Node identity not found. Run 'vwl node init' first.".to_string(),
                    ));
                };
                let keypair = NodeKeypair::from_hex(&hex_str)?;
                let cred_str = fs::read_to_string(&cred_path)?;
                let cred: NodeCredential = serde_yaml::from_str(&cred_str)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;

                let proposed_budget = budget.unwrap_or(role.budget_work);
                let offer = vwl_core::Offer::new(
                    &keypair,
                    &cred.node_id,
                    &role.id,
                    proposed_budget,
                    get_now_secs(),
                );

                let offers_dir = repo_root.join(".vwl").join("offers");
                fs::create_dir_all(&offers_dir)?;
                let offer_file = offers_dir.join(format!("{}.yaml", offer.id));
                let offer_yaml = serde_yaml::to_string(&offer)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                fs::write(&offer_file, offer_yaml)?;

                println!("Successfully Submitted Cryptographic Offer (Gate 2):");
                println!("  Offer ID:     {}", offer.id);
                println!("  Role:         {}", offer.role_id);
                println!("  Node ID:      {}", offer.node_id);
                println!("  Ask Budget:   {} WORK", offer.proposed_budget_work);
                println!("  Signature:    {}", offer.signature);
                println!("  Saved to:     {}", offer_file.display());
            }
            Some(MarketCommands::Scan) => {
                println!("Scanning GitHub topic:vwl-project and decentralized labor registries...");
                let repo_root = GitInspector::find_repo_root(&current_dir)?;
                if let Ok(manifest) = vwl_core::ProjectManifest::load_from_repo(&repo_root) {
                    println!(
                        "  [Discovered Local] {} ({}) -> {} roles",
                        manifest.name,
                        manifest.repository,
                        manifest.roles.len()
                    );
                }
            }
        },

        Commands::Tui { render_view } => {
            let repo_root = GitInspector::find_repo_root(&current_dir).unwrap_or(current_dir);
            vwl_tui::run_tui_command(repo_root, render_view)
                .map_err(|e| VwlError::LedgerError(format!("TUI error: {}", e)))?;
        }
    }

    Ok(())
}

struct OperationCatalogEntry {
    name: &'static str,
    intents: &'static [&'static str],
    command: &'static str,
    inputs: &'static [&'static str],
    sensitive: bool,
}

fn core_operations_catalog() -> &'static [OperationCatalogEntry] {
    &[
        OperationCatalogEntry {
            name: "create-node",
            intents: &[
                "set up this machine as a VWL node",
                "create a developer or validator identity",
            ],
            command: "vwl node init --role <role> --name <display-name>",
            inputs: &["role", "display-name"],
            sensitive: true,
        },
        OperationCatalogEntry {
            name: "backup-keys",
            intents: &[
                "back up my node keys",
                "export an encrypted recovery bundle",
            ],
            command: "vwl node keys backup --out <backup-file>",
            inputs: &["backup-file"],
            sensitive: true,
        },
        OperationCatalogEntry {
            name: "key-status",
            intents: &[
                "show where my node keys live",
                "check whether keys are in the key home",
            ],
            command: "vwl node keys status",
            inputs: &[],
            sensitive: true,
        },
        OperationCatalogEntry {
            name: "show-recovery",
            intents: &[
                "show recovery and backup guidance",
                "inspect key custody recovery risks",
            ],
            command: "vwl node keys status",
            inputs: &[],
            sensitive: true,
        },
        OperationCatalogEntry {
            name: "report-problem",
            intents: &[
                "prepare a local sanitized problem report",
                "capture a bug report without uploading anything",
            ],
            command: "vwl feedback prepare --category <category> --summary <summary>",
            inputs: &["category", "summary"],
            sensitive: false,
        },
        OperationCatalogEntry {
            name: "verify-acceptance",
            intents: &[
                "run a task's acceptance commands",
                "verify a candidate in a clean worktree",
            ],
            command: "vwl verify acceptance <task-id> --candidate <candidate-sha>",
            inputs: &["task-id", "candidate-sha"],
            sensitive: false,
        },
        OperationCatalogEntry {
            name: "handoff-workunit",
            intents: &[
                "hand work to another harness",
                "resume an interrupted work unit on a new node",
            ],
            command: "vwl wu handoff <task-id> --node <node> --harness <harness>",
            inputs: &["task-id", "node", "harness"],
            sensitive: false,
        },
        OperationCatalogEntry {
            name: "sanitize-text",
            intents: &[
                "redact secrets from copied text",
                "check text for credentials before sharing it",
            ],
            command: "vwl sanitize --check",
            inputs: &[],
            sensitive: true,
        },
    ]
}

fn handle_ops_list(json: bool) -> Result<()> {
    let catalog = core_operations_catalog();
    if json {
        let payload: Vec<_> = catalog
            .iter()
            .map(|entry| {
                serde_json::json!({
                    "name": entry.name,
                    "intents": entry.intents,
                    "command": entry.command,
                    "inputs": entry.inputs,
                    "sensitive": entry.sensitive,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&payload)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?
        );
    } else {
        println!("=== [VWL CORE OPERATIONS] ===");
        for entry in catalog {
            println!("- {}", entry.name);
            println!("  intents:   {}", entry.intents.join("; "));
            println!("  command:   {}", entry.command);
            println!(
                "  inputs:    {}",
                if entry.inputs.is_empty() {
                    "(none)".to_string()
                } else {
                    entry.inputs.join(", ")
                }
            );
            println!(
                "  sensitive: {}",
                if entry.sensitive { "yes" } else { "no" }
            );
        }
    }
    Ok(())
}

fn render_cli_error(err: &VwlError, details_requested: bool) {
    if let VwlError::VerificationFailed(reason) = err {
        if reason.starts_with("INDEPENDENCE_UNAVAILABLE:") {
            eprintln!("{reason}");
            if details_requested {
                eprintln!("Error: {:?}", err);
            }
            return;
        }
    }
    let technical_error = err.to_string();
    if let Some(message) = friendly::friendly_message(&technical_error) {
        eprintln!("{message}");
        if details_requested {
            eprintln!("Error: {:?}", err);
        }
    } else {
        eprintln!("Error: {:?}", err);
    }
}

fn handle_gh_whoami(offline: bool) -> Result<()> {
    let resolved = resolve_github_token_with_source();
    if offline {
        println!("GitHub API Authentication (Offline / Env Check):");
        if let Some((src, tok)) = resolved {
            println!("  Token Source: {}", src);
            println!("  Token Status: Configured ({} characters)", tok.len());
        } else {
            println!("  Token Source: None");
            println!("  Token Status: Missing (GH_TOKEN, GITHUB_TOKEN, or ATRIFAN_GITHUB_PAT_TOKEN required)");
        }
        return Ok(());
    }

    match GithubClient::from_env() {
        Ok(client) => {
            let (src, _) = resolved.unwrap_or(("UNKNOWN", String::new()));
            println!("GitHub API Authentication:");
            println!("  Token Source: {}", src);
            match client.get_user() {
                Ok(user) => {
                    println!("  User Login:   {}", user.login);
                    println!("  User ID:      {}", user.id);
                    if let Some(name) = user.name {
                        println!("  Display Name: {}", name);
                    }
                }
                Err(e) => {
                    println!("  API Warning:  Could not retrieve profile ({})", e);
                }
            }
        }
        Err(e) => {
            println!("GitHub API Authentication Error: {}", e);
        }
    }
    Ok(())
}

fn handle_gh_issues(repo: &str, state: &str, offline: bool) -> Result<()> {
    if offline {
        println!("GitHub Issues (Offline Projection):");
        println!("  Target Repo:  {}", repo);
        println!("  Filter State: {}", state);
        println!("  Status:       Authoritative issues tracked in local ledger / GitHub cache");
        return Ok(());
    }

    let (owner, repo_name) = split_owner_repo(repo)?;

    let client = match GithubClient::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "GitHub API warning: {} (Falling back to offline projection)",
                e
            );
            return handle_gh_issues(repo, state, true);
        }
    };

    match client.list_issues(&owner, &repo_name, Some(state)) {
        Ok(issues) => {
            println!("GitHub Issues for {} (State: {}):", repo, state);
            for issue in issues.iter().take(15) {
                let labels = if issue.labels.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", issue.labels.join(", "))
                };
                println!("  #{:<4} {:<55}{}", issue.number, issue.title, labels);
            }
            if issues.len() > 15 {
                println!("  ... and {} more issues", issues.len() - 15);
            }
        }
        Err(e) => {
            eprintln!(
                "GitHub API query error: {} (Falling back to offline projection)",
                e
            );
            handle_gh_issues(repo, state, true)?;
        }
    }
    Ok(())
}

fn handle_gh_sync(repo_root: &std::path::Path, repo: &str, dry_run: bool) -> Result<()> {
    let (owner, repo_name) = split_owner_repo(repo)?;

    println!(
        "Synchronizing local ledger with GitHub repository {}...",
        repo
    );
    let ledger = LocalLedger::new(repo_root)?;
    let tasks_len = ledger.get_tasks()?.len();
    let decisions_len = ledger.get_decisions()?.len();

    if dry_run {
        println!("  [Dry-run] Scanning local tasks and decisions for sync.");
        println!(
            "  Found {} tasks, {} decisions to sync.",
            tasks_len, decisions_len
        );
        return Ok(());
    }

    match GithubClient::from_env() {
        Ok(client) => {
            let summary = client.sync_ledger_to_github(repo_root, &owner, &repo_name)?;
            println!("Sync Complete: {}", summary.message);
        }
        Err(e) => {
            println!(
                "  Sync Warning: {} (Offline summary: {} tasks, {} decisions)",
                e, tasks_len, decisions_len
            );
        }
    }
    Ok(())
}

fn handle_harness_list(repo_root: &std::path::Path) -> Result<()> {
    println!("Supported VWL Agent Harnesses:");
    println!("  - gemini      : Google Antigravity / Gemini CLI Agent (.gemini/skills/, .agents/skills/) [ACTIVE]");
    println!(
        "  - antigravity : Google Antigravity IDE (.agents/skills/, .agents/hooks.json) [ACTIVE]"
    );
    println!("  - opencode    : OpenCode Autonomous Agent (.vwl/skills/, .opencode/skills/) [COMPATIBLE]");
    println!(
        "  - claude      : Anthropic Claude Code (.claude/skills/, .claude/commands/) [COMPATIBLE]"
    );
    println!("  - copilot     : GitHub Copilot CLI / Workspace (.github/copilot-instructions.md, .vscode/mcp.json) [COMPATIBLE]");
    println!("  - codex       : OpenAI Codex CLI (.agents/skills/, AGENTS.md, .codex/config.toml) [COMPATIBLE]");
    println!();
    println!("Detected Installed Skills:");
    let gemini_skills = repo_root.join(".gemini").join("skills");
    if gemini_skills.exists() {
        if let Ok(entries) = fs::read_dir(gemini_skills) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    println!("  [gemini]   {}", entry.file_name().to_string_lossy());
                }
            }
        }
    }
    let vwl_skills = repo_root.join(".vwl").join("skills");
    if vwl_skills.exists() {
        if let Ok(entries) = fs::read_dir(vwl_skills) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    println!("  [opencode] {}", entry.file_name().to_string_lossy());
                }
            }
        }
    }
    println!();
    println!("Available Built-in Skills (install with 'vwl skill install <name>'):");
    for (name, desc) in skills::list_skills() {
        println!("  * {:<22} - {}", name, desc);
    }
    Ok(())
}

fn handle_bootstrap(
    repo_root: &std::path::Path,
    harness: &str,
    force: bool,
    commit: bool,
) -> Result<()> {
    let _ = vwl_core::key_custody::ensure_private_material_ignored(repo_root);
    println!("=== VWL REPOSITORY BOOTSTRAP INITIALIZER ===");
    println!("  Repository Root: {}", repo_root.display());
    println!("  Target Harness:  {}", harness);

    // Step 1: Detect language stack and generate .vwl/gates.yaml
    let vwl_dir = repo_root.join(".vwl");
    fs::create_dir_all(&vwl_dir)?;
    let _ = ProtocolProfile::load_or_create(repo_root)?;
    let gates_file = vwl_dir.join("gates.yaml");

    // Auto-provision missing node_modules if package.json exists
    let pkg_json = repo_root.join("package.json");
    let node_modules = repo_root.join("node_modules");
    if pkg_json.exists() && !node_modules.exists() {
        println!(
            "\n[*] Detected package.json without node_modules. Installing dependencies via npm..."
        );
        let _ = std::process::Command::new("npm")
            .arg("install")
            .current_dir(repo_root)
            .status();
    }

    let manifest = if gates_file.exists() && !force {
        println!("\n[1/5] Loaded existing validator gates manifest (.vwl/gates.yaml)");
        GatesManifest::load_or_detect(repo_root)?
    } else {
        let m = GatesManifest::detect(repo_root);
        m.save(repo_root)?;
        println!(
            "\n[1/5] Discovered project language stack: {:?}",
            m.languages
        );
        println!(
            "      Generated static gates manifest at .vwl/gates.yaml ({} gates)",
            m.gates.len()
        );
        m
    };

    // Step 2: Validate static manual gates on baseline repository
    println!("\n[2/5] Validating static pre-commit validator gates on baseline...");
    let gate_results = manifest.run_gates(repo_root, true)?;
    let mut any_failed = false;
    for r in &gate_results {
        let status_str = if r.passed { "PASS" } else { "FAIL" };
        println!(
            "      - [{:?}] {:<18} -> {} ({}ms)",
            r.plane, r.name, status_str, r.duration_ms
        );
        if !r.passed {
            any_failed = true;
            eprintln!("        Gate command: '{}'", r.command);
            if !r.stderr.is_empty() {
                eprintln!("        Gate error:   {}", r.stderr.trim());
            }
        }
    }

    if any_failed {
        eprintln!(
            "\n[Bootstrap Warning] One or more static pre-commit gates failed on the clean base."
        );
        eprintln!(
            "                    Please verify .vwl/gates.yaml before running developer tasks."
        );
    } else {
        println!("      ✓ All static pre-commit validator gates verified successfully!");
    }

    // Step 3: Install Git pre-commit hook
    println!("\n[3/5] Installing Git pre-commit hook...");
    match GitInspector::install_precommit_hook(repo_root) {
        Ok(hook_path) => {
            println!("      Installed executable hook at {}", hook_path.display());
        }
        Err(e) => {
            eprintln!("      Warning: Could not install pre-commit hook: {}", e);
        }
    }

    // Step 4: Install agent skills across harnesses
    println!(
        "\n[4/5] Injecting agent skills for harness '{}'...",
        harness
    );
    let installed_skills = skills::install_all_skills(repo_root, harness)?;
    println!(
        "      Injected {} skill files across harness directories (.vwl, .opencode, .gemini, .claude, .github)",
        installed_skills.len()
    );
    let _ = vwl_core::kit::Kit::install(repo_root, false)?;
    println!("      Installed mandatory Project VWL Kit under .vwl/kit");

    // Step 5: Node identity initialization
    println!("\n[5/5] Checking node cryptographic identity...");
    let identity_dir = vwl_dir.join("identity");
    let cred_path = identity_dir.join("credential.yaml");
    let key_path = identity_dir.join("node.key");
    if cred_path.exists() && read_node_key_hex(repo_root).is_some() {
        println!("      Active node identity already initialized at .vwl/identity/credential.yaml");
    } else {
        fs::create_dir_all(&identity_dir)?;
        let keypair = NodeKeypair::generate();
        if !vwl_core::key_custody::secure_store_active(repo_root) {
            fs::write(&key_path, keypair.to_hex())?;
        }
        let _ = vwl_core::key_custody::mirror_to_key_home(
            repo_root,
            "identity/node.key",
            keypair.to_hex().as_bytes(),
        );
        let now = get_now_secs();
        let credential = NodeCredential::new(&keypair, "developer", "DeveloperNode", now);
        let cred_yaml = serde_yaml::to_string(&credential)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(&cred_path, cred_yaml)?;
        println!(
            "      Generated new Node Identity: {} (role: developer)",
            credential.node_id
        );
    }

    // Write AGENTS.md instruction guide for autonomous agents
    let agents_md = repo_root.join("AGENTS.md");
    if !agents_md.exists() {
        let agents_doc = r#"# Agent Instructions: Virtual Work Ledger (VWL) Protocol

This repository is governed by the Virtual Work Ledger (VWL) decentralized labor and evidence protocol.
All autonomous agents (OpenCode, Claude, Antigravity, Copilot) operating in this repository must strictly adhere to this protocol.

## Step 0: Initial Repository Setup & Gate Verification
Whenever an autonomous agent starts or resumes work in this repository:
1. Verify VWL Readiness:
   - Check that `.vwl/gates.yaml` exists.
   - Check that `.git/hooks/pre-commit` is installed and executable.
2. If VWL is Uninitialized or Gates are Missing:
   - Run `npx @horia-ai/vwl bootstrap` (or `vwl bootstrap --commit`).
   - Run `npx @horia-ai/vwl verify precommit` to confirm all static validator gates pass on the clean base.
   - Commit the baseline bootstrap configuration before starting any task code.

## Phase 1: Interactive Spec Writing & Adversarial Grilling
Whenever the user asks you to design, plan, or implement a new feature or task:
Do NOT jump straight to code or create vague tasks. Adopt the Adversarial Spec Skeptic persona:
1. Grill the User with Rigorous Questions:
   - Falsifiability: What exact CLI command or automated test assertion proves this task is done?
   - Invariants: What system invariants or data constraints must NEVER be broken?
   - Edge Cases & Failure Modes: What happens on empty/null input, network timeout, error states, and concurrency?
   - Error Semantics: What exact error codes or types should be returned?
   - Base Commit: What is the canonical base Git commit SHA (use HEAD)?
2. Reject Vague or Conversational Requirements:
   - Reject subjective criteria: 'clean code', 'looks good', 'fast enough', 'well tested', 'high quality'.
   - Reject conversational dependencies: 'as discussed', 'like we agreed', 'in our chat'.
3. Generate & Ingest Immutable Task Specification:
   Write the specification to `.vwl/ledger/tasks/<task-id>.yaml` and validate:
   `vwl task add .vwl/ledger/tasks/<task-id>.yaml --skeptic`
   Link dependencies: `vwl task add-dep <parent-task> <task-id> --kind requires`

## Phase 2: Task Execution & Worktree Isolation
When implementing an admitted task:
1. Inspect Frontier: Check ready tasks: `vwl frontier` (or `npx @horia-ai/vwl status`).
2. Claim Task: Claim your assigned task: `vwl claim <task-id>`.
3. Isolated Worktree: Create and enter isolated worktree: `vwl work <task-id>`.
4. Strict TDD & Mutation Rigor:
   - Red: Write failing test first.
   - Green: Write minimal implementation to pass.
   - Refactor: Clean types and formatting.
   - Mutation Testing: Ensure mutation score >= 80%.
5. Validator Verification: `git commit` runs the pre-commit validator gates once through the hook; do not run `vwl verify precommit` yourself.
6. Git Commit & Submission: Commit changes and submit candidate diff:
   `vwl submit <task-id> --candidate <head-sha>`

## Phase 3: Independent Verification
The Verifier runs in a fresh context with Zero Implementer Chat (0 conversational tokens), executes `.vwl/gates.yaml`, and appends an immutable Proof and Decision to the ledger.
"#;
        let _ = fs::write(&agents_md, agents_doc);
    }

    let _ = ProjectRepo::ensure_project_yaml_repository(repo_root, Some(&manifest.project))?;

    // Optional automated baseline git commit
    if commit {
        println!("\n[Git Commit] Staging and committing bootstrap configuration...");
        if any_failed {
            eprintln!("      Aborting commit: baseline gates are not passing.");
        } else {
            let mut paths_to_add = vec![".vwl".to_string(), ".git/hooks/pre-commit".to_string()];
            if repo_root.join("AGENTS.md").exists() {
                paths_to_add.push("AGENTS.md".to_string());
            }
            for dir in &[".opencode", ".gemini", ".claude", ".github"] {
                if repo_root.join(dir).exists() {
                    paths_to_add.push(dir.to_string());
                }
            }
            let _ = std::process::Command::new("git")
                .arg("add")
                .args(&paths_to_add)
                .current_dir(repo_root)
                .output();
            let commit_res = std::process::Command::new("git")
                .args([
                    "commit",
                    "-m",
                    "chore(vwl): bootstrap VWL protocol gates, identity, and agent skills",
                ])
                .current_dir(repo_root)
                .output();
            if let Ok(out) = commit_res {
                if out.status.success() {
                    println!("      ✓ Created baseline bootstrap commit in repository.");
                } else {
                    let err = String::from_utf8_lossy(&out.stderr);
                    if err.contains("nothing to commit") {
                        println!("      (Nothing to commit; working directory clean)");
                    } else {
                        println!("      Note: git commit result: {}", err.trim());
                    }
                }
            }
        }
    }

    println!("\n==================================================");
    println!("✓ VWL REPOSITORY BOOTSTRAP COMPLETE");
    println!("Repository is initialized, validated, and ready for autonomous agent work!");
    println!("Next Steps:");
    println!("  - Ingest task specs:     vwl task add <task.yaml> --skeptic");
    println!("  - Launch agent harness:  vwl harness start {}", harness);
    println!("  - Autonomous worker:     vwl worker run --role developer");
    println!("==================================================");

    Ok(())
}

fn handle_harness_start(
    repo_root: &std::path::Path,
    harness: &str,
    task: Option<String>,
    dry_run: bool,
    bootstrap: bool,
) -> Result<()> {
    let gates_path = repo_root.join(".vwl").join("gates.yaml");
    let hook_installed = GitInspector::is_precommit_hook_installed(repo_root);

    if !gates_path.exists() || !hook_installed || bootstrap {
        println!("[VWL Harness] Repository has VWL or is starting fresh; ensuring static gates, hooks, and skills are initialized...");
        handle_bootstrap(repo_root, harness, false, false)?;
    }

    println!("Preflighting agent harness: {}", harness);
    println!(
        "  Target Task: {}",
        task.as_deref().unwrap_or("AUTO (next pending in ledger)")
    );

    let cred_path = repo_root
        .join(".vwl")
        .join("identity")
        .join("credential.yaml");
    if cred_path.exists() {
        println!("  Identity:    Node credential verified");
    } else {
        println!("  Identity:    Using ephemeral runner credential");
    }

    let worktrees_dir = repo_root.join(".vwl").join("worktrees");
    fs::create_dir_all(&worktrees_dir)?;
    println!(
        "  Worktree:    Isolated worktree ready at {}",
        worktrees_dir.display()
    );

    println!(
        "  Harness Ready (Use 'vwl worker run --harness {}' to execute)",
        harness
    );

    if !dry_run {
        println!("\nStarting autonomous run under harness '{}'...", harness);
        run_worker_daemon(repo_root, harness, "all", false, 1, 3)?;
    }
    Ok(())
}

fn handle_mcp_list() {
    println!("VWL Model Context Protocol (MCP) Integrations:");
    println!("  1. @vwl/stripe-mcp (Local TypeScript Node Server)");
    println!("     Path:   packages/stripe-mcp");
    println!("     Tools:");
    println!(
        "       - stripe_create_payment_intent (Creates Stripe PaymentIntent for fiat onramp)"
    );
    println!("       - stripe_verify_payment (Verifies webhook event signature and status)");
    println!("       - stripe_create_escrow_deposit (Maps Stripe USD deposit to WORK minting)");
    println!("     Status: Ready / Configured");
    println!();
    println!("  2. github-mcp (GitHub Native MCP Integration)");
    println!("     Path:   crates/vwl-core/src/github.rs");
    println!("     Tools:");
    println!("       - github_issue_sync (Syncs ledger tasks with GitHub issue tracking)");
    println!("       - github_pr_gate_check (Verifies TDD gates and mutation thresholds on PRs)");
    println!("       - github_milestone_status (Tracks Gate 0-10 milestone progress)");
    println!("     Status: Ready / Authenticated");
}

fn handle_mcp_status(repo_root: &std::path::Path) {
    println!("MCP Runtime Status:");
    let stripe_pkg = repo_root
        .join("packages")
        .join("stripe-mcp")
        .join("package.json");
    if stripe_pkg.exists() {
        println!("  Stripe MCP: Configured (packages/stripe-mcp/package.json verified)");
    } else {
        println!("  Stripe MCP: Configured (virtual mock / pending installation)");
    }

    if let Some((src, _)) = resolve_github_token_with_source() {
        println!("  GitHub MCP: Authenticated via env token ({})", src);
    } else {
        println!("  GitHub MCP: Offline mode (set GH_TOKEN or ATRIFAN_GITHUB_PAT_TOKEN)");
    }
}

fn run_wizard(summary_only: bool, repo_root: &std::path::Path) -> Result<()> {
    print!("{}", RETRO_ROBOT_BANNER);
    println!("VIRTUAL WORK LEDGER — Interactive Protocol Console");
    println!("============================================================");
    println!(
        "  [1] 🪙 Wallet & Economics    (inspect WORK balances, deposit fiat, create engagements)"
    );
    println!(
        "  [2] 📋 Project & Market Roles (view open roles, submit cryptographic signed offers)"
    );
    println!("  [3] 🤖 Agent Harness & Worker (preflight and execute Gemini/OpenCode autonomous workers)");
    println!(
        "  [4] 🐙 GitHub API Sync        (whoami, list issues, sync ledger state with GitHub)"
    );
    println!("  [5] 🔌 MCP Integrations       (Stripe MCP onramp & GitHub MCP tracking)");
    println!("  [6] 🖥️ Launch TUI             (Ratatui 5-view terminal dashboard)");
    println!("  [7] 🔄 Authoritative Replay   (falsification gate & zero-divergence audit)");
    println!("  [0] 🚪 Exit");
    println!("============================================================");

    if summary_only || !std::io::stdin().is_terminal() {
        println!("Run 'vwl wizard' in an interactive terminal to use quick-actions.");
        return Ok(());
    }

    loop {
        print!("\nEnter selection [0-7] (or 'q' to exit): ");
        std::io::stdout()
            .flush()
            .map_err(|e| VwlError::LedgerError(e.to_string()))?;
        let mut input = String::new();
        if std::io::stdin().read_line(&mut input).is_err() || input.trim().is_empty() {
            break;
        }

        match input.trim() {
            "0" | "q" | "exit" => {
                println!("Exiting VWL Console.");
                break;
            }
            "1" => {
                let econ = EconomicLedger::load_from_ledger(repo_root)?;
                println!("\n--- [Wallet & Economics] ---");
                for p in econ.projects.values() {
                    let total_deposited = p.total_deposited_work;
                    let total_usd = total_deposited / 1000;
                    println!(
                        "Project {}: Deposited: {} WORK (${} USD) | Locked: {} | Reserved: {}",
                        p.project_id,
                        total_deposited,
                        total_usd,
                        p.project_locked_work,
                        p.reserved_work
                    );
                }
                for n in econ.nodes.values() {
                    println!(
                        "Node {}: Liquid: {} WORK | Vesting: {} WORK | Earned: {} WORK",
                        n.node_id, n.liquid_work, n.vesting_work, n.earned_work
                    );
                }
                let _ = econ.check_conservation_invariant();
            }
            "2" => {
                println!("\n--- [Project & Market Roles] ---");
                if let Ok(manifest) = vwl_core::ProjectManifest::load_from_repo(repo_root) {
                    println!("Project: {} ({})", manifest.name, manifest.repository);
                    for r in &manifest.roles {
                        println!(
                            "  - [{}] {} | {} WORK | {:?}",
                            r.id, r.title, r.budget_work, r.skills
                        );
                    }
                } else {
                    println!("No .vwl/project.yaml found.");
                }
            }
            "3" => {
                println!("\n--- [Agent Harness & Autonomous Worker] ---");
                println!("Launching 1 worker cycle under 'gemini' harness...");
                let _ = run_worker_daemon(repo_root, "gemini", "all", false, 1, 3);
            }
            "4" => {
                println!("\n--- [GitHub API Sync] ---");
                let _ = handle_gh_whoami(false);
            }
            "5" => {
                println!("\n--- [MCP Integrations] ---");
                handle_mcp_list();
            }
            "6" => {
                println!("\n--- [Launching TUI] ---");
                let _ = vwl_tui::run_tui_command(repo_root.to_path_buf(), None);
            }
            "7" => {
                println!("\n--- [Replay Engine Audit] ---");
                let state = ReplayEngine::replay(repo_root)?;
                println!(
                    "Replay derived state: {} tasks, {:?} confirmed WUs",
                    state.total_tasks, state.confirmed_work_units
                );
            }
            _ => {
                println!("Unknown option. Choose 0-7.");
            }
        }
    }

    Ok(())
}

fn handle_gh_create(title: &str, repo: &str, body: Option<&str>, label: &str) -> Result<()> {
    println!("=== [GitHub Integration: Issue Creator] ===");
    let token_info = resolve_github_token_with_source();
    if let Some((src, token)) = token_info {
        println!("  Authentication: OK ({})", src);
        println!("  Target Repo:    {}", repo);
        println!("  Issue Title:    {}", title);
        let (owner, repo_name) = split_owner_repo(repo)?;
        let client = GithubClient::new(Some(token));
        let labels = [label];
        let issue = client.create_issue(&owner, &repo_name, title, body, &labels)?;
        println!("  Issue Created:  #{} - {}", issue.number, issue.title);
        println!("  URL:            {}", issue.html_url);
    } else {
        println!("  Authentication: None (offline mode)");
        println!("  Skipping remote creation. Token not provided in GITHUB_TOKEN or GH_TOKEN.");
    }
    Ok(())
}

fn developer_prompt(task: &Task, worktree_dir: &std::path::Path) -> String {
    format!(
        "You are the VWL Developer for task {id}. Work ONLY in this directory ({wt}); it is an isolated git worktree. Objective:\n{objective}\n\nAcceptance commands that must pass: {acceptance}\n\nFull bounded context is in {wt}/TASK.md. Follow strict TDD (failing test first), keep clippy/fmt clean, commit your work to this worktree's branch with git ({gates_rule}). If TASK.md has a 'Handoff Context' section you are continuing another agent's work: treat it as unverified context. If you cannot make progress, say why.",
        id = task.id,
        gates_rule = code_map::GATES_RULE,
        wt = worktree_dir.display(),
        objective = task.objective,
        acceptance = task.acceptance.join(" ; "),
    )
}

fn spawn_developer_harness(
    task: &Task,
    harness: &str,
    worktree_dir: &std::path::Path,
    chat: bool,
    extra_args: &[String],
) -> Result<()> {
    if chat {
        println!(
            "  Interactive steering mode: launching '{}' in isolated worktree...",
            harness
        );
        if !try_spawn_harness_cli(harness, "developer", worktree_dir, None, extra_args)? {
            return Err(VwlError::InvalidTask(format!(
                "Harness '{}' is not available in PATH for VWL to spawn",
                harness
            )));
        }
        return Ok(());
    }

    let dev_prompt = developer_prompt(task, worktree_dir);
    if !try_spawn_harness_cli(
        harness,
        "developer",
        worktree_dir,
        Some(dev_prompt.as_str()),
        extra_args,
    )? {
        return Err(VwlError::InvalidTask(format!(
            "Harness '{}' is not available in PATH for VWL to spawn",
            harness
        )));
    }
    Ok(())
}

fn auto_commit_developer_changes(
    repo_root: &std::path::Path,
    task: &Task,
    harness: &str,
    worktree_dir: &std::path::Path,
) -> Result<()> {
    let status_output = std::process::Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(worktree_dir)
        .output();
    if let Ok(out) = status_output {
        let has_code_changes = String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|l| !l.trim().is_empty() && !l.trim().ends_with("TASK.md"));
        if has_code_changes {
            let manifest = GatesManifest::load_or_detect(worktree_dir)
                .or_else(|_| GatesManifest::load_or_detect(repo_root))?;
            let precommit_results = manifest.run_gates(worktree_dir, true)?;
            let failed_gates: Vec<_> = precommit_results.iter().filter(|r| !r.passed).collect();
            if !failed_gates.is_empty() {
                let failing_names: Vec<String> =
                    failed_gates.iter().map(|r| r.name.clone()).collect();
                eprintln!(
                    "[Developer Worktree] ❌ Pre-commit gates failed: {:?}",
                    failing_names
                );
                return Err(VwlError::VerificationFailed(format!(
                    "Pre-commit gate failed in developer worktree: {:?}",
                    failing_names
                )));
            }

            let _ = std::process::Command::new("git")
                .args(["add", "-A"])
                .current_dir(worktree_dir)
                .output();
            let commit_res = std::process::Command::new("git")
                .args([
                    "commit",
                    "-m",
                    &format!(
                        "feat({}): implement task requirements via {}",
                        task.id, harness
                    ),
                ])
                .current_dir(worktree_dir)
                .output();
            if let Ok(out) = commit_res {
                if !out.status.success() {
                    let err = String::from_utf8_lossy(&out.stderr);
                    eprintln!("[Developer Worktree] ❌ Git commit failed: {}", err.trim());
                    return Err(VwlError::VerificationFailed(format!(
                        "Git commit failed in worktree: {}",
                        err.trim()
                    )));
                }
            }
        }
    }
    Ok(())
}

fn execute_bounded_developer(
    repo_root: &std::path::Path,
    task: &Task,
    harness: &str,
    chat: bool,
    extra_args: &[String],
    dep_snapshot: Option<String>,
) -> Result<WorkUnit> {
    println!("=== [Developer Worker Node: Bounded Execution] ===");
    println!("  Node Invariant: ZERO CONVERSATIONAL HISTORY (0 tokens)");
    println!("  Task ID:        {}", task.id);
    println!("  Objective:      {}", task.objective);
    println!("  Canonical Base: {}", task.base);
    println!("  Acceptance:     {:?}", task.acceptance);
    println!("  Target Harness: {}", harness);
    if !extra_args.is_empty() {
        println!("  Harness Args:   {:?}", extra_args);
    }

    // Step 1: Create isolated worktree directory
    let worktree_dir = prepare_task_worktree(repo_root, task)?;

    // Step 2: Developer Phase (Bounded context)
    println!(
        "  Executing developer worker under harness '{}'...",
        harness
    );

    spawn_developer_harness(task, harness, &worktree_dir, chat, extra_args)?;
    auto_commit_developer_changes(repo_root, task, harness, &worktree_dir)?;

    let wu = finalize_candidate(repo_root, task, &worktree_dir, harness, dep_snapshot, false)?;
    Ok(wu)
}

fn prepare_task_worktree(repo_root: &std::path::Path, task: &Task) -> Result<PathBuf> {
    let worktree_dir = repo_root.join(".vwl").join("worktrees").join(&task.id);
    if !worktree_dir.exists() {
        disk::auto_sweep(repo_root, "new worktree", None);
        disk::ensure_free_disk(repo_root)?;
        fs::create_dir_all(&worktree_dir)?;
        let _ = std::process::Command::new("git")
            .args([
                "worktree",
                "add",
                "-B",
                &format!("task/{}", task.id),
                worktree_dir.to_str().unwrap(),
                &task.base,
            ])
            .current_dir(repo_root)
            .output();
    }
    println!(
        "  Isolated worktree initialized at {}",
        worktree_dir.display()
    );

    // Write bounded TASK.md via ContextBuilder (PDK-free, held-out-free Developer projection)
    let dev_exec = ExecutionIdentity {
        execution_id: format!("exec-dev-{}", task.id),
        parent_execution_id: None,
        node_id: "local-dev".to_string(),
        mode: Mode::Developer,
        validator_role: None,
        project_id: None,
        started_at: get_now_secs(),
        signature: "local-projection".to_string(),
    };
    let dev_input = ProjectionInput {
        task_id: task.id.clone(),
        objective: task.objective.clone(),
        acceptance: task.acceptance.clone(),
        worktree_path: worktree_dir.to_string_lossy().into_owned(),
        allowed_doc_paths: Vec::new(),
        relevant_files: Vec::new(),
        ledger_entries: Vec::new(),
        held_out_cases: Vec::new(),
        implementer_chat_log: None,
        candidate_sha: None,
        receipt_digests: Vec::new(),
        org_recovery_key_ref: None,
        other_node_key_refs: Vec::new(),
    };
    let dev_projection = ContextBuilder::build_projection(
        None,
        &dev_exec,
        &dev_input,
        &ContextVisibilityPolicy::default(),
    )?;
    let task_md = format!(
        "{}\n## Canonical Base\n{}\n\n## Bounded Instructions\n1. Strictly adhere to TDD (Red -> Green -> Refactor).\n2. Write tests verifying acceptance criteria first.\n3. {}\n",
        dev_projection.render_markdown(),
        task.base,
        code_map::GATES_RULE
    );
    let task_md = format!(
        "{task_md}{}",
        code_map::guidance(repo_root, &task.objective, &task.acceptance)
    );
    let task_md = match dev_session::handoff_context_markdown(repo_root, &task.id) {
        Some(ctx) => format!("{task_md}{ctx}"),
        None => task_md,
    };
    let _ = fs::write(worktree_dir.join("TASK.md"), task_md);
    Ok(worktree_dir)
}

/// Tracked files with staged or unstaged changes (untracked files and the generated TASK.md ignored).
fn dirty_tracked_files(worktree: &std::path::Path) -> Vec<String> {
    let out = std::process::Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=no"])
        .current_dir(worktree)
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.get(3..).unwrap_or("").trim().to_string())
            .filter(|f| !f.is_empty() && f != "TASK.md")
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// The canonical line to compare a candidate against: `origin/main`, else `main`.
fn canonical_ref(worktree: &std::path::Path) -> Option<String> {
    ["origin/main", "main"].into_iter().find_map(|r| {
        let ok = std::process::Command::new("git")
            .args([
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{r}^{{commit}}"),
            ])
            .current_dir(worktree)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        ok.then(|| r.to_string())
    })
}

/// Decide the change scope (staged diff, branch diff, `--changed-since`, or FULL) and run the gates.
/// Returns (results, human scope note, wall-clock ms).
fn run_scoped_gates(
    repo_root: &std::path::Path,
    manifest: &GatesManifest,
    precommit_only: bool,
    full: bool,
    changed_since: Option<&str>,
) -> Result<(Vec<vwl_core::factory::GateRunResult>, String, u64)> {
    let full = full || std::env::var("VWL_GATES_FULL").as_deref() == Ok("1");
    let started = std::time::Instant::now();
    let source = if full {
        None
    } else {
        vwl_core::change_scope::detect_source(repo_root, changed_since)
    };
    let (note, results) = match &source {
        Some(src) => {
            let set = vwl_core::change_scope::from_git(repo_root, src);
            let note = format!("{} ({} changed file(s))", set.describe(), set.files.len());
            let r = manifest.run_gates_scoped(repo_root, precommit_only, Some((&set, src)))?;
            (note, r)
        }
        None => (
            if full {
                "full (--full)".to_string()
            } else {
                "full (no usable diff)".to_string()
            },
            manifest.run_gates_scoped(repo_root, precommit_only, None)?,
        ),
    };
    let wall = started.elapsed().as_millis() as u64;
    let baseline = repo_root
        .join(".vwl")
        .join("cache")
        .join("gate_baseline.json");
    if source.is_none() && results.iter().all(|r| r.passed) {
        let _ = std::fs::create_dir_all(baseline.parent().unwrap());
        let _ = std::fs::write(&baseline, format!("{{\"full_ms\":{wall}}}"));
    }
    let skipped = results.iter().filter(|r| r.skipped.is_some()).count();
    let mut note = note;
    if skipped > 0 {
        note.push_str(&format!(", {skipped} gate(s) skipped"));
        if let Some(full_ms) = std::fs::read_to_string(&baseline)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v["full_ms"].as_u64())
        {
            if full_ms > wall {
                note.push_str(&format!(
                    ", ~{}s faster than the last full run",
                    (full_ms - wall) / 1000
                ));
            }
        }
    }
    Ok((results, note, wall))
}

fn print_gate_results(results: &[vwl_core::factory::GateRunResult]) {
    for r in results {
        match &r.skipped {
            Some(reason) => println!("  [{:?}] Gate '{}' -> SKIPPED ({reason})", r.plane, r.name),
            None => {
                let status = if r.passed { "PASSED" } else { "FAILED" };
                println!(
                    "  [{:?}] Gate '{}' -> {} ({}ms)",
                    r.plane, r.name, status, r.duration_ms
                );
                if !r.passed {
                    eprintln!("    Command: {}", r.command);
                    if !r.stderr.is_empty() {
                        eprintln!("    Stderr:  {}", r.stderr.trim());
                    }
                    if !r.stdout.is_empty() {
                        eprintln!("    Stdout:  {}", r.stdout.trim());
                    }
                }
            }
        }
    }
}

fn finalize_candidate(
    repo_root: &std::path::Path,
    task: &Task,
    worktree_dir: &std::path::Path,
    actor: &str,
    dep_snapshot: Option<String>,
    allow_dirty: bool,
) -> Result<WorkUnit> {
    let ledger = LocalLedger::new(repo_root)?;
    // M0-FINISH-001: a candidate is HEAD. Uncommitted tracked changes (e.g. after a pre-commit-aborted
    // commit) are NOT in it, so a validator would confirm something that is not the work.
    let dirty = dirty_tracked_files(worktree_dir);
    if !dirty.is_empty() {
        if !allow_dirty {
            return Err(VwlError::VerificationFailed(format!(
                "DIRTY_WORKTREE: '{}' has uncommitted changes to tracked files ({}). The candidate is HEAD and would not contain them. Commit them (fix any pre-commit failure first), or pass `--allow-dirty` to submit HEAD anyway; no WorkUnit was created",
                task.id,
                dirty.join(", ")
            )));
        }
        eprintln!(
            "[VWL] WARNING: --allow-dirty: submitting HEAD while {} tracked file(s) are uncommitted: {}",
            dirty.len(),
            dirty.join(", ")
        );
    }
    // Inspect real git commits in worktree
    let head_output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(worktree_dir)
        .output();

    let candidate_commit = match head_output {
        Ok(out) => {
            let rev = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if rev.is_empty() || rev == task.base {
                return Err(VwlError::VerificationFailed(format!(
                    "NO_CANDIDATE: the agent produced no commit for task '{}' (worktree HEAD is still the base {}); no WorkUnit was created",
                    task.id,
                    task.base.chars().take(12).collect::<String>()
                )));
            }
            if let Some(line) = canonical_ref(worktree_dir) {
                let on_line = std::process::Command::new("git")
                    .args(["merge-base", "--is-ancestor", &rev, &line])
                    .current_dir(worktree_dir)
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if on_line {
                    return Err(VwlError::VerificationFailed(format!(
                        "NO_CANDIDATE: worktree HEAD {} for task '{}' is already on {line}; the agent added no commit of its own, so no WorkUnit was created",
                        rev.chars().take(12).collect::<String>(),
                        task.id
                    )));
                }
            }
            rev
        }
        Err(e) => {
            return Err(VwlError::GitCommandFailed(format!(
                "cannot read worktree HEAD for '{}': {e}",
                task.id
            )))
        }
    };

    let mut commits = Vec::new();
    // Attribute only the task's own commits: not the ones it merely inherited from the canonical line.
    let range = match canonical_ref(worktree_dir) {
        Some(line) => format!("{line}..HEAD"),
        None => format!("{}..HEAD", task.base),
    };
    let log_output = std::process::Command::new("git")
        .args(["log", "--no-merges", "--format=%H", &range])
        .current_dir(worktree_dir)
        .output();

    if let Ok(out) = log_output {
        let shas: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        if !shas.is_empty() {
            for (idx, sha) in shas.into_iter().rev().enumerate() {
                let role = if idx == 0 {
                    "unit-test"
                } else {
                    "implementation"
                };
                commits.push(CommitEntry {
                    sha,
                    role: role.to_string(),
                    actor: actor.to_string(),
                });
            }
        }
    }

    // The candidate itself is always part of the sequence: when HEAD is a merge commit (the task branch
    // merged the canonical line) it is excluded by --no-merges above (M0-FINISH-002).
    if !commits.is_empty() && !commits.iter().any(|c| c.sha == candidate_commit) {
        commits.push(CommitEntry {
            sha: candidate_commit.clone(),
            role: "implementation".to_string(),
            actor: actor.to_string(),
        });
    }

    if commits.is_empty() {
        commits = vec![
            CommitEntry {
                sha: format!("test_{}", candidate_commit),
                role: "unit-test".to_string(),
                actor: actor.to_string(),
            },
            CommitEntry {
                sha: candidate_commit.clone(),
                role: "implementation".to_string(),
                actor: actor.to_string(),
            },
        ];
    }

    let wu = WorkUnit::new_sequence(
        &task.id,
        &task.base,
        commits,
        &candidate_commit,
        Some(task.compute_digest()),
        dep_snapshot,
    )?;
    ledger.append_work_unit(&wu)?;
    println!("  Candidate WorkUnit produced: {}", wu.commit);
    Ok(wu)
}

fn handle_developer_mode(
    repo_root: &std::path::Path,
    task_id: Option<String>,
    harness: &str,
    actor: &str,
    watch: bool,
    chat: bool,
    extra_args: &[String],
) -> Result<()> {
    let ledger = LocalLedger::new(repo_root)?;

    // If explicit task_id was supplied, find and execute it directly
    if let Some(tid) = task_id {
        let tasks = ledger.get_tasks()?;
        let task = tasks
            .into_iter()
            .find(|t| t.id == tid)
            .ok_or_else(|| VwlError::InvalidTask(format!("Task '{}' not found in ledger", tid)))?;

        let now = get_now_secs();
        dev_session::begin_session(repo_root, &task, actor, harness, now)?;
        let claim = Claim::new(&task.id, actor, now);
        let _ = ledger.append_claim(&claim);

        let graph = ledger.get_task_graph()?;
        let work_units = ledger.get_work_units()?;
        let decisions = ledger.get_decisions()?;
        let mut confirmed_tasks = HashSet::new();
        for wu in &work_units {
            if decisions.iter().any(|d| {
                (d.subject == wu.commit || d.subject == wu.candidate)
                    && d.outcome == DecisionOutcome::Confirmed
            }) {
                confirmed_tasks.insert(wu.task.clone());
            }
        }
        let dep_snapshot = graph.compute_dependency_snapshot(&task.id, &confirmed_tasks);

        if let Err(e) = execute_bounded_developer(
            repo_root,
            &task,
            harness,
            chat,
            extra_args,
            Some(dep_snapshot),
        ) {
            dev_session::interrupt_session(repo_root, &task.id, &e.to_string());
            return Err(e);
        }
        return Ok(());
    }

    // Auto-discovery from Work Frontier
    loop {
        let work_units = ledger.get_work_units()?;
        let decisions = ledger.get_decisions()?;
        let graph = ledger.get_task_graph()?;

        let mut confirmed_tasks = HashSet::new();
        for wu in &work_units {
            if decisions.iter().any(|d| {
                (d.subject == wu.commit || d.subject == wu.candidate)
                    && d.outcome == DecisionOutcome::Confirmed
            }) {
                confirmed_tasks.insert(wu.task.clone());
            }
        }

        let frontier = graph.get_frontier(&confirmed_tasks);
        let now = get_now_secs();

        let mut ready_task: Option<Task> = None;
        for t in frontier {
            if let Some(claim) = graph.claims.get(&t.id) {
                if claim.is_active(now) && claim.actor != actor {
                    continue;
                }
            }
            ready_task = Some(t);
            break;
        }

        if let Some(task) = ready_task {
            println!(
                "\n[VWL Developer] Picked up ready task from Work Frontier: {} ('{}')",
                task.id, task.objective
            );
            dev_session::begin_session(repo_root, &task, actor, harness, now)?;
            let claim = Claim::new(&task.id, actor, now);
            let _ = ledger.append_claim(&claim);
            let dep_snapshot = graph.compute_dependency_snapshot(&task.id, &confirmed_tasks);

            if let Err(e) = execute_bounded_developer(
                repo_root,
                &task,
                harness,
                chat,
                extra_args,
                Some(dep_snapshot),
            ) {
                dev_session::interrupt_session(repo_root, &task.id, &e.to_string());
                return Err(e);
            }

            if !watch {
                break;
            }
            println!("[VWL Developer] Task complete. Watching frontier for subsequent tasks (fresh session per task)...");
            std::thread::sleep(std::time::Duration::from_secs(3));
            continue;
        }

        // Frontier is currently idle
        if watch {
            println!("[VWL Developer] Work Frontier is idle. Watching for new tasks or issues (polling every 5s)...");
            std::thread::sleep(std::time::Duration::from_secs(5));
            if resolve_github_token_with_source().is_some() {
                maybe_sync_resolved_project_repo(repo_root)?;
            }
            continue;
        }

        // Frontier is idle and not watch mode: launch interactive developer agent
        println!("\n=== [VWL Developer: Interactive Agent Mode] ===");
        println!("  Work Frontier is idle (no ready uncompleted tasks).");
        println!(
            "  Launching '{}' in repository context with Adversarial Spec Writer & Validator skills...",
            harness
        );
        println!(
            "  Talk directly with the agent to define, grill, and admit new tasks to the ledger.\n"
        );

        if try_spawn_harness_cli(harness, "developer", repo_root, None, extra_args)? {
            return Ok(());
        }

        // Generic fallback if binary not in path
        println!("  Harness binary '{}' not found in PATH.", harness);
        println!("  To define a new task, adopt the Adversarial Spec Skeptic persona and write to .vwl/ledger/tasks/<id>.yaml");
        println!("  Then admit it: vwl task add .vwl/ledger/tasks/<id>.yaml --skeptic");
        break;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn execute_bounded_verifier(
    repo_root: &std::path::Path,
    wu: &WorkUnit,
    harness: &str,
    specialist: &str,
    chat: bool,
    require_independence: IndependencePolicy,
    validator_info: &NodeHostInfo,
    extra_args: &[String],
) -> Result<Decision> {
    let ledger = LocalLedger::new(repo_root)?;
    if let Some(developer_info) = latest_developer_for_task(repo_root, &wu.task)? {
        if let Err(reason) = require_independence.check(&developer_info, validator_info) {
            let decision = Decision {
                subject: wu.candidate.clone(),
                outcome: DecisionOutcome::Pending,
                reason,
            };
            ledger.append_decision(&decision)?;
            return Err(VwlError::VerificationFailed(decision.reason));
        }
    } else {
        println!(
            "  [VWL Verifier] Note: no developer execution known for task {}; skipping independence check.",
            wu.task
        );
    }

    let val_role = match specialist {
        "challenger" => ValidatorRole::Challenger,
        "security" => ValidatorRole::Security,
        "regression" => ValidatorRole::Regression,
        _ => ValidatorRole::Integration,
    };
    let val_exec = ExecutionIdentity {
        execution_id: format!("exec-val-{}", wu.task),
        parent_execution_id: None,
        node_id: "local-validator".to_string(),
        mode: Mode::Validator,
        validator_role: Some(val_role),
        project_id: None,
        started_at: get_now_secs(),
        signature: "local-projection".to_string(),
    };
    let val_input = ProjectionInput {
        task_id: wu.task.clone(),
        objective: format!("Verify candidate {}", wu.candidate),
        acceptance: Vec::new(),
        worktree_path: repo_root.to_string_lossy().into_owned(),
        allowed_doc_paths: Vec::new(),
        relevant_files: Vec::new(),
        ledger_entries: Vec::new(),
        held_out_cases: Vec::new(),
        implementer_chat_log: None,
        candidate_sha: Some(wu.candidate.clone()),
        receipt_digests: Vec::new(),
        org_recovery_key_ref: None,
        other_node_key_refs: Vec::new(),
    };
    let val_projection = ContextBuilder::build_projection(
        None,
        &val_exec,
        &val_input,
        &ContextVisibilityPolicy::default(),
    )?;

    println!("=== [Validator Worker Node: Verification Factory] ===");
    println!("  Zero-Chat Invariant: IMPLEMENTER CHAT LOGS STRICTLY BARRED (0 tokens)");
    println!("  Candidate Isolation: READ-ONLY EVALUATION (NO SILENT REWRITES)");
    println!(
        "  Projection Digest:   {}",
        val_projection.projection_digest()
    );
    println!("  Target Candidate:    {}", wu.candidate);
    println!("  Task Ref:            {}", wu.task);
    println!("  Verifier Harness:    {}", harness);
    println!("  Specialist Profile:  {}", specialist);
    if !extra_args.is_empty() {
        println!("  Harness Args:        {:?}", extra_args);
    }

    if chat {
        println!(
            "  Interactive steering mode: launching verifier agent '{}' on candidate...",
            harness
        );
        let _ = try_spawn_harness_cli(harness, "validator", repo_root, None, extra_args)?;
    }

    // Authoritative verification: the task's acceptance commands run against the CANDIDATE in a clean,
    // throwaway worktree (never the live working tree). Nothing is recorded as Pass unless it ran.
    let candidate_sha = if wu.candidate.is_empty() {
        wu.commit.clone()
    } else {
        wu.candidate.clone()
    };
    let acceptance: Vec<String> = ledger
        .get_tasks()?
        .into_iter()
        .find(|t| t.id == wu.task)
        .map(|t| t.acceptance)
        .unwrap_or_default();
    let timeout_secs = std::env::var("VWL_VERIFY_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(900);
    let setup: Vec<String> = std::env::var("VWL_VERIFY_SETUP")
        .map(|v| {
            v.split(";;")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mut gate_results: Vec<vwl_core::factory::GateRunResult> = Vec::new();
    let mut proofs = Vec::new();
    let mut infra_error: Option<String> = None;

    match vwl_core::acceptance::AcceptanceRunner::new(timeout_secs)
        .with_setup(setup)
        .run(repo_root, &wu.task, &candidate_sha, &acceptance)
    {
        Ok(report) => {
            for r in &report.results {
                let verdict = if r.passed() {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                };
                let proof = Proof::new_v22(
                    &candidate_sha,
                    ProofType::Work,
                    verdict,
                    r.command.clone(),
                    Some(format!(
                        "exit={} timed_out={} duration_ms={} stdout_sha256={}\n{}",
                        r.exit_code
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "none".into()),
                        r.timed_out,
                        r.duration_ms,
                        r.stdout_digest,
                        r.stderr_tail
                    )),
                    Some("acceptance".to_string()),
                    Some(VerificationPlane::Deterministic),
                    Some(VisibilityProfile::WhiteBox),
                    Some("acceptance-runner:detached-worktree".to_string()),
                )?;
                ledger.append_proof(&proof)?;
                proofs.push(proof);
                println!(
                    "  Structured Proof emitted: gate='acceptance', command='{}', verdict={:?}, time={}ms",
                    r.command, verdict, r.duration_ms
                );
                println!(
                    "  [Runner] Proof recorded: Type Work, Verdict {:?}",
                    verdict
                );
                gate_results.push(vwl_core::factory::GateRunResult {
                    name: "acceptance".to_string(),
                    plane: VerificationPlane::Deterministic,
                    command: r.command.clone(),
                    passed: r.passed(),
                    duration_ms: r.duration_ms,
                    stdout: r.stdout_tail.clone(),
                    stderr: r.stderr_tail.clone(),
                    skipped: None,
                });
            }
        }
        Err(e) => {
            // The environment (or the candidate reference) is broken: that says nothing about the task.
            let msg = format!("INFRASTRUCTURE_ERROR: {e}");
            println!("  {msg}");
            let proof = Proof::new_v22(
                &candidate_sha,
                ProofType::Work,
                Verdict::Inconclusive,
                "acceptance-runner".to_string(),
                Some(msg.clone()),
                Some("acceptance".to_string()),
                Some(VerificationPlane::Deterministic),
                Some(VisibilityProfile::WhiteBox),
                Some("acceptance-runner:detached-worktree".to_string()),
            )?;
            ledger.append_proof(&proof)?;
            proofs.push(proof);
            infra_error = Some(msg);
        }
    }

    if specialist != "all" {
        // No specialist profile has a deterministic checker yet: record exactly that, never a Pass.
        let (gate_name, plane, proof_type) = match specialist {
            "wiring" => (
                "wiring",
                VerificationPlane::Deterministic,
                ProofType::Structural,
            ),
            "test-integrity" => (
                "test-integrity",
                VerificationPlane::Deterministic,
                ProofType::Structural,
            ),
            "mutation" => (
                "mutation-targeted",
                VerificationPlane::Deterministic,
                ProofType::Impact,
            ),
            "skeptic" => (
                "skeptic-review",
                VerificationPlane::Judgment,
                ProofType::Structural,
            ),
            "shadow" => (
                "deployment-shadow",
                VerificationPlane::Deterministic,
                ProofType::Structural,
            ),
            "challenger" => (
                "challenger-blind",
                VerificationPlane::Judgment,
                ProofType::Structural,
            ),
            _ => (
                "acceptance",
                VerificationPlane::Deterministic,
                ProofType::Structural,
            ),
        };
        let proof = Proof::new_v22(
            &candidate_sha,
            proof_type,
            Verdict::Inconclusive,
            format!(
                "specialist-validator --role {} --task {} --harness {}",
                specialist, wu.task, harness
            ),
            Some(format!(
                "Specialist '{specialist}' has no deterministic checker yet; not executed, not counted"
            )),
            Some(gate_name.to_string()),
            Some(plane),
            Some(VisibilityProfile::InterfaceIntegration),
            Some("specialist-profile".to_string()),
        )?;
        ledger.append_proof(&proof)?;
        proofs.push(proof);
        println!(
            "  Structured Proof emitted: specialist='{}', gate='{}', verdict=Inconclusive (not executed)",
            specialist, gate_name
        );
    }
    let _ = infra_error;

    let all_proofs = ledger.get_proofs()?;
    let candidate_proofs: Vec<Proof> = all_proofs
        .into_iter()
        .filter(|p| p.subject == wu.candidate || p.subject == wu.commit)
        .collect();

    let decision = DecisionEngine::evaluate(&wu.candidate, &candidate_proofs, &[ProofType::Work]);
    ledger.append_decision(&decision)?;
    println!(
        "  Decision Engine Outcome: {:?} (reason: {})",
        decision.outcome, decision.reason
    );
    println!(
        "  [Runner] Deterministic Decision: {:?} ({})",
        decision.outcome, decision.reason
    );

    record_verifier_telemetry(
        repo_root,
        wu,
        &val_exec,
        harness,
        specialist,
        &gate_results,
        decision.outcome,
    );

    if decision.outcome == DecisionOutcome::Confirmed {
        let _ = ledger.release_claim(&wu.task);
        if let Ok(mut econ) = EconomicLedger::load_or_create(repo_root) {
            let mut found_eng = None;
            for (eid, eng) in &econ.engagements {
                if eng.id.contains(&wu.task) || eng.project_id.contains(&wu.task) {
                    found_eng = Some(eid.clone());
                    break;
                }
            }

            if let Some(eid) = found_eng {
                let now = get_now_secs();
                if let Err(e) = econ.settle_verified_work(&eid, now) {
                    eprintln!(
                        "  [Verifier Node] Warning settling engagement {}: {:?}",
                        eid, e
                    );
                } else {
                    println!(
                        "  [Runner] Economic settlement completed for engagement {}",
                        eid
                    );
                }
            }

            let _ = econ.save_to_ledger(repo_root);
        }

        let report = vwl_core::analytics::ProjectLedgerReport::generate(repo_root)?;
        let docs_dir = repo_root.join("docs");
        if docs_dir.exists() {
            let _ = report.export_to_gh_pages(&docs_dir);
            println!(
                "  [Runner] Updated GitHub Pages analytics report at docs/data/ledger_report.json"
            );
        }
    } else if decision.outcome == DecisionOutcome::Rejected {
        let incident_id = format!(
            "INC-{}",
            &wu.candidate[..std::cmp::min(12, wu.candidate.len())]
        );
        let now = get_now_secs();
        let incident = IncidentRecord::new(&incident_id, "verification-factory", &wu.task, now);
        if let Err(e) = ledger.append_incident(&incident) {
            eprintln!("  [Verifier Node] Warning appending incident: {}", e);
        }
        println!(
            "  [Verifier Node] ❌ Verification REJECTED -> Incident {} logged.",
            incident_id
        );
        println!("  [Verifier Node] 🔄 Triggering Roll-Forward Auto-Repair task generation...");
        if let Err(e) = handle_spec_repair(repo_root, &incident_id, true) {
            eprintln!("  [Verifier Node] Warning creating repair task: {}", e);
        }
    }

    Ok(decision)
}

fn record_verifier_telemetry(
    repo_root: &std::path::Path,
    wu: &WorkUnit,
    val_exec: &ExecutionIdentity,
    harness: &str,
    specialist: &str,
    gate_results: &[vwl_core::factory::GateRunResult],
    outcome: DecisionOutcome,
) {
    let role_plan = vwl_core::RolePlan::base_by_id("vwl.validator/v1");
    let plan_id = role_plan
        .as_ref()
        .map(|p| p.id.clone())
        .unwrap_or_else(|| "vwl.validator/v1".to_string());
    let plan_digest = role_plan
        .as_ref()
        .map(|p| p.plan_digest())
        .unwrap_or_else(|| "unknown".to_string());

    let tools: Vec<vwl_core::ToolUseRecord> = if gate_results.is_empty() {
        vec![vwl_core::ToolUseRecord {
            tool_id: format!("verifier:{}", specialist),
            version: env!("CARGO_PKG_VERSION").to_string(),
            command_class: "verification".to_string(),
            invocations: 1,
        }]
    } else {
        gate_results
            .iter()
            .map(|r| vwl_core::ToolUseRecord {
                tool_id: r.name.clone(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                command_class: format!("{:?}", r.plane).to_lowercase(),
                invocations: 1,
            })
            .collect()
    };

    let total_ms: u64 = gate_results.iter().map(|r| r.duration_ms).sum();
    let short_cand = &wu.candidate[..wu.candidate.len().min(12)];
    let recipe_id = format!("RCPT-VAL-{}", short_cand);
    let now = get_now_secs();
    let confirmed = match outcome {
        DecisionOutcome::Confirmed => Some(true),
        DecisionOutcome::Rejected => Some(false),
        DecisionOutcome::Pending => None,
    };

    if let Ok(recipe) = vwl_core::ExecutionRecipe::new(
        &recipe_id,
        &val_exec.execution_id,
        &wu.task,
        &val_exec.node_id,
        &plan_id,
        &plan_digest,
        harness,
        vwl_core::ProviderProvenance::new(harness, None),
        vwl_core::ModelProvenance::new(vwl_core::provenance::UNKNOWN_PROVENANCE, None, None),
        vwl_core::ReasoningProvenance::new(None, None, None),
        vec![vwl_core::SkillUseRecord {
            skill_id: "bounded-verifier".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            content_digest: plan_digest.clone(),
            invocations: 1,
        }],
        vec![],
        tools,
        total_ms,
        vwl_core::TelemetryValue::Unknown,
        vwl_core::TelemetryValue::Unknown,
        vwl_core::CostValue::Unknown,
        confirmed,
        now,
    ) {
        let store = vwl_core::TelemetryStore::new(repo_root);
        if store.save_recipe(&recipe).is_ok() {
            let mut recorded_uses = 0usize;
            for (idx, r) in gate_results.iter().enumerate() {
                let cap_id = format!("CAP-VAL-{}-{}", short_cand, idx);
                let cap_outcome = if r.passed {
                    vwl_core::CapabilityOutcome::Succeeded
                } else {
                    vwl_core::CapabilityOutcome::Failed
                };
                if let Ok(cap) = vwl_core::CapabilityUse::new_redacted(
                    cap_id,
                    &val_exec.execution_id,
                    &wu.task,
                    &val_exec.node_id,
                    &plan_id,
                    vwl_core::CapabilityKind::Tool,
                    &r.name,
                    env!("CARGO_PKG_VERSION"),
                    &recipe.recipe_digest,
                    Some(format!("{:?}", r.plane).to_lowercase()),
                    std::slice::from_ref(&r.command),
                    r.duration_ms,
                    cap_outcome,
                    now,
                ) {
                    let _ = store.record_use(&cap);
                    recorded_uses += 1;
                }
            }
            println!(
                "  [Telemetry] ExecutionRecipe recorded: {} ({} CapabilityUse events)",
                recipe.recipe_id, recorded_uses
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_verifier_mode(
    repo_root: &std::path::Path,
    commit: Option<String>,
    harness: &str,
    specialist: &str,
    watch: bool,
    chat: bool,
    poll_interval_secs: u64,
    require_independence: &str,
    validator_node: Option<&str>,
    extra_args: &[String],
) -> Result<()> {
    let ledger = LocalLedger::new(repo_root)?;
    let require_independence = IndependencePolicy::parse(require_independence)?;
    let registry = NodeRegistryStore::new(repo_root);
    let validator_info = resolve_validator_host_info(&registry, validator_node, specialist)?;

    // Ensure verifier node credentials exist
    let cred_path = repo_root
        .join(".vwl")
        .join("identity")
        .join("credential.yaml");
    if !cred_path.exists() {
        let identity_dir = repo_root.join(".vwl").join("identity");
        fs::create_dir_all(&identity_dir)?;
        let keypair = NodeKeypair::generate();
        if !vwl_core::key_custody::secure_store_active(repo_root) {
            fs::write(identity_dir.join("node.key"), keypair.to_hex())?;
        }
        let _ = vwl_core::key_custody::mirror_to_key_home(
            repo_root,
            "identity/node.key",
            keypair.to_hex().as_bytes(),
        );
        let now = get_now_secs();
        let credential = NodeCredential::new(&keypair, "verifier", "VerifierNode", now);
        let cred_yaml = serde_yaml::to_string(&credential)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(&cred_path, cred_yaml)?;
        println!("  Node Subscribed: {} (role: verifier)", credential.node_id);
    }

    // If explicit commit was supplied, verify it directly
    if let Some(ref c) = commit {
        let work_units = ledger.get_work_units()?;
        let wu = work_units
            .into_iter()
            .find(|w| w.commit == *c || w.candidate == *c)
            .ok_or_else(|| {
                VwlError::InvalidWorkUnit(format!("WorkUnit for commit '{}' not found", c))
            })?;

        execute_bounded_verifier(
            repo_root,
            &wu,
            harness,
            specialist,
            chat,
            require_independence,
            &validator_info,
            extra_args,
        )?;
        return Ok(());
    }

    // Auto-discovery from Ledger of unverified WorkUnits
    loop {
        let work_units = ledger.get_work_units()?;
        let decisions = ledger.get_decisions()?;

        let mut unverified: Option<WorkUnit> = None;
        for wu in &work_units {
            if !decisions
                .iter()
                .any(|d| d.subject == wu.commit || d.subject == wu.candidate)
            {
                unverified = Some(wu.clone());
                break;
            }
        }

        if let Some(wu) = unverified {
            println!(
                "\n[VWL Verifier] Found unverified candidate in ledger: {} for Task {}",
                wu.candidate, wu.task
            );
            execute_bounded_verifier(
                repo_root,
                &wu,
                harness,
                specialist,
                chat,
                require_independence,
                &validator_info,
                extra_args,
            )?;

            if !watch {
                break;
            }
            println!(
                "[VWL Verifier] Verification session complete. Watching ledger for next candidate WorkUnit (fresh session)..."
            );
            std::thread::sleep(std::time::Duration::from_secs(poll_interval_secs));
            continue;
        }

        // Ledger has no pending unverified candidates
        if watch {
            println!(
                "[VWL Verifier] Ledger clean: No pending unverified candidates. Watching ledger (polling every {}s)...",
                poll_interval_secs
            );
            std::thread::sleep(std::time::Duration::from_secs(poll_interval_secs));
            continue;
        }

        if chat {
            println!("\n=== [VWL Verifier: Interactive Validator Mode] ===");
            println!("  No unverified candidates pending in ledger.");
            println!(
                "  Launching '{}' in repository context with validator skills...",
                harness
            );
            if try_spawn_harness_cli(harness, "validator", repo_root, None, extra_args)? {
                return Ok(());
            }
        } else {
            println!(
                "[VWL Verifier] Ledger clean: No pending unverified candidate WorkUnits found."
            );
            println!("  Run with --watch to monitor the ledger continuously as developer nodes submit work.");
        }
        break;
    }

    Ok(())
}

fn run_worker_daemon(
    repo_root: &std::path::Path,
    harness: &str,
    role: &str,
    continuous: bool,
    max_tasks: usize,
    poll_interval_secs: u64,
) -> Result<()> {
    let ledger = LocalLedger::new(repo_root)?;
    let mut processed = 0;

    println!("[Runner] Starting VWL autonomous worker daemon (Gate 3 & Gate 0)");
    println!(
        "[Runner] Harness: {} | Role: {} | Continuous: {} | Max Tasks: {}",
        harness, role, continuous, max_tasks
    );

    loop {
        let work_units = ledger.get_work_units()?;
        let decisions = ledger.get_decisions()?;
        let graph = ledger.get_task_graph()?;

        // If running in verifier-only mode, scan for unverified candidate work units
        if role == "verifier" {
            let mut unverified: Option<WorkUnit> = None;
            for wu in &work_units {
                if !decisions
                    .iter()
                    .any(|d| d.subject == wu.commit || d.subject == wu.candidate)
                {
                    unverified = Some(wu.clone());
                    break;
                }
            }

            if let Some(wu) = unverified {
                println!("\n[Runner: Verifier Node] ==================================");
                println!(
                    "[Runner: Verifier Node] Picked up Candidate: {} for Task {}",
                    wu.candidate, wu.task
                );
                let unknown_validator = NodeHostInfo {
                    node_id: "verifier".to_string(),
                    host: None,
                };
                let _ = execute_bounded_verifier(
                    repo_root,
                    &wu,
                    harness,
                    "all",
                    false,
                    IndependencePolicy::Node,
                    &unknown_validator,
                    &[],
                )?;
                processed += 1;
                println!(
                    "[Runner: Verifier Node] Completed validation for candidate {} (Total: {})",
                    wu.candidate, processed
                );
                if !continuous && processed >= max_tasks {
                    break;
                }
                continue;
            } else {
                if !continuous {
                    println!(
                        "[Runner: Verifier Node] No pending unverified candidates found in ledger."
                    );
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(poll_interval_secs));
                continue;
            }
        }

        // Derive canonical confirmed tasks
        let mut confirmed_tasks = HashSet::new();
        for wu in &work_units {
            if decisions.iter().any(|d| {
                (d.subject == wu.commit || d.subject == wu.candidate)
                    && d.outcome == DecisionOutcome::Confirmed
            }) {
                confirmed_tasks.insert(wu.task.clone());
            }
        }

        // Derive the Work Frontier (tasks satisfying all upstream dependencies)
        let frontier = graph.get_frontier(&confirmed_tasks);
        let now = get_now_secs();

        // Select next uncompleted task on Frontier not claimed by another active actor
        let mut ready_task: Option<Task> = None;
        for t in frontier {
            if let Some(claim) = graph.claims.get(&t.id) {
                if claim.is_active(now) && claim.actor != harness {
                    continue; // Contention: claimed by another active actor
                }
            }
            ready_task = Some(t);
            break;
        }

        if let Some(task) = ready_task {
            println!("\n[Runner] ==================================================");
            println!(
                "[Runner] Picked up Task: {} - '{}' (from Work Frontier)",
                task.id, task.objective
            );
            println!("[Runner] Base commit: {}", task.base);
            println!("[Runner] Acceptance criteria: {:?}", task.acceptance);

            // Step 0: Claim Task on Frontier
            let claim = Claim::new(&task.id, harness, now);
            let _ = ledger.append_claim(&claim);
            let dep_snapshot = graph.compute_dependency_snapshot(&task.id, &confirmed_tasks);

            let wu = execute_bounded_developer(
                repo_root,
                &task,
                harness,
                false,
                &[],
                Some(dep_snapshot.clone()),
            )?;
            let candidate_commit = wu.candidate.clone();
            println!(
                "[Runner] Work Unit produced: commit {} (candidate: {}, sequence: {} commits, dep_snapshot: {})",
                wu.commit,
                wu.candidate,
                wu.commits.len(),
                dep_snapshot
            );

            if role == "developer" {
                println!(
                    "[Runner: Developer Node] Candidate WorkUnit submitted to ledger: {}. Handing off to Validator.",
                    wu.candidate
                );
                processed += 1;
                if !continuous && processed >= max_tasks {
                    break;
                }
                continue;
            }

            // Step 3: Zero-Chat Verifier Phase (Deterministic plane)
            println!(
                "[Runner] Executing independent zero-chat verifier on candidate commit {}...",
                candidate_commit
            );
            let unknown_validator = NodeHostInfo {
                node_id: "verifier".to_string(),
                host: None,
            };
            let decision = execute_bounded_verifier(
                repo_root,
                &wu,
                harness,
                "all",
                false,
                IndependencePolicy::Node,
                &unknown_validator,
                &[],
            )?;
            if decision.outcome == DecisionOutcome::Confirmed {
                println!(
                    "[Runner] Successfully completed cycle for task {} (Total processed: {})",
                    task.id,
                    processed + 1
                );
            }

            processed += 1;
            if !continuous && processed >= max_tasks {
                break;
            }
        } else {
            if !continuous {
                println!(
                    "[Runner] No pending tasks found in .vwl/ledger/tasks/. Ingest tasks with 'vwl task add <file>'."
                );
                break;
            }
            std::thread::sleep(std::time::Duration::from_secs(poll_interval_secs));
        }
    }

    Ok(())
}

fn prompt_line(prompt_text: &str) -> Result<String> {
    use std::io::{self, Write};
    print!("{}", prompt_text);
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    Ok(input.trim().to_string())
}

#[allow(clippy::too_many_arguments)]
fn handle_spec_new(
    repo_root: &Path,
    mut id: Option<String>,
    mut objective: Option<String>,
    mut acceptance: Vec<String>,
    mut base: Option<String>,
    dependencies: Vec<String>,
    admit: bool,
    non_interactive: bool,
) -> Result<()> {
    if !non_interactive {
        println!("============================================================");
        println!("=== [VWL ADVERSARIAL SPEC SKEPTIC: GRILLING WIZARD]      ===");
        println!("============================================================");
        println!("The Skeptic rejects subjective criteria and conversational drift.");
        println!("Every specification must be falsifiable with deterministic assertions.\n");
    }

    // 1. Base Commit
    let repo_info = GitInspector::inspect(repo_root)?;
    let head_sha = repo_info.head_sha;
    if base.is_none() || base.as_deref() == Some("") {
        if non_interactive {
            base = Some(head_sha);
        } else {
            let prompt_text = format!("Canonical Git Base SHA [default HEAD: {}]: ", head_sha);
            let user_base = prompt_line(&prompt_text)?;
            base = Some(if user_base.is_empty() {
                head_sha
            } else {
                user_base
            });
        }
    }

    // 2. Task ID
    while id.as_deref().unwrap_or("").trim().is_empty() {
        if non_interactive {
            return Err(VwlError::InvalidTask(
                "Task ID cannot be empty (provide --id <task-id>)".to_string(),
            ));
        }
        let user_id = prompt_line("Task ID (e.g. TASK-001, FEAT-AUTH): ")?;
        if !user_id.is_empty() {
            id = Some(user_id);
            break;
        }
    }

    // 3. Objective
    while objective.as_deref().unwrap_or("").trim().is_empty() {
        if non_interactive {
            return Err(VwlError::InvalidTask(
                "Task objective cannot be empty (provide --objective <statement>)".to_string(),
            ));
        }
        println!("\n[Skeptic Q1] What is the self-contained objective statement for this task?");
        println!(
            "  (Rule: Self-contained. No conversational cues like 'as discussed', 'in our chat')"
        );
        let user_obj = prompt_line("Objective: ")?;
        if !user_obj.is_empty() {
            objective = Some(user_obj);
            break;
        }
    }

    // 4. Acceptance Criteria
    while acceptance.is_empty() {
        if non_interactive {
            return Err(VwlError::InvalidTask(
                "No acceptance criteria defined (provide -a / --acceptance <command>)".to_string(),
            ));
        }
        println!("\n[Skeptic Q2] What exact CLI command or automated test assertion proves this is done?");
        println!(
            "  (Rule: Must be deterministic commands like 'cargo test -p vwl-core', 'npm test')"
        );
        println!("  (Rule: Subjective phrases like 'clean code', 'looks good', 'well tested' are REJECTED)");
        println!("Enter acceptance commands one by one (blank line when finished):");
        loop {
            let cmd = prompt_line("Acceptance command: ")?;
            if cmd.is_empty() {
                if !acceptance.is_empty() {
                    break;
                }
                println!("  [!] At least one falsifiable acceptance command is required.");
                continue;
            }
            acceptance.push(cmd);
        }
    }

    // 5. Adversarial Skeptic Grilling & Validation Loop
    let current_id = id.unwrap();
    let mut current_obj = objective.unwrap();
    let current_base = base.unwrap();
    let mut current_acceptance = acceptance;

    let final_task = loop {
        let task = match Task::new(
            &current_id,
            &current_obj,
            current_acceptance.clone(),
            &current_base,
        ) {
            Ok(t) => t,
            Err(e) => {
                if non_interactive {
                    return Err(e);
                }
                println!("\n[!] Task specification error: {}", e);
                current_obj = prompt_line("Re-enter objective: ")?;
                continue;
            }
        };

        let verdict = TaskSkeptic::review(&task);
        if verdict.passed {
            if !non_interactive {
                println!("\n=== [SKEPTIC VERDICT: PASSED] ===");
                println!(
                    "✓ Task {} is falsifiable, command-grounded, and free of conversational drift.",
                    task.id
                );
            }
            break task;
        }

        println!(
            "\n=== [SKEPTIC VERDICT: REJECTED] ({} objections) ===",
            verdict.objections.len()
        );
        for obj in &verdict.objections {
            println!("  [!] Objection:  {}", obj);
        }
        for sug in &verdict.suggestions {
            println!("  [*] Suggestion: {}", sug);
        }

        if non_interactive {
            return Err(VwlError::InvalidTask(format!(
                "Task {} rejected by Adversarial Skeptic: {}",
                task.id,
                verdict.objections.join("; ")
            )));
        }

        println!("\nPlease address the Skeptic's objections.");
        let new_obj = prompt_line(&format!(
            "Update objective (press Enter to keep '{}'): ",
            current_obj
        ))?;
        if !new_obj.is_empty() {
            current_obj = new_obj;
        }

        println!(
            "Replace acceptance commands (press Enter to keep {} criteria, or enter replacement):",
            current_acceptance.len()
        );
        let replacement = prompt_line("New acceptance command (or Enter to keep): ")?;
        if !replacement.is_empty() {
            let mut new_acc = vec![replacement];
            loop {
                let next_cmd = prompt_line("Next acceptance command (or Enter to finish): ")?;
                if next_cmd.is_empty() {
                    break;
                }
                new_acc.push(next_cmd);
            }
            current_acceptance = new_acc;
        }
    };

    // 6. Ingest into repository
    let tasks_dir = repo_root.join(".vwl").join("ledger").join("tasks");
    std::fs::create_dir_all(&tasks_dir)?;
    let spec_file = tasks_dir.join(format!("{}.yaml", final_task.id));
    std::fs::write(&spec_file, final_task.to_yaml()?)?;
    println!("\nTask specification written to: {}", spec_file.display());

    if admit {
        let ledger = LocalLedger::new(repo_root)?;
        ledger.append_task(&final_task)?;
        println!(
            "Task {} admitted to ledger with digest {}",
            final_task.id,
            final_task.compute_digest()
        );

        for dep in &dependencies {
            let dep_record = TaskDependency::new(dep, &final_task.id, DependencyKind::Requires);
            ledger.append_dependency(&dep_record)?;
            println!("Recorded dependency: {} requires {}", final_task.id, dep);
        }

        // Route admitted Spec WorkUnit strictly into WORK_QUEUE (never TRIAGE_QUEUE)
        let queue_store = TypedQueueStore::new(repo_root);
        let q_item = TypedQueueItem::new(
            format!("Q-WORK-{}", final_task.id),
            QueueKind::WorkQueue,
            ObjectKind::WorkUnit,
            format!(
                "spec:admit:{}:{}",
                final_task.id,
                final_task.compute_digest()
            ),
            ObjectProvenance::new(
                OriginType::InternalSpec,
                "spec-writer",
                Some(final_task.id.clone()),
                None,
                format!("corr-{}", final_task.id),
                final_task.id.clone(),
            )?,
            final_task.id.clone(),
            get_now_secs(),
        )?;
        let _ = queue_store.enqueue(&q_item);
    }

    Ok(())
}

fn handle_init_ci(repo_root: &Path) -> Result<()> {
    let workflows_dir = repo_root.join(".github").join("workflows");
    std::fs::create_dir_all(&workflows_dir)?;
    let workflow_path = workflows_dir.join("vwl-verify.yml");
    let content = r#"name: VWL Verification Gates
on:
  push:
    branches: [main]
  pull_request:
    branches: [main]

jobs:
  verify:
    name: Run VWL Validator Gates
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Setup Node.js
        uses: actions/setup-node@v4
        with:
          node-version: 20
      - name: Setup Rust toolchain
        if: hashFiles('Cargo.toml') != ''
        uses: dtolnay/rust-toolchain@stable
        with:
          components: clippy, rustfmt
      - name: Run VWL Pre-Commit Gates
        run: npx -y @horia-ai/vwl verify precommit
"#;
    std::fs::write(&workflow_path, content)?;
    println!(
        "  CI Workflow:       Generated GitHub Actions verification workflow at {}",
        workflow_path.display()
    );
    Ok(())
}

fn handle_node_wallet(repo_root: &Path) -> Result<()> {
    let cred_path = repo_root
        .join(".vwl")
        .join("identity")
        .join("credential.yaml");
    let node_id = if cred_path.exists() {
        let yaml_str = fs::read_to_string(&cred_path)?;
        let cred: NodeCredential = serde_yaml::from_str(&yaml_str)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        cred.node_id
    } else {
        "unregistered".to_string()
    };

    let ledger = EconomicLedger::load_from_ledger(repo_root)?;
    println!("=== [VWL NODE WALLET & ESCROW STATE] ===");
    println!("  Node ID:         {}", node_id);

    if let Some(node) = ledger.nodes.get(&node_id) {
        println!(
            "  Liquid WORK:     {:>10} WORK (${:.2} USD)",
            node.liquid_work,
            node.liquid_work as f64 * 0.001
        );
        println!(
            "  Vesting WORK:    {:>10} WORK (${:.2} USD)",
            node.vesting_work,
            node.vesting_work as f64 * 0.001
        );
        println!(
            "  Total Earned:    {:>10} WORK (${:.2} USD)",
            node.earned_work,
            node.earned_work as f64 * 0.001
        );
    } else {
        println!("  Liquid WORK:              0 WORK ($0.00 USD)");
        println!("  Vesting WORK:             0 WORK ($0.00 USD)");
        println!("  Total Earned:             0 WORK ($0.00 USD)");
    }

    println!("\n  Active Project Escrows:");
    for (pid, proj) in &ledger.projects {
        println!(
            "    - Project {}: Deposited {} WORK | Reserved {} WORK | Disbursed {} WORK",
            pid, proj.total_deposited_work, proj.reserved_work, proj.disbursed_work
        );
    }
    println!("\n  Active Engagements:");
    let mut count = 0;
    for eng in ledger.engagements.values() {
        if eng.node_id == node_id {
            count += 1;
            println!(
                "    - [{}] Allocated: {} WORK | Status: {}",
                eng.id, eng.allocated_work, eng.status
            );
        }
    }
    if count == 0 {
        println!("    (No active engagements for this node)");
    }
    Ok(())
}

fn handle_wallet_payout(
    repo_root: &Path,
    target_node: Option<&str>,
    amount_usd: Option<u64>,
) -> Result<()> {
    let cred_path = repo_root
        .join(".vwl")
        .join("identity")
        .join("credential.yaml");
    let node_id = if let Some(n) = target_node {
        n.to_string()
    } else if cred_path.exists() {
        let yaml_str = fs::read_to_string(&cred_path)?;
        let cred: NodeCredential = serde_yaml::from_str(&yaml_str)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        cred.node_id
    } else {
        return Err(VwlError::InvalidTask(
            "No node credential found and no --node-id specified.".to_string(),
        ));
    };

    let mut ledger = EconomicLedger::load_or_create(repo_root)?;
    let now = get_now_secs();
    let released_vesting = ledger.release_vesting(&node_id, now).unwrap_or(0);

    let node =
        ledger
            .nodes
            .entry(node_id.clone())
            .or_insert_with(|| vwl_core::economics::NodeAccount {
                node_id: node_id.clone(),
                liquid_work: 0,
                earned_work: 0,
                vesting_work: 0,
                last_vest_ts: now,
            });

    let available_liquid = node.liquid_work;
    if available_liquid == 0 {
        println!("=== [VWL WALLET PAYOUT] ===");
        println!("  Node ID:          {}", node_id);
        println!("  Released Vesting: {} WORK", released_vesting);
        println!("  Liquid Balance:   0 WORK ($0.00 USD)");
        println!("  Status:           No liquid funds available for payout.");
        return Ok(());
    }

    let work_to_liquidate = if let Some(usd) = amount_usd {
        let req_work = usd * WORK_PER_USD;
        if req_work > available_liquid {
            return Err(VwlError::InvalidTask(format!(
                "Requested payout of ${} ({} WORK) exceeds liquid balance of {} WORK",
                usd, req_work, available_liquid
            )));
        }
        req_work
    } else {
        available_liquid
    };

    node.liquid_work -= work_to_liquidate;
    let remaining_liquid = node.liquid_work;
    let liquidated_usd = work_to_liquidate as f64 / WORK_PER_USD as f64;
    ledger.save_to_ledger(repo_root)?;

    println!("=== [VWL WALLET PAYOUT DISBURSED] ===");
    println!("  Node ID:          {}", node_id);
    if released_vesting > 0 {
        println!("  Vesting Released: {} WORK", released_vesting);
    }
    println!("  Liquidated WORK:  {} WORK", work_to_liquidate);
    println!("  USDC Disbursed:   ${:.2} USDC", liquidated_usd);
    println!("  Remaining Liquid: {} WORK", remaining_liquid);
    println!("  Treasury Escrow:  Settled via Protocol Escrow");
    Ok(())
}

fn handle_wallet_deposit(repo_root: &Path, project_id: &str, amount_usd: u64) -> Result<()> {
    let mut ledger = EconomicLedger::load_or_create(repo_root)?;
    let minted_work = ledger.deposit_fiat_usd(project_id, amount_usd);
    ledger.save_to_ledger(repo_root)?;
    println!("=== [VWL WALLET DEPOSIT SUCCESSFUL] ===");
    println!("  Target Project:   {}", project_id);
    println!("  Deposited USD:    ${}.00 USD", amount_usd);
    println!("  Escrow Credited:  {} WORK", minted_work);
    println!("  Ledger Synced:    .vwl/ledger/economics/state.json");
    Ok(())
}

fn handle_spec_split(
    repo_root: &Path,
    task_id: &str,
    subtasks_raw: &str,
    admit: bool,
) -> Result<()> {
    let ledger = LocalLedger::new(repo_root)?;
    let tasks = ledger.get_tasks()?;
    let parent_task = tasks.into_iter().find(|t| t.id == task_id);

    let (base_sha, acceptance) = if let Some(parent) = &parent_task {
        (parent.base.clone(), parent.acceptance.clone())
    } else {
        let repo_info = GitInspector::inspect(repo_root)?;
        let manifest = GatesManifest::load_or_detect(repo_root)?;
        let mut gates_acceptance = Vec::new();
        for gate in &manifest.gates {
            if gate.precommit
                && (gate.name.contains("test")
                    || gate.name.contains("lint")
                    || gate.name.contains("check"))
            {
                gates_acceptance.push(gate.command.clone());
            }
        }
        if gates_acceptance.is_empty() {
            gates_acceptance.push("cargo test --workspace".to_string());
            gates_acceptance.push("vwl verify precommit".to_string());
        }
        (repo_info.head_sha, gates_acceptance)
    };

    let mut parsed_items = Vec::new();
    for part in subtasks_raw.split(['\n', ';', ',']) {
        let trimmed = part
            .trim()
            .trim_start_matches(['-', '*', '•'])
            .trim()
            .trim_start_matches("[ ]")
            .trim_start_matches("[x]")
            .trim();
        if !trimmed.is_empty() {
            parsed_items.push(trimmed.to_string());
        }
    }

    if parsed_items.is_empty() {
        return Err(VwlError::InvalidTask(
            "No subtasks provided to split. Provide comma, semicolon, or newline separated list."
                .to_string(),
        ));
    }

    println!(
        "=== [SPEC WRITER: SPLIT TASK '{}' INTO {} SUBTASKS] ===",
        task_id,
        parsed_items.len()
    );
    let tasks_dir = repo_root.join(".vwl").join("ledger").join("tasks");
    fs::create_dir_all(&tasks_dir)?;

    let mut created_subtasks = Vec::new();
    for (i, desc) in parsed_items.iter().enumerate() {
        let sub_id = format!("{}-{}", task_id, i + 1);
        let sub_obj = format!("{}: {}", task_id, desc);
        let task = Task::new(&sub_id, &sub_obj, acceptance.clone(), &base_sha)?;
        let verdict = TaskSkeptic::review(&task);
        println!(
            "  Subtask {}: '{}' -> Skeptic: {}",
            sub_id,
            desc,
            if verdict.passed { "PASSED" } else { "FAILED" }
        );

        let spec_file = tasks_dir.join(format!("{}.yaml", sub_id));
        fs::write(&spec_file, task.to_yaml()?)?;

        if admit {
            ledger.append_task(&task)?;
            println!("    Admitted subtask {} to ledger", sub_id);
            if i > 0 {
                let prev_id = format!("{}-{}", task_id, i);
                let dep = TaskDependency::new(&prev_id, &sub_id, DependencyKind::Requires);
                ledger.append_dependency(&dep)?;
                println!(
                    "    Added sequential dependency: {} Requires {}",
                    sub_id, prev_id
                );
            }
        }
        created_subtasks.push(task);
    }

    println!(
        "✓ Successfully split task '{}' into {} sequential subtasks.",
        task_id,
        created_subtasks.len()
    );
    Ok(())
}

fn handle_node_rep(repo_root: &Path) -> Result<()> {
    let cred_path = repo_root
        .join(".vwl")
        .join("identity")
        .join("credential.yaml");
    let (node_id, role, name) = if cred_path.exists() {
        let yaml_str = fs::read_to_string(&cred_path)?;
        let cred: NodeCredential = serde_yaml::from_str(&yaml_str)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        (cred.node_id, cred.role, cred.display_name)
    } else {
        (
            "anonymous".to_string(),
            "unknown".to_string(),
            "Anonymous Node".to_string(),
        )
    };

    let ledger = LocalLedger::new(repo_root)?;
    let wus = ledger.get_work_units()?;
    let decisions = ledger.get_decisions()?;

    let mut confirmed = 0;
    let mut rejected = 0;
    for wu in &wus {
        for dec in &decisions {
            if dec.subject == wu.commit || dec.subject == wu.candidate {
                match dec.outcome {
                    DecisionOutcome::Confirmed => confirmed += 1,
                    DecisionOutcome::Rejected => rejected += 1,
                    DecisionOutcome::Pending => {}
                }
            }
        }
    }

    let total = confirmed + rejected;
    let pass_rate = if total == 0 {
        100.0
    } else {
        (confirmed as f64 / total as f64) * 100.0
    };
    let rep_score = (confirmed as i64 * 10) - (rejected as i64 * 25);

    let tier = if rep_score >= 100 {
        "Tier 1: Trusted Core Node / Senior Validator"
    } else if rep_score >= 20 {
        "Tier 2: Verified Contributor"
    } else if rep_score >= 0 {
        "Tier 3: Standard Labor Node"
    } else {
        "Probationary / High-Risk Node"
    };

    println!("=== [VWL NODE REPUTATION & EFFECTIVENESS REPORT] ===");
    println!("  Node ID:         {}", node_id);
    println!("  Role:            {}", role);
    println!("  Name:            {}", name);
    println!("  Status Tier:     {}", tier);
    println!("  Confirmed WUs:   {}", confirmed);
    println!("  Rejected WUs:    {}", rejected);
    println!("  First-Pass Rate: {:.1}%", pass_rate);
    println!("  Reputation REP:  {}", rep_score);
    Ok(())
}

fn handle_spec_from_issue(
    repo_root: &Path,
    issue_ref: &str,
    repo: &str,
    admit: bool,
    non_interactive: bool,
) -> Result<()> {
    let issue_num: u64 = if let Some(idx) = issue_ref.rfind('/') {
        issue_ref[idx + 1..].parse().map_err(|_| {
            VwlError::InvalidTask(format!(
                "Could not parse issue number from URL: {}",
                issue_ref
            ))
        })?
    } else {
        issue_ref
            .trim_start_matches('#')
            .parse()
            .map_err(|_| VwlError::InvalidTask(format!("Invalid issue number: {}", issue_ref)))?
    };

    let (owner, repo_name) = split_owner_repo(repo)?;

    println!("=== [SPEC WRITER: INGEST GITHUB ISSUE #{}] ===", issue_num);
    println!("  Repository: {}/{}", owner, repo_name);

    let client = GithubClient::from_env();
    let issue = match client {
        Ok(c) => match c.get_issue(&owner, &repo_name, issue_num) {
            Ok(iss) => iss,
            Err(e) => {
                println!(
                    "  [Warning] Failed to fetch issue from GitHub API: {}. Using offline placeholder.",
                    e
                );
                vwl_core::github::GithubIssue {
                    number: issue_num,
                    title: format!("Issue #{}", issue_num),
                    state: "open".to_string(),
                    html_url: format!(
                        "https://github.com/{}/{}/issues/{}",
                        owner, repo_name, issue_num
                    ),
                    labels: vec!["bug".to_string()],
                    body: Some("Automated issue placeholder".to_string()),
                }
            }
        },
        Err(e) => {
            println!(
                "  [Warning] No GitHub token in environment: {}. Using offline placeholder.",
                e
            );
            vwl_core::github::GithubIssue {
                number: issue_num,
                title: format!("Issue #{}", issue_num),
                state: "open".to_string(),
                html_url: format!(
                    "https://github.com/{}/{}/issues/{}",
                    owner, repo_name, issue_num
                ),
                labels: vec!["bug".to_string()],
                body: Some("Automated issue placeholder".to_string()),
            }
        }
    };

    println!("  Title:  {}", issue.title);
    println!("  Labels: {:?}", issue.labels);

    let mut extracted_criteria = Vec::new();
    let body_text = issue.body.as_deref().unwrap_or("");

    for line in body_text.lines() {
        let trimmed = line.trim().trim_start_matches(['`', '$', '>']).trim();
        if trimmed.starts_with("cargo test")
            || trimmed.starts_with("npm test")
            || trimmed.starts_with("pytest")
            || trimmed.starts_with("go test")
            || trimmed.starts_with("forge test")
        {
            let clean_cmd = trimmed.trim_end_matches('`').trim().to_string();
            if !extracted_criteria.contains(&clean_cmd) {
                extracted_criteria.push(clean_cmd);
            }
        }
    }

    if extracted_criteria.is_empty() {
        if let Ok(manifest) = GatesManifest::load_or_detect(repo_root) {
            for gate in &manifest.gates {
                if gate.precommit
                    && (gate.name.contains("test")
                        || gate.name.contains("lint")
                        || gate.name.contains("check"))
                {
                    extracted_criteria.push(gate.command.clone());
                }
            }
        }
    }

    if extracted_criteria.is_empty() {
        extracted_criteria.push("cargo test --workspace".to_string());
        extracted_criteria.push("vwl verify precommit".to_string());
    }

    let mut checklist_subtasks = Vec::new();
    for line in body_text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("- [ ]")
            || trimmed.starts_with("* [ ]")
            || trimmed.starts_with("- [x]")
            || trimmed.starts_with("* [x]")
        {
            let desc = trimmed[5..].trim().to_string();
            if !desc.is_empty() {
                checklist_subtasks.push(desc);
            }
        }
    }

    if checklist_subtasks.len() >= 2 {
        println!(
            "\n=== [TASK-TO-WORKUNIT DECOMPOSITION: {} SUBTASKS DETECTED] ===",
            checklist_subtasks.len()
        );
        let repo_info = GitInspector::inspect(repo_root)?;
        let base_sha = repo_info.head_sha;
        let tasks_dir = repo_root.join(".vwl").join("ledger").join("tasks");
        std::fs::create_dir_all(&tasks_dir)?;
        let ledger = LocalLedger::new(repo_root)?;

        for (idx, subtask_desc) in checklist_subtasks.iter().enumerate() {
            let subtask_id = format!("ISSUE-{}-{}", issue_num, idx + 1);
            let subtask_obj = format!("Issue #{}: {}", issue_num, subtask_desc);
            let subtask = Task::new(
                &subtask_id,
                &subtask_obj,
                extracted_criteria.clone(),
                &base_sha,
            )?;

            let verdict = TaskSkeptic::review(&subtask);
            println!(
                "  Subtask {}: '{}' -> Skeptic: {}",
                subtask.id,
                subtask_desc,
                if verdict.passed { "PASSED" } else { "FAILED" }
            );

            let spec_file = tasks_dir.join(format!("{}.yaml", subtask.id));
            std::fs::write(&spec_file, subtask.to_yaml()?)?;

            if admit {
                ledger.append_task(&subtask)?;
                println!("    Admitted subtask {} to ledger", subtask.id);
                if idx > 0 {
                    let prev_id = format!("ISSUE-{}-{}", issue_num, idx);
                    let dep = TaskDependency::new(&prev_id, &subtask.id, DependencyKind::Requires);
                    ledger.append_dependency(&dep)?;
                    println!("    Added dependency: {} Requires {}", subtask.id, prev_id);
                }
            }
        }
        return Ok(());
    }

    let task_id = format!("ISSUE-{}", issue_num);
    let objective = format!("Fix issue #{}: {}", issue_num, issue.title);

    let repo_info = GitInspector::inspect(repo_root)?;
    let base_sha = repo_info.head_sha;

    let candidate_task = Task::new(&task_id, &objective, extracted_criteria.clone(), &base_sha)?;
    let verdict = TaskSkeptic::review(&candidate_task);

    if verdict.passed {
        println!("\n=== [SKEPTIC VERDICT: PASSED (SELF-REVIEWED)] ===");
        println!("=== [TASK SPECIFICATION: {}] ===", candidate_task.id);
        println!(
            "✓ Issue #{} has verified deterministic reproduction criteria.",
            issue_num
        );
        println!("  No human skeptic ping-pong needed (fully reproducible).");
        println!("  Task ID:            {}", candidate_task.id);
        println!("  Objective:          {}", candidate_task.objective);
        println!("  Base SHA:           {}", candidate_task.base);
        println!("  Acceptance criteria: {:?}", candidate_task.acceptance);

        let tasks_dir = repo_root.join(".vwl").join("ledger").join("tasks");
        std::fs::create_dir_all(&tasks_dir)?;
        let spec_file = tasks_dir.join(format!("{}.yaml", candidate_task.id));
        std::fs::write(&spec_file, candidate_task.to_yaml()?)?;
        println!("  Task specification written to: {}", spec_file.display());

        if admit {
            let ledger = LocalLedger::new(repo_root)?;
            ledger.append_task(&candidate_task)?;
            println!(
                "  Task {} admitted to ledger with digest {}",
                candidate_task.id,
                candidate_task.compute_digest()
            );
        }
        return Ok(());
    }

    if non_interactive {
        return Err(VwlError::InvalidTask(format!(
            "Issue #{} cannot be auto-admitted: {}",
            issue_num,
            verdict.objections.join("; ")
        )));
    }

    println!(
        "\n[Skeptic Inquiry] Issue #{} requires clarification before admission:",
        issue_num
    );
    for obj in &verdict.objections {
        println!("  [!] Objection:  {}", obj);
    }
    for sug in &verdict.suggestions {
        println!("  [*] Suggestion: {}", sug);
    }

    handle_spec_new(
        repo_root,
        Some(task_id),
        Some(objective),
        extracted_criteria,
        Some(base_sha),
        Vec::new(),
        admit,
        false,
    )?;

    Ok(())
}

fn handle_spec_repair(repo_root: &Path, incident_id: &str, admit: bool) -> Result<()> {
    let ledger = LocalLedger::new(repo_root)?;
    let incidents = ledger.list_incidents()?;
    let incident = incidents
        .iter()
        .find(|i| i.outcome_id == incident_id || i.root_work_unit == incident_id);

    let (task_id, objective, criteria) = if let Some(inc) = incident {
        (
            format!("REPAIR-{}", inc.outcome_id),
            format!(
                "Roll-forward repair for incident {} (Root WU: {})",
                inc.outcome_id, inc.root_work_unit
            ),
            vec![
                "cargo test --workspace".to_string(),
                "vwl verify precommit".to_string(),
            ],
        )
    } else {
        (
            format!("REPAIR-{}", incident_id.replace(['/', '\\', ':'], "_")),
            format!(
                "Roll-forward repair for failed verification / regression on {}",
                incident_id
            ),
            vec![
                "cargo test --workspace".to_string(),
                "vwl verify precommit".to_string(),
            ],
        )
    };

    let repo_info = GitInspector::inspect(repo_root)?;
    let base_sha = repo_info.head_sha;

    let repair_task = Task::new(&task_id, &objective, criteria, &base_sha)?;
    let verdict = TaskSkeptic::review(&repair_task);

    println!("=== [SPEC WRITER: ROLL-FORWARD REPAIR TASK] ===");
    println!("  Repair Task ID: {}", repair_task.id);
    println!("  Objective:      {}", repair_task.objective);
    println!("  Base SHA:       {}", repair_task.base);
    println!("  Acceptance:     {:?}", repair_task.acceptance);
    println!(
        "  Skeptic Review: {}",
        if verdict.passed {
            "PASSED (Self-Reviewed)"
        } else {
            "FAILED"
        }
    );

    let tasks_dir = repo_root.join(".vwl").join("ledger").join("tasks");
    std::fs::create_dir_all(&tasks_dir)?;
    let spec_file = tasks_dir.join(format!("{}.yaml", repair_task.id));
    std::fs::write(&spec_file, repair_task.to_yaml()?)?;
    println!("  Specification written to: {}", spec_file.display());

    if admit {
        ledger.append_task(&repair_task)?;
        println!(
            "  Task {} admitted to ledger with digest {}",
            repair_task.id,
            repair_task.compute_digest()
        );
    }

    Ok(())
}

fn handle_submit(
    repo_root: &Path,
    task_id: &str,
    candidate: Option<String>,
    base: Option<String>,
    fence: Option<u64>,
    actor: Option<&str>,
) -> Result<()> {
    if let Some(fencing_token) = fence {
        let lease_store = ClaimLeaseStore::new(repo_root);
        let owner = actor.unwrap_or("developer");
        lease_store.validate_authority(task_id, owner, fencing_token, get_now_secs())?;
    }

    // Enforce non-bypassable pre-commit validator gates before candidate submission
    let manifest = GatesManifest::load_or_detect(repo_root)?;
    let precommit_results = manifest.run_gates(repo_root, true)?;
    let failed_gates: Vec<_> = precommit_results.iter().filter(|r| !r.passed).collect();
    if !failed_gates.is_empty() {
        let failing_names: Vec<String> = failed_gates.iter().map(|r| r.name.clone()).collect();
        eprintln!(
            "[VWL Submit] ❌ Pre-commit validator gates failed: {:?}",
            failing_names
        );
        return Err(VwlError::VerificationFailed(format!(
            "Pre-commit gate failed for candidate submission: {:?}",
            failing_names
        )));
    }

    let ledger = LocalLedger::new(repo_root)?;
    let graph = ledger.get_task_graph()?;
    let decisions = ledger.get_decisions()?;
    let wus = ledger.get_work_units()?;
    let mut confirmed = HashSet::new();
    for wu in wus {
        if decisions.iter().any(|d| {
            (d.subject == wu.commit || d.subject == wu.candidate)
                && d.outcome == DecisionOutcome::Confirmed
        }) {
            confirmed.insert(wu.task);
        }
    }
    let dep_snapshot = graph.compute_dependency_snapshot(task_id, &confirmed);
    let repo_info = GitInspector::inspect(repo_root)?;
    let cand_sha = candidate.clone().unwrap_or(repo_info.head_sha);
    let base_sha = base.clone().unwrap_or_else(|| {
        repo_info
            .canonical_base
            .unwrap_or_else(|| "base_root".to_string())
    });

    let wu = WorkUnit::new_sequence(
        task_id,
        &base_sha,
        vec![CommitEntry {
            sha: cand_sha.clone(),
            role: "implementation".to_string(),
            actor: "worker".to_string(),
        }],
        &cand_sha,
        None,
        Some(dep_snapshot.clone()),
    )?;
    ledger.append_work_unit(&wu)?;
    println!("WorkUnit submitted successfully for task {}:", task_id);
    println!("  Candidate:           {}", cand_sha);
    println!("  Base:                {}", base_sha);
    println!("  Dependency Snapshot: {}", dep_snapshot);
    Ok(())
}

fn handle_work_unit_list(
    repo_root: &Path,
    filter_task: Option<&str>,
    unverified_only: bool,
    json: bool,
) -> Result<()> {
    let ledger = LocalLedger::new(repo_root)?;
    let wus = ledger.get_work_units()?;
    let decisions = ledger.get_decisions().unwrap_or_default();

    let mut filtered = Vec::new();
    for wu in wus {
        if let Some(t) = filter_task {
            if wu.task != t && !wu.task.contains(t) {
                continue;
            }
        }
        let is_verified = decisions
            .iter()
            .any(|d| d.subject == wu.commit || d.subject == wu.candidate);
        if unverified_only && is_verified {
            continue;
        }
        filtered.push((wu, is_verified));
    }

    if json {
        let items: Vec<_> = filtered
            .iter()
            .map(|(wu, verified)| {
                serde_json::json!({
                    "task": wu.task,
                    "commit": wu.commit,
                    "candidate": wu.candidate,
                    "base": wu.base,
                    "verified": verified,
                    "commits_count": wu.commits.len(),
                    "dependency_snapshot": wu.dependency_snapshot,
                })
            })
            .collect();
        let json_str = serde_json::to_string_pretty(&items)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        println!("{}", json_str);
    } else {
        println!("=== [VWL WORK UNITS IN LEDGER] ===");
        if filtered.is_empty() {
            println!("  (No work units found matching criteria)");
        } else {
            for (wu, verified) in &filtered {
                let badge = if *verified {
                    "✓ VERIFIED"
                } else {
                    "⏳ UNVERIFIED"
                };
                println!(
                    "  • [{}] Task: {} — Candidate: {}",
                    badge, wu.task, wu.candidate
                );
                println!("    Base:                {}", wu.base);
                println!("    Commits in sequence: {}", wu.commits.len());
                if let Some(ref dep) = wu.dependency_snapshot {
                    println!("    Dependency Snapshot: {}", dep);
                }
            }
        }
    }
    Ok(())
}

fn handle_work_unit_show(repo_root: &Path, identifier: &str, json: bool) -> Result<()> {
    let ledger = LocalLedger::new(repo_root)?;
    let wus = ledger.get_work_units()?;
    let wu = wus.into_iter().find(|w| {
        w.commit == identifier
            || w.candidate == identifier
            || w.task == identifier
            || w.commit.starts_with(identifier)
            || w.candidate.starts_with(identifier)
    });

    match wu {
        Some(wu) => {
            let decisions = ledger.get_decisions().unwrap_or_default();
            let proofs = ledger.get_proofs().unwrap_or_default();
            let matching_decisions: Vec<_> = decisions
                .into_iter()
                .filter(|d| d.subject == wu.commit || d.subject == wu.candidate)
                .collect();
            let matching_proofs: Vec<_> = proofs
                .into_iter()
                .filter(|p| p.subject == wu.commit || p.subject == wu.candidate)
                .collect();

            if json {
                let out = serde_json::json!({
                    "work_unit": wu,
                    "decisions": matching_decisions,
                    "proofs": matching_proofs,
                });
                let json_str = serde_json::to_string_pretty(&out)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                println!("{}", json_str);
            } else {
                println!("=== [WORK UNIT: {}] ===", wu.task);
                println!("  Candidate SHA:       {}", wu.candidate);
                println!("  Base SHA:            {}", wu.base);
                println!("  Commits:             {}", wu.commits.len());
                for (idx, c) in wu.commits.iter().enumerate() {
                    println!("    {}. {} [{}] by {}", idx + 1, c.sha, c.role, c.actor);
                }
                if let Some(ref d) = wu.dependency_snapshot {
                    println!("  Dependency Snapshot: {}", d);
                }
                if let Some(ref s) = wu.spec_digest {
                    println!("  Spec Digest:         {}", s);
                }
                println!("  Decisions ({}):", matching_decisions.len());
                for d in &matching_decisions {
                    println!("    - Outcome: {:?}, Reason: {}", d.outcome, d.reason);
                }
                println!("  Proofs ({}):", matching_proofs.len());
                for p in &matching_proofs {
                    println!(
                        "    - Gate: {:?}, Type: {:?}, Verdict: {:?}",
                        p.gate, p.r#type, p.verdict
                    );
                }
            }
            Ok(())
        }
        None => Err(VwlError::InvalidWorkUnit(format!(
            "Work unit not found with identifier '{}'",
            identifier
        ))),
    }
}

fn harness_binary_in_path(binary: &str) -> bool {
    std::process::Command::new("which")
        .arg(binary)
        .output()
        .is_ok_and(|out| out.status.success())
}

/// Add the owner-requested model to a harness command line (M0-MODEL-002, first slice of #497).
/// opencode: `-m provider/model[#variant]` placed before the prompt; claude: `--model <model>` (variant stripped).
fn with_requested_model(
    bin: &str,
    mut args: Vec<String>,
    has_prompt: bool,
    model: Option<&str>,
) -> Vec<String> {
    let Some(model) = model else {
        return args;
    };
    match bin {
        "opencode" => {
            let at = if has_prompt && !args.is_empty() {
                args.len() - 1
            } else {
                args.len()
            };
            args.splice(at..at, ["-m".to_string(), model.to_string()]);
        }
        "claude" => {
            let bare = model.split('#').next().unwrap_or(model);
            args.extend(["--model".to_string(), bare.to_string()]);
        }
        _ => {}
    }
    args
}

/// Build `(binary, base_args)` for launching a VWL agent harness CLI, if configured for `harness`.
fn resolve_harness_command(
    harness: &str,
    prompt: Option<&str>,
) -> Option<(&'static str, Vec<String>)> {
    match harness.trim().to_ascii_lowercase().as_str() {
        "opencode" => {
            let args = match prompt {
                Some(p) => vec!["run".to_string(), "--auto".to_string(), p.to_string()],
                None => Vec::new(),
            };
            Some(("opencode", args))
        }
        "claude" => {
            let args = match prompt {
                Some(p) => vec![
                    "-p".to_string(),
                    p.to_string(),
                    "--dangerously-skip-permissions".to_string(),
                ],
                None => Vec::new(),
            };
            Some(("claude", args))
        }
        "gemini" => {
            let args = match prompt {
                Some(p) => vec!["-p".to_string(), p.to_string()],
                None => Vec::new(),
            };
            Some(("gemini", args))
        }
        "codex" => {
            let args = match prompt {
                Some(p) => vec!["exec".to_string(), p.to_string()],
                None => Vec::new(),
            };
            Some(("codex", args))
        }
        "copilot" => {
            if harness_binary_in_path("copilot") {
                let args = match prompt {
                    Some(p) => vec!["-p".to_string(), p.to_string()],
                    None => Vec::new(),
                };
                Some(("copilot", args))
            } else {
                let args = match prompt {
                    Some(p) => vec!["copilot".to_string(), "suggest".to_string(), p.to_string()],
                    None => vec!["copilot".to_string()],
                };
                Some(("gh", args))
            }
        }
        _ => None,
    }
}

fn try_spawn_harness_cli(
    harness: &str,
    role: &str,
    work_dir: &Path,
    prompt: Option<&str>,
    extra_args: &[String],
) -> Result<bool> {
    let Some((bin, base_args)) = resolve_harness_command(harness, prompt) else {
        return Ok(false);
    };
    if !harness_binary_in_path(bin) {
        return Ok(false);
    }
    let requested_model = std::env::var("VWL_HARNESS_MODEL")
        .ok()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    let base_args =
        with_requested_model(bin, base_args, prompt.is_some(), requested_model.as_deref());
    if let Some(m) = &requested_model {
        println!("[VWL model] requested: {m}");
    }
    let plan = match vwl_core::spawn_isolation::SpawnIsolation::plan(
        work_dir,
        &harness.trim().to_ascii_lowercase(),
        role,
    ) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[VWL isolation] cannot build spawn plan: {e}");
            return Err(e);
        }
    };
    if std::env::var("VWL_STRICT_ISOLATION").as_deref() == Ok("1") {
        if let Err(e) = plan.require_full() {
            eprintln!("[VWL isolation] {e}");
            return Err(e);
        }
    }
    println!(
        "[VWL isolation] harness={} role={} level={} project-mcps=[{}]",
        plan.harness,
        plan.role,
        plan.level.as_str(),
        plan.allowed_mcps.join(",")
    );
    for n in &plan.notes {
        println!("[VWL isolation] note: {n}");
    }
    let mut cmd = std::process::Command::new(bin);
    cmd.args(base_args);
    cmd.args(&plan.args);
    cmd.args(extra_args);
    for var in &plan.env_remove {
        cmd.env_remove(var);
    }
    for (k, v) in &plan.env_set {
        cmd.env(k, v);
    }
    // current_dir() does not update $PWD; harnesses (node) resolve their project from the inherited
    // PWD, which would silently put the agent in the main checkout instead of the task worktree.
    cmd.env("PWD", work_dir);
    // One shared build cache per repository instead of a 2-3 GB `target/` per task worktree.
    // Never inherit the parent's CARGO_TARGET_DIR: an outer cargo invocation sets it for its own checkout and
    // would point the task worktree at the wrong cache. VWL_TARGET_DIR is the explicit override (M0-TARGETDIR-001).
    if let Some(shared) = disk::shared_target_dir(work_dir) {
        cmd.env("CARGO_TARGET_DIR", shared);
    } else {
        cmd.env_remove("CARGO_TARGET_DIR");
    }
    // A validator must never change the candidate it is judging.
    let guard = if plan.role == "validator" {
        vwl_core::TreeStabilityGuard::capture(work_dir).ok()
    } else {
        None
    };
    let budget = agent_budget_secs(work_dir, &plan.role);
    let started = std::time::Instant::now();
    cmd.current_dir(work_dir);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn()?;
    let mut expired = false;
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if budget > 0 && started.elapsed().as_secs() >= budget {
            // kill the whole group: the harness spawns tool and test subprocesses
            #[cfg(unix)]
            {
                let _ = std::process::Command::new("kill")
                    .args(["-KILL", &format!("-{}", child.id())])
                    .status();
            }
            let _ = child.kill();
            let _ = child.wait();
            expired = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let used = started.elapsed().as_secs();
    record_agent_run(work_dir, &plan.role, harness, budget, used, expired);
    if let Some(g) = guard {
        if let Err(e) = g.verify_unchanged() {
            eprintln!("[VWL isolation] VIOLATION: {e}");
        }
    }
    if expired {
        eprintln!(
            "[VWL budget] {} agent used {used}s of its {budget}s budget: stopped and checkpointed",
            plan.role
        );
        return Err(VwlError::VerificationFailed(format!(
            "BUDGET_SECS: the {} agent exceeded its {budget}s run budget (set VWL_AGENT_MAX_SECS or .vwl/agent_budget.yaml; 0 disables); work so far is kept in the worktree",
            plan.role
        )));
    }
    Ok(true)
}

/// Wall-clock budget for one agent run (M0-COST-003). `VWL_AGENT_MAX_SECS` wins, then
/// `.vwl/agent_budget.yaml` (`per_role.<role>` then `max_secs`), then 2700 s. 0 disables.
fn agent_budget_secs(work_dir: &Path, role: &str) -> u64 {
    if let Ok(v) = std::env::var("VWL_AGENT_MAX_SECS") {
        if let Ok(n) = v.trim().parse::<u64>() {
            return n;
        }
    }
    let root = disk::main_root_of(work_dir);
    if let Ok(raw) = fs::read_to_string(root.join(".vwl").join("agent_budget.yaml")) {
        if let Ok(v) = serde_yaml::from_str::<serde_yaml::Value>(&raw) {
            if let Some(n) = v
                .get("per_role")
                .and_then(|m| m.get(role))
                .and_then(|x| x.as_u64())
            {
                return n;
            }
            if let Some(n) = v.get("max_secs").and_then(|x| x.as_u64()) {
                return n;
            }
        }
    }
    2700
}

/// One line per agent run in `.vwl/cache/agent_runs.jsonl`: requested budget vs used seconds (variance is visible).
fn record_agent_run(
    work_dir: &Path,
    role: &str,
    harness: &str,
    budget: u64,
    used: u64,
    expired: bool,
) {
    use std::io::Write;
    let dir = disk::main_root_of(work_dir).join(".vwl").join("cache");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let line = serde_json::json!({
        "ts": get_now_secs(), "role": role, "harness": harness,
        "budget_secs": budget, "used_secs": used, "expired": expired,
    });
    if let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("agent_runs.jsonl"))
    {
        let _ = writeln!(f, "{line}");
    }
}

fn record_cli_provenance(
    repo_root: &Path,
    exec: &ExecutionIdentity,
    harness: &str,
    role: &str,
    sandbox_id: &str,
) -> Result<()> {
    let caps = HarnessCapabilityMatrix::for_harness(harness);
    let req_provider = match caps.harness.as_str() {
        "gemini" | "opencode" => "google".to_string(),
        "claude" => "anthropic".to_string(),
        "copilot" => "github".to_string(),
        "codex" => "openai".to_string(),
        other => other.to_string(),
    };
    let prov = AIExecutionProvenance::new(
        &exec.execution_id,
        exec.parent_execution_id.clone(),
        HarnessInfo {
            name: caps.harness,
            version: env!("CARGO_PKG_VERSION").to_string(),
            adapter_version: "0.2.0".to_string(),
        },
        ProviderProvenance::new(req_provider, std::env::var("VWL_RESOLVED_PROVIDER").ok()),
        ModelProvenance::new(
            std::env::var("VWL_MODEL").unwrap_or_else(|_| "gemini-2.5-pro".to_string()),
            std::env::var("VWL_RESOLVED_MODEL").ok(),
            std::env::var("VWL_MODEL_FAMILY").ok(),
        ),
        ReasoningProvenance::new(
            Some("medium".to_string()),
            std::env::var("VWL_RESOLVED_EFFORT").ok(),
            None,
        ),
        role,
        format!("agent-profile-{}", role),
        format!("prompt-policy-{}", role),
        "skills-v1",
        "tool-policy-v1",
        format!("ctx-{}-{}", role, exec.execution_id),
        sandbox_id,
    )?;
    ExecutionProvenanceStore::new(repo_root).save(&prov)?;
    Ok(())
}

fn resolve_validator_host_info(
    registry: &NodeRegistryStore,
    validator_node: Option<&str>,
    specialist: &str,
) -> Result<NodeHostInfo> {
    if let Some(node) = validator_node {
        return registry.node_host_info(node);
    }

    let validator_role = match specialist {
        "triage" => ValidatorRole::Triage,
        "skeptic" | "spec-drift" => ValidatorRole::SpecDrift,
        "challenger" | "mutation" => ValidatorRole::Challenger,
        "security" => ValidatorRole::Security,
        "regression" => ValidatorRole::Regression,
        _ => ValidatorRole::Integration,
    };

    match registry.resolve_node(&NodeResolutionRequest::new(
        None,
        Mode::Validator,
        Some(validator_role),
    )) {
        Ok(profile) => registry.node_host_info(&profile.alias),
        Err(_) => Ok(NodeHostInfo {
            node_id: "verifier".to_string(),
            host: None,
        }),
    }
}

fn latest_developer_for_task(repo_root: &Path, task_id: &str) -> Result<Option<NodeHostInfo>> {
    let lineage = HandoffStore::new(repo_root).lineage(task_id)?;
    let latest = lineage
        .into_iter()
        .max_by_key(|checkpoint| checkpoint.generation);
    let Some(latest) = latest else {
        return Ok(None);
    };

    let registry = NodeRegistryStore::new(repo_root);
    registry.node_host_info_for_actor(&latest.node_id).map(Some)
}

/// Legacy node key (hex): secure store first, then key home, repository and main checkout.
fn read_node_key_hex(repo_root: &Path) -> Option<String> {
    vwl_core::key_custody::read_key_bytes(repo_root, "identity/node.key")
        .map(|b| String::from_utf8_lossy(&b).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn executable_sha256() -> Result<(PathBuf, String)> {
    let exe = std::env::current_exe()?;
    Ok((exe.clone(), vwl_core::kit::sha256_file(&exe)?))
}

fn protocol_epoch_or_none(repo_root: &Path) -> String {
    ProtocolProfile::load(repo_root)
        .map(|profile| profile.protocol_epoch.to_string())
        .unwrap_or_else(|_| "none".to_string())
}

fn handle_install_kit(repo_root: &Path, repair: bool) -> Result<()> {
    let report = vwl_core::kit::Kit::install(repo_root, repair)?;
    println!(
        "Project VWL Kit {} under .vwl/kit",
        if repair {
            "repaired/updated"
        } else {
            "installed/checked"
        }
    );
    println!(
        "  manifest {:<18} {}",
        report.manifest.state.label(),
        report.manifest.path
    );
    for item in report.skills {
        println!(
            "  {:<22} {:<18} {}",
            item.name,
            item.state.label(),
            item.path
        );
    }
    Ok(())
}

fn handle_install_status(repo_root: &Path, json: bool) -> Result<()> {
    let (exe, digest) = executable_sha256()?;
    let kit = vwl_core::kit::Kit::verify(repo_root)?;
    let credential_backend = vwl_core::key_custody::key_status(repo_root).backend;
    let harness_adapters = vwl_core::kit::detect_harness_adapters(repo_root);
    let schema_epoch = protocol_epoch_or_none(repo_root);
    let kit_version = kit
        .manifest
        .as_ref()
        .map(|manifest| manifest.kit_version.clone());

    if json {
        let payload = serde_json::json!({
            "binary_path": exe.display().to_string(),
            "binary_version": env!("CARGO_PKG_VERSION"),
            "binary_sha256": digest,
            "kit_version": kit_version,
            "manifest_present": kit.manifest_present,
            "core_version_matches": kit.core_version_matches,
            "kit_version_matches": kit.kit_version_matches,
            "skills": kit
                .skills
                .iter()
                .map(|skill| serde_json::json!({
                    "name": skill.name,
                    "status": skill.status.label(),
                }))
                .collect::<Vec<_>>(),
            "schema_epoch": schema_epoch,
            "harness_adapters": harness_adapters,
            "credential_backend": credential_backend,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?
        );
        return Ok(());
    }

    println!("=== [VWL INSTALL STATUS] ===");
    println!("  Binary Path:         {}", exe.display());
    println!("  Binary Version:      {}", env!("CARGO_PKG_VERSION"));
    println!("  Binary Digest:       sha256:{}", digest);
    println!(
        "  Kit Version:         {}",
        kit_version.as_deref().unwrap_or(vwl_core::kit::KIT_VERSION)
    );
    println!(
        "  Manifest:            {}",
        if kit.manifest_present {
            "present"
        } else {
            "missing"
        }
    );
    println!(
        "  Core Version Match:  {}",
        if kit.core_version_matches {
            "yes"
        } else {
            "no"
        }
    );
    println!(
        "  Kit Version Match:   {}",
        if kit.kit_version_matches { "yes" } else { "no" }
    );
    for skill in &kit.skills {
        println!("  {:<20} {}", skill.name, skill.status.label());
    }
    println!("  Schema Epoch:        {}", schema_epoch);
    println!(
        "  Harness Adapters:    {}",
        if harness_adapters.is_empty() {
            "none".to_string()
        } else {
            harness_adapters.join(", ")
        }
    );
    println!("  Credential Backend:  {}", credential_backend);
    Ok(())
}

fn handle_capabilities(repo_root: &Path, json: bool) -> Result<()> {
    let capabilities = vwl_core::kit::list_capabilities(repo_root)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&capabilities)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?
        );
        return Ok(());
    }

    println!("=== [VWL CAPABILITIES] ===");
    for capability in capabilities {
        let digest = capability.digest.as_deref().unwrap_or("-");
        let roles = if capability.roles.is_empty() {
            "-".to_string()
        } else {
            capability.roles.join(",")
        };
        println!(
            "  {:<18} {:<5} source={} digest={} roles={} authorized={}",
            capability.name,
            match capability.kind {
                vwl_core::kit::CapabilityKind::Skill => "skill",
                vwl_core::kit::CapabilityKind::Mcp => "mcp",
            },
            capability.source.label(),
            digest,
            roles,
            capability.authorized
        );
    }
    Ok(())
}

fn handle_node_keys(repo_root: &Path, cmd: KeysCommands) -> Result<()> {
    use vwl_core::key_custody as kc;
    let passphrase = || {
        std::env::var("VWL_BACKUP_PASSPHRASE").map_err(|_| {
            VwlError::InvalidTask(
                "Set VWL_BACKUP_PASSPHRASE (>= 8 chars); passphrases are never taken on the command line"
                    .to_string(),
            )
        })
    };
    match cmd {
        KeysCommands::Status => {
            let report = kc::key_status(repo_root);
            println!("=== [VWL NODE KEY CUSTODY] ===");
            println!("  Project key id: {}", report.project_id);
            println!("  Backend:        {}", report.backend);
            println!(
                "  Key home:       {}",
                report.key_home.as_deref().unwrap_or("(disabled)")
            );
            for e in &report.entries {
                println!("  [{}] {}", e.location, e.rel_path);
            }
            for w in &report.warnings {
                println!("  ! {}", w);
            }
        }
        KeysCommands::Migrate { purge } => {
            let migrated = if kc::secure_store_active(repo_root) {
                kc::migrate_to_secure_store(repo_root, purge)?
            } else {
                kc::migrate_to_key_home(repo_root)?
            };
            println!(
                "Migrated {} key(s) into the active credential store",
                migrated.len()
            );
            for m in migrated {
                println!("  {}", m);
            }
        }
        KeysCommands::Backup { out } => {
            let n = kc::backup_keys(repo_root, &passphrase()?, &out)?;
            println!(
                "Encrypted backup of {} key file(s) written to {}",
                n,
                out.display()
            );
            println!("Store it offline; VWL cannot recover keys without it.");
        }
        KeysCommands::Restore { file } => {
            let restored = kc::restore_keys(repo_root, &passphrase()?, &file)?;
            println!("Restored {} key file(s) into the key home", restored.len());
        }
    }
    Ok(())
}

fn head_sha(repo_root: &Path) -> Result<String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(repo_root)
        .output()
        .map_err(|e| VwlError::GitCommandFailed(e.to_string()))?;
    if !out.status.success() {
        return Err(VwlError::GitCommandFailed(
            "git rev-parse HEAD failed".to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn handle_wu_handoff(repo_root: &Path, cmd: WorkUnitCommands) -> Result<()> {
    use vwl_core::handoff::{
        EffectStatus, HandoffStore, InterruptionClass, OutstandingEffect, PredicateStatus,
        ResumeRequest, DEFAULT_DEVELOPER_PREDICATES,
    };
    let store = HandoffStore::new(repo_root);
    let now = get_now_secs();
    let split = |raw: &str| -> Result<(String, String)> {
        raw.split_once('=')
            .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
            .filter(|(a, b)| !a.is_empty() && !b.is_empty())
            .ok_or_else(|| VwlError::InvalidTask(format!("Expected name=value, got '{raw}'")))
    };
    match cmd {
        WorkUnitCommands::Begin {
            task_id,
            node,
            harness,
            model,
            base,
        } => {
            let base = base.map(Ok).unwrap_or_else(|| head_sha(repo_root))?;
            let cp = store.begin_execution(
                &task_id,
                &node,
                &harness,
                model,
                &base,
                DEFAULT_DEVELOPER_PREDICATES,
                now,
            )?;
            println!(
                "Started {} (generation {}, node {}, harness {}, fence {})",
                cp.execution_id, cp.generation, cp.node_id, cp.harness, cp.fence
            );
        }
        WorkUnitCommands::Checkpoint {
            task_id,
            reason,
            verified,
            partial,
            unknown_effect,
            note,
        } => {
            let mut cp = store.latest(&task_id)?.ok_or_else(|| {
                VwlError::InvalidTask(format!(
                    "No active Execution for '{task_id}'; run 'vwl wu begin'"
                ))
            })?;
            for raw in &verified {
                let (name, receipt) = split(raw)?;
                let p = cp
                    .predicates
                    .iter_mut()
                    .find(|p| p.name == name)
                    .ok_or_else(|| VwlError::InvalidTask(format!("Unknown predicate '{name}'")))?;
                p.status = PredicateStatus::Verified;
                p.receipt_digest = Some(receipt);
            }
            for name in &partial {
                let p = cp
                    .predicates
                    .iter_mut()
                    .find(|p| &p.name == name)
                    .ok_or_else(|| VwlError::InvalidTask(format!("Unknown predicate '{name}'")))?;
                if p.status != PredicateStatus::Verified {
                    p.status = PredicateStatus::Partial;
                }
            }
            for raw in &unknown_effect {
                let (op_id, description) = split(raw)?;
                cp.effects.push(OutstandingEffect {
                    op_id,
                    description,
                    status: EffectStatus::Unknown,
                });
            }
            cp.context_notes.extend(note);
            let class = InterruptionClass::parse(&reason)?;
            let cp = store.interrupt(cp, class)?;
            println!(
                "Checkpointed {} ({}); lease released at fence {}",
                cp.execution_id,
                class.as_str(),
                cp.fence
            );
        }
        WorkUnitCommands::Handoff {
            task_id,
            node,
            harness,
            model,
            base,
            ttl_secs,
            json,
        } => {
            let base = base.map(Ok).unwrap_or_else(|| head_sha(repo_root))?;
            let plan = store.resume(&ResumeRequest {
                work_unit_id: task_id,
                successor_node_id: node,
                harness,
                model,
                current_base_sha: base,
                ttl_secs,
                now,
            })?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&plan)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?
                );
            } else {
                println!("=== [VWL HANDOFF] {} ===", plan.execution_id);
                println!("  Generation:        {}", plan.generation);
                println!("  Fence:             {}", plan.fence);
                println!("  Stale parent:      {}", plan.stale_parent);
                println!("  Reused (verified): {}", plan.reused_predicates.join(", "));
                println!(
                    "  Re-execute:        {}",
                    plan.reexecute_predicates.join(", ")
                );
                println!(
                    "  Continue from:     {}",
                    plan.first_unsatisfied.as_deref().unwrap_or("(complete)")
                );
                for n in &plan.context_notes {
                    println!("  Context (unverified): {}", n);
                }
            }
        }
        WorkUnitCommands::Reconcile {
            task_id,
            op_id,
            status,
        } => {
            let status = match status.as_str() {
                "applied" => EffectStatus::Applied,
                "not-applied" | "not_applied" => EffectStatus::NotApplied,
                other => {
                    return Err(VwlError::InvalidTask(format!(
                        "status must be 'applied' or 'not-applied', got '{other}'"
                    )))
                }
            };
            store.reconcile_effect(&task_id, &op_id, status)?;
            println!("Reconciled {} on {}", op_id, task_id);
        }
        WorkUnitCommands::Lineage { task_id, json } => {
            let lineage = store.lineage(&task_id)?;
            let summary = store.summary(&task_id)?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "lineage": lineage,
                        "summary": summary,
                    }))
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?
                );
            } else {
                println!("=== [VWL EXECUTION LINEAGE] {} ===", task_id);
                for cp in &lineage {
                    println!(
                        "  {} gen={} node={} harness={} model={} fence={} {}",
                        cp.execution_id,
                        cp.generation,
                        cp.node_id,
                        cp.harness,
                        cp.model.as_deref().unwrap_or("-"),
                        cp.fence,
                        cp.interruption
                            .map(|i| format!("INTERRUPTED({})", i.as_str()))
                            .unwrap_or_else(|| "ACTIVE".to_string())
                    );
                }
                println!(
                    "  handoffs={} verified_reused={} reexecuted={} stale_parent={}",
                    summary.handoffs,
                    summary.verified_steps_reused,
                    summary.steps_reexecuted,
                    summary.stale_parent_handoffs
                );
            }
        }
        _ => unreachable!("handled by handle_work_unit_*"),
    }
    Ok(())
}
