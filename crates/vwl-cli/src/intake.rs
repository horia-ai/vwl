//! `vwl intake`: governed GitHub-issue intake and the Triage/Spec slot chain
//! (VWL wiki v7.7 sections 474, 484, 512-515; GitHub horia-ai/vwl#413).
//!
//! Thin CLI layer over [`vwl_core::intake::IntakeStore`]. This module performs
//! network access ONLY when `vwl intake issue` is called WITHOUT `--from-json`
//! (it shells out to `gh api repos/<project repo>/issues/<n>`); with
//! `--from-json <file>` a recorded fixture is read and no network is touched.
//! The acting Node is resolved from `--node`, then `$VWL_NODE`, then
//! `vwl node use` (`.vwl/active_node`), then `vwl whoami` registry rules.

use clap::Subcommand;
use std::path::{Path, PathBuf};
use std::process::Command;
use vwl_core::claim_lease::ClaimLeaseStore;
use vwl_core::error::{Result, VwlError};
use vwl_core::intake::{
    GithubIssueSnapshot, IntakeOutcome, IntakeSlotState, IntakeStage, IntakeStatus, IntakeStore,
    TriageRouting,
};
use vwl_core::taxonomy::NodeRegistryStore;
use vwl_core::ProjectRepo;

/// Documented in `vwl intake --help`: see the `vwl review` gap note.
pub const REVIEW_GAP_NOTE: &str = "\
vwl review gap: `vwl review <pr|branch|sha>` is NOT wired. `vwl validate` has no review-target \
path (it validates pending candidate WorkUnits by task id / candidate sha, not arbitrary PRs, \
branches or commits), and vwl-core ReviewTarget is not exposed on the CLI. This is a known gap; \
use `vwl validate` for candidate WorkUnits.";

/// `vwl intake` subcommands.
#[derive(Subcommand)]
pub enum IntakeCommands {
    /// Admit a GitHub issue into governed intake (prints Admitted / Duplicate / SkippedClosed / SkippedSelfProjection)
    Issue {
        /// GitHub issue number
        n: u64,
        /// Read a recorded GitHub REST JSON fixture instead of calling `gh api` (no network)
        #[arg(long, value_name = "FILE")]
        from_json: Option<PathBuf>,
        /// Wake id recorded on the intake for provenance
        #[arg(long, value_name = "ID")]
        wake_id: Option<String>,
    },
    /// Show intake stage and Triage/Spec slot state for an issue
    Status {
        /// GitHub issue number
        n: u64,
    },
    /// Triage slot chain for an admitted issue
    Triage {
        #[command(subcommand)]
        cmd: IntakeTriageCommands,
    },
    /// Spec slot chain for an admitted issue (claimable once Triage routed to spec)
    Spec {
        #[command(subcommand)]
        cmd: IntakeSpecCommands,
    },
}

/// `vwl intake triage ...`
#[derive(Subcommand)]
pub enum IntakeTriageCommands {
    /// Claim the Triage slot atomically as the acting Node
    Claim {
        /// GitHub issue number
        n: u64,
        /// Acting Node alias (default: `$VWL_NODE`, then `vwl whoami` resolution)
        #[arg(long)]
        node: Option<String>,
    },
    /// Submit Triage routing with fenced authority
    Submit {
        /// GitHub issue number
        n: u64,
        /// Routing decision (default: spec)
        #[arg(long, value_enum, default_value = "spec")]
        routing: TriageRoutingArg,
        /// Optional reason recorded with the routing
        #[arg(long)]
        reason: Option<String>,
        /// Fencing token from `claim` (default: the active claim held by this Node)
        #[arg(long)]
        fence: Option<u64>,
        /// Acting Node alias (default: `$VWL_NODE`, then `vwl whoami` resolution)
        #[arg(long)]
        node: Option<String>,
    },
}

/// `vwl intake spec ...`
#[derive(Subcommand)]
pub enum IntakeSpecCommands {
    /// Claim the Spec slot atomically as the acting Node (requires Triage routed to spec)
    Claim {
        /// GitHub issue number
        n: u64,
        /// Acting Node alias (default: `$VWL_NODE`, then `vwl whoami` resolution)
        #[arg(long)]
        node: Option<String>,
    },
    /// Submit produced task ids with fenced authority; links them to the issue
    Submit {
        /// GitHub issue number
        n: u64,
        /// Task id produced by the Spec slot; repeat for multiple tasks
        #[arg(long = "task", value_name = "ID")]
        tasks: Vec<String>,
        /// Fencing token from `claim` (default: the active claim held by this Node)
        #[arg(long)]
        fence: Option<u64>,
        /// Acting Node alias (default: `$VWL_NODE`, then `vwl whoami` resolution)
        #[arg(long)]
        node: Option<String>,
    },
}

/// `--routing` values for `vwl intake triage submit`.
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum TriageRoutingArg {
    /// Route to the Spec slot
    Spec,
    /// Route directly to a Developer (raw issue body is the contract; derived_by=developer)
    Direct,
    /// Needs a human decision
    Human,
    /// Not actionable
    NotActionable,
}

/// Dispatch `vwl intake`.
pub fn run(repo_root: &Path, cmd: IntakeCommands) -> Result<()> {
    match cmd {
        IntakeCommands::Issue {
            n,
            from_json,
            wake_id,
        } => issue(repo_root, n, from_json.as_deref(), wake_id.as_deref()),
        IntakeCommands::Status { n } => status(repo_root, n),
        IntakeCommands::Triage { cmd } => match cmd {
            IntakeTriageCommands::Claim { n, node } => triage_claim(repo_root, n, node.as_deref()),
            IntakeTriageCommands::Submit {
                n,
                routing,
                reason,
                fence,
                node,
            } => triage_submit(repo_root, n, routing, reason, fence, node.as_deref()),
        },
        IntakeCommands::Spec { cmd } => match cmd {
            IntakeSpecCommands::Claim { n, node } => spec_claim(repo_root, n, node.as_deref()),
            IntakeSpecCommands::Submit {
                n,
                tasks,
                fence,
                node,
            } => spec_submit(repo_root, n, tasks, fence, node.as_deref()),
        },
    }
}

// -------------------------------------------------------------------- intake

fn issue(repo_root: &Path, n: u64, from_json: Option<&Path>, wake_id: Option<&str>) -> Result<()> {
    let snapshot = match from_json {
        Some(path) => read_recorded_fixture(path)?,
        None => {
            let repo = project_repo_identity(repo_root)?;
            fetch_issue_via_gh(&repo, n)?
        }
    };

    let outcome = IntakeStore::admit_issue(repo_root, &snapshot, wake_id)?;
    match outcome {
        IntakeOutcome::Admitted { intake_id } => println!("Admitted {intake_id}"),
        IntakeOutcome::Duplicate { of } => println!("Duplicate {of}"),
        IntakeOutcome::SkippedClosed => println!("SkippedClosed"),
        IntakeOutcome::SkippedSelfProjection => println!("SkippedSelfProjection"),
    }
    Ok(())
}

/// Read a recorded GitHub REST issue JSON fixture. No network.
fn read_recorded_fixture(path: &Path) -> Result<GithubIssueSnapshot> {
    let raw = std::fs::read_to_string(path).map_err(|e| {
        VwlError::InvalidTask(format!(
            "could not read recorded issue fixture '{}': {e}",
            path.display()
        ))
    })?;
    let value: serde_json::Value = serde_json::from_str(&raw).map_err(|e| {
        VwlError::SerializationError(format!(
            "recorded issue fixture '{}' is not valid JSON: {e}",
            path.display()
        ))
    })?;
    GithubIssueSnapshot::from_json(&value)
}

/// Project repo identity, the same source `vwl project repo` prints.
fn project_repo_identity(repo_root: &Path) -> Result<String> {
    ProjectRepo::resolve(repo_root, None)
}

/// Fetch a live issue through `gh api repos/<project repo identity>/issues/<n>`.
fn fetch_issue_via_gh(repo: &str, n: u64) -> Result<GithubIssueSnapshot> {
    let endpoint = format!("repos/{repo}/issues/{n}");
    let output = Command::new("gh")
        .args(["api", &endpoint])
        .output()
        .map_err(|e| {
            VwlError::InvalidTask(format!(
                "could not run `gh api {endpoint}`: {e}. Install the GitHub CLI (`gh`) and \
                 authenticate, or use --from-json <file> with a recorded fixture."
            ))
        })?;
    if !output.status.success() {
        return Err(VwlError::InvalidTask(format!(
            "`gh api {endpoint}` failed: {}. Use --from-json <file> with a recorded fixture to \
             avoid network access.",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|e| {
        VwlError::SerializationError(format!("could not parse `gh api {endpoint}` output: {e}"))
    })?;
    GithubIssueSnapshot::from_json(&value)
}

// -------------------------------------------------------------------- status

fn status(repo_root: &Path, n: u64) -> Result<()> {
    let intake_id = IntakeStore::intake_id_for_issue(n);
    let status = IntakeStore::status(repo_root, &intake_id)?;
    print_status(&intake_id, &status);
    Ok(())
}

fn print_status(intake_id: &str, status: &IntakeStatus) {
    println!("intake {intake_id}");
    println!("stage: {}", stage_label(&status.stage));
    match &status.stage {
        IntakeStage::Triaged { routing } => println!("routing: {}", routing_label(routing)),
        IntakeStage::Specified { tasks } => {
            println!("tasks: {}", tasks.join(", "));
        }
        _ => {}
    }
    for slot in &status.slots {
        let state = match &slot.state {
            IntakeSlotState::Open => "open".to_string(),
            IntakeSlotState::Claimed { node } => format!("claimed by {node}"),
            IntakeSlotState::Submitted => "submitted".to_string(),
        };
        let mut line = format!("slot {} ({}): {}", slot.slot_id, slot.slot_kind, state);
        if let Some(fence) = slot.fence {
            line.push_str(&format!(" fence={fence}"));
        }
        println!("{line}");
    }
}

fn stage_label(stage: &IntakeStage) -> &'static str {
    match stage {
        IntakeStage::Admitted => "Admitted",
        IntakeStage::Triaging => "Triaging",
        IntakeStage::Triaged { .. } => "Triaged",
        IntakeStage::Specifying => "Specifying",
        IntakeStage::Specified { .. } => "Specified",
        IntakeStage::Closed => "Closed",
    }
}

fn routing_label(routing: &TriageRouting) -> &'static str {
    match routing {
        TriageRouting::Spec { .. } => "Spec",
        TriageRouting::DirectDeveloper { .. } => "DirectDeveloper",
        TriageRouting::NeedsHuman { .. } => "NeedsHuman",
        TriageRouting::NotActionable { .. } => "NotActionable",
    }
}

// -------------------------------------------------------------------- triage

fn triage_claim(repo_root: &Path, n: u64, node: Option<&str>) -> Result<()> {
    let intake_id = IntakeStore::intake_id_for_issue(n);
    let actor = acting_node(repo_root, node)?;
    let claim =
        IntakeStore::claim_triage(repo_root, &intake_id, &actor, None, crate::get_now_secs())?;
    println!(
        "Claimed slot {} for {} (fence {}). Submit with `vwl intake triage submit {n} --routing spec|direct|human|not-actionable`.",
        claim.slot_id, claim.node_id, claim.fence
    );
    Ok(())
}

fn triage_submit(
    repo_root: &Path,
    n: u64,
    routing: TriageRoutingArg,
    reason: Option<String>,
    fence: Option<u64>,
    node: Option<&str>,
) -> Result<()> {
    let intake_id = IntakeStore::intake_id_for_issue(n);
    let actor = acting_node(repo_root, node)?;
    let slot_id = IntakeStore::triage_slot(&intake_id);
    let reason = reason.unwrap_or_default();
    let routing = match routing {
        TriageRoutingArg::Spec => TriageRouting::Spec { reason },
        TriageRoutingArg::Direct => TriageRouting::DirectDeveloper { reason },
        TriageRoutingArg::Human => TriageRouting::NeedsHuman { why: reason },
        TriageRoutingArg::NotActionable => TriageRouting::NotActionable { reason },
    };
    let routing_name = routing_label(&routing).to_string();
    let fence = resolve_fence(repo_root, &slot_id, &actor, fence)?;
    IntakeStore::submit_triage(repo_root, &intake_id, &actor, fence, routing)?;
    println!("Submitted triage routing {routing_name} for {intake_id} as {actor} (fence {fence}).");
    Ok(())
}

// ---------------------------------------------------------------------- spec

fn spec_claim(repo_root: &Path, n: u64, node: Option<&str>) -> Result<()> {
    let intake_id = IntakeStore::intake_id_for_issue(n);
    let actor = acting_node(repo_root, node)?;
    let claim =
        IntakeStore::claim_spec(repo_root, &intake_id, &actor, None, crate::get_now_secs())?;
    println!(
        "Claimed slot {} for {} (fence {}). Submit with `vwl intake spec submit {n} --task <ID>`.",
        claim.slot_id, claim.node_id, claim.fence
    );
    Ok(())
}

fn spec_submit(
    repo_root: &Path,
    n: u64,
    tasks: Vec<String>,
    fence: Option<u64>,
    node: Option<&str>,
) -> Result<()> {
    let intake_id = IntakeStore::intake_id_for_issue(n);
    let actor = acting_node(repo_root, node)?;
    let slot_id = IntakeStore::spec_slot(&intake_id);
    let fence = resolve_fence(repo_root, &slot_id, &actor, fence)?;
    IntakeStore::submit_spec(repo_root, &intake_id, &actor, fence, tasks)?;
    println!("Submitted spec for {intake_id} as {actor} (fence {fence}).");
    Ok(())
}

// ------------------------------------------------------------------- acting

/// Resolve the acting Node. `--node`, then `$VWL_NODE`, then `vwl node use`
/// (`.vwl/active_node`), then `vwl whoami` registry rules; canonicalize alias
/// or id to the registered alias when possible.
fn acting_node(repo_root: &Path, explicit: Option<&str>) -> Result<String> {
    if let Some(wanted) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(canonical_node(repo_root, wanted));
    }
    // `vwl whoami` resolution: `$VWL_NODE`, `.vwl/active_node`, single registered Node
    if let Some(alias) = crate::loop_cmds::resolve_node_alias(repo_root, None) {
        return Ok(alias);
    }
    // Fall back to a raw, unregistered `$VWL_NODE` / persisted identity.
    if let Ok(v) = std::env::var("VWL_NODE") {
        let v = v.trim();
        if !v.is_empty() {
            return Ok(canonical_node(repo_root, v));
        }
    }
    if let Ok(v) = std::fs::read_to_string(repo_root.join(".vwl").join("active_node")) {
        let v = v.trim();
        if !v.is_empty() {
            return Ok(canonical_node(repo_root, v));
        }
    }
    Err(VwlError::InvalidTask(
        "No acting Node. Set VWL_NODE=<alias> (see `vwl whoami`), persist one with `vwl node \
         use <alias>`, register a Node with `vwl node init`, or pass --node <alias>."
            .to_string(),
    ))
}

fn canonical_node(repo_root: &Path, wanted: &str) -> String {
    NodeRegistryStore::new(repo_root)
        .list_nodes()
        .unwrap_or_default()
        .iter()
        .find(|n| n.alias == wanted || n.node_id == wanted)
        .map(|n| n.alias.clone())
        .unwrap_or_else(|| wanted.to_string())
}

// --------------------------------------------------------------------- fence

/// Resolve the fencing token to submit with. An explicit `--fence` is passed
/// through untouched so a stale fence surfaces `STALE_FENCE`. Otherwise use
/// the active lease's fencing token, requiring it to be held by `node`.
fn resolve_fence(
    repo_root: &Path,
    slot_id: &str,
    node: &str,
    explicit: Option<u64>,
) -> Result<u64> {
    if let Some(fence) = explicit {
        return Ok(fence);
    }
    let store = ClaimLeaseStore::new(repo_root);
    match store.get_lease(slot_id)? {
        None => Err(VwlError::LedgerError(format!(
            "CLAIM_MISSING: No active ClaimLease exists for slot '{slot_id}'. Claim it first, \
             then submit with the printed fence."
        ))),
        Some(lease) if lease.released => Err(VwlError::LedgerError(format!(
            "STALE_FENCE: ClaimLease for slot '{slot_id}' at fence {} was already released",
            lease.fencing_token
        ))),
        Some(lease) if lease.owner_node_id != node => Err(VwlError::LedgerError(format!(
            "CLAIM_CONFLICT: slot '{slot_id}' is held by '{}', not '{node}'",
            lease.owner_node_id
        ))),
        Some(lease) => Ok(lease.fencing_token),
    }
}
