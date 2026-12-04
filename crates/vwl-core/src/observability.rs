use crate::canonicalizer::CanonicalizerStore;
use crate::decision::{Decision, DecisionOutcome};
use crate::error::{Result, VwlError};
use crate::git::GitInspector;
use crate::ledger::LocalLedger;
use crate::proof::Verdict;
use crate::provenance::ExecutionProvenanceStore;
use crate::regression::{RegressionAttributionProof, RegressionStore};
use crate::role_plan::RoleWorkLedgerStore;
use crate::taxonomy::NodeRegistryStore;
use crate::telemetry::{contains_raw_secret, TelemetryStore};
use crate::work_unit::WorkUnit;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

/// Customer-controlled access roles decoupled from VWL vendor support (Section 257).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CustomerRole {
    OrgOwner,
    OrgAdmin,
    ProjectAdmin,
    ProjectAuditor,
    NodeOperator,
    Node,
    VendorSupport,
}

impl CustomerRole {
    pub fn parse(raw: &str) -> Result<Self> {
        let norm = raw.trim().to_ascii_lowercase().replace('-', "_");
        match norm.as_str() {
            "org_owner" | "orgowner" => Ok(Self::OrgOwner),
            "org_admin" | "orgadmin" => Ok(Self::OrgAdmin),
            "project_admin" | "projectadmin" | "admin" => Ok(Self::ProjectAdmin),
            "project_auditor" | "projectauditor" | "auditor" => Ok(Self::ProjectAuditor),
            "node_operator" | "nodeoperator" => Ok(Self::NodeOperator),
            "node" => Ok(Self::Node),
            "vendor_support" | "vendorsupport" | "support" => Ok(Self::VendorSupport),
            _ => Err(VwlError::InvalidTask(format!(
                "Unknown CustomerRole '{}' (expected org-owner|org-admin|project-admin|project-auditor|node-operator|node|vendor-support)",
                raw
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CustomerCapability {
    ProjectLedgerRead,
    ProjectLedgerAudit,
    NodeLedgerOwnRead,
    SupportExport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomerPrincipal {
    pub actor_id: String,
    pub role: CustomerRole,
    #[serde(default)]
    pub assigned_node_ids: Vec<String>,
}

impl CustomerPrincipal {
    pub fn capabilities(&self) -> Vec<CustomerCapability> {
        match self.role {
            CustomerRole::OrgOwner | CustomerRole::OrgAdmin | CustomerRole::ProjectAdmin => vec![
                CustomerCapability::ProjectLedgerRead,
                CustomerCapability::ProjectLedgerAudit,
                CustomerCapability::SupportExport,
            ],
            CustomerRole::ProjectAuditor => vec![
                CustomerCapability::ProjectLedgerRead,
                CustomerCapability::ProjectLedgerAudit,
            ],
            CustomerRole::NodeOperator | CustomerRole::Node => {
                vec![CustomerCapability::NodeLedgerOwnRead]
            }
            // Section 257.1 & 259: Vendor support has zero standing ledger or export authority
            CustomerRole::VendorSupport => Vec::new(),
        }
    }

    pub fn has_capability(&self, cap: CustomerCapability) -> bool {
        self.capabilities().contains(&cap)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LedgerTarget {
    Overview,
    WorkUnit(String),
    Execution(String),
    Issue(String),
    Commit(String),
    Regression(String),
    Project,
    Timeline,
    Tree,
    Audit,
}

impl LedgerTarget {
    pub fn label(&self) -> String {
        match self {
            Self::Overview => "overview".to_string(),
            Self::WorkUnit(id) => format!("wu:{}", id),
            Self::Execution(id) => format!("ex:{}", id),
            Self::Issue(id) => format!("issue:{}", id),
            Self::Commit(sha) => format!("commit:{}", sha),
            Self::Regression(id) => format!("regression:{}", id),
            Self::Project => "project".to_string(),
            Self::Timeline => "timeline".to_string(),
            Self::Tree => "tree".to_string(),
            Self::Audit => "audit".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceStage {
    pub stage: String,
    pub object_id: String,
    pub status: String,
    pub detail: String,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkUnitView {
    pub work_unit_id: String,
    pub objective: String,
    pub base_commit: String,
    pub candidate_commit: String,
    pub decision_outcome: String,
    pub decision_reason: String,
    pub assigned_node_ids: Vec<String>,
    pub execution_ids: Vec<String>,
    pub passing_proofs: usize,
    pub failing_proofs: usize,
    pub active_role_ledgers: Vec<String>,
    pub archived_role_ledgers: Vec<String>,
    pub causal_trace: Vec<TraceStage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionView {
    pub execution_id: String,
    pub node_id: String,
    pub mode: String,
    pub agent: String,
    pub model: String,
    pub candidate_sha: String,
    pub task_id: String,
    pub verdict: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhyExplanation {
    pub commit_sha: String,
    pub parent_commit: String,
    pub work_units: Vec<WorkUnitView>,
    pub decisions: Vec<String>,
    pub proof_summaries: Vec<String>,
    pub regressions: Vec<String>,
    pub causal_trace: Vec<TraceStage>,
    pub summary: String,
    /// Adaptive assurance (M0-ADAPT-001; spec §598.1/§598.2; E3): per-work-unit
    /// `vwl why` rendering showing assurance class, deterministic floor, inherited
    /// obligations, and explicit additional work/evidence. Never authority.
    #[serde(default)]
    pub assurance: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditSummary {
    pub total_tasks: usize,
    pub total_work_units: usize,
    pub confirmed_decisions: usize,
    pub rejected_decisions: usize,
    pub proof_count: usize,
    pub execution_count: usize,
    pub active_role_ledgers: usize,
    pub archived_role_ledgers: usize,
    pub causal_links: usize,
    pub runtime_segments: usize,
    pub telemetry_recipes: usize,
    pub telemetry_capability_uses: usize,
}

/// Supported readable Customer Ledger View shared deterministically with CLI & Repo Pages (Section 258/310).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomerLedgerProjection {
    pub schema_epoch: u32,
    pub target: String,
    pub viewer_actor: String,
    pub viewer_role: CustomerRole,
    pub repo_name: String,
    pub canonical_head: String,
    pub work_units: Vec<WorkUnitView>,
    pub executions: Vec<ExecutionView>,
    pub regressions: Vec<RegressionAttributionProof>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<WhyExplanation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_summary: Option<AuditSummary>,
    pub redactions_applied: Vec<String>,
    pub parity_digest: String,
}

pub struct LedgerProjector;

impl LedgerProjector {
    fn collect_work_units(repo_root: &Path) -> Result<Vec<WorkUnit>> {
        let dir = repo_root.join(".vwl").join("ledger").join("work_units");
        let mut out = Vec::new();
        if dir.exists() {
            for entry in fs::read_dir(dir)? {
                let p = entry?.path();
                if p.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(p)?;
                    out.push(WorkUnit::from_yaml(&raw)?);
                }
            }
        }
        out.sort_by(|a, b| a.task.cmp(&b.task).then(a.commit.cmp(&b.commit)));
        Ok(out)
    }

    pub fn project(
        repo_root: &Path,
        principal: &CustomerPrincipal,
        target: &LedgerTarget,
    ) -> Result<CustomerLedgerProjection> {
        let can_read_project = principal.has_capability(CustomerCapability::ProjectLedgerRead);
        let can_audit_project = principal.has_capability(CustomerCapability::ProjectLedgerAudit);
        let can_read_own = principal.has_capability(CustomerCapability::NodeLedgerOwnRead);

        if !can_read_project && !can_read_own {
            return Err(VwlError::VerificationFailed(format!(
                "AUTHORIZATION_DENIED: role {:?} ({}) has zero standing ledger projection authority",
                principal.role, principal.actor_id
            )));
        }
        if matches!(target, LedgerTarget::Audit) && !can_audit_project {
            return Err(VwlError::VerificationFailed(format!(
                "AUTHORIZATION_DENIED: role {:?} lacks ProjectLedgerAudit capability",
                principal.role
            )));
        }

        let ledger = LocalLedger::new(repo_root)?;
        let repo_info = GitInspector::inspect(repo_root)?;
        let tasks = ledger.get_tasks()?;
        let raw_wus = Self::collect_work_units(repo_root)?;
        let proofs = ledger.get_proofs()?;
        let decisions = ledger.get_decisions()?;
        let executions = NodeRegistryStore::new(repo_root).list_executions()?;
        let rw_store = RoleWorkLedgerStore::new(repo_root);
        let active_rw = rw_store.list_active()?;
        let archived_rw = rw_store.list_archived()?;
        let regressions = RegressionStore::new(repo_root).list()?;
        let causal_links = CanonicalizerStore::new(repo_root).list_causal_links()?;
        let runtime_segments_dir = repo_root
            .join(".vwl")
            .join("runtime_ledger")
            .join("segments");
        let runtime_segments = if runtime_segments_dir.exists() {
            fs::read_dir(runtime_segments_dir)?
                .filter_map(|e| e.ok())
                .count()
        } else {
            0
        };
        let telem_store = TelemetryStore::new(repo_root);
        let telem_recipes = telem_store.list_recipes()?.len();
        let telem_uses = telem_store.list_uses()?.len();
        let prov_list = ExecutionProvenanceStore::new(repo_root).list()?;
        let prov_map: HashMap<_, _> = prov_list
            .iter()
            .map(|p| (p.execution_id.as_str(), p))
            .collect();

        let dec_map: HashMap<&str, &Decision> =
            decisions.iter().map(|d| (d.subject.as_str(), d)).collect();
        let task_map: HashMap<&str, _> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();

        // Group tasks & work units deterministically
        let mut all_wu_ids: BTreeSet<String> = tasks.iter().map(|t| t.id.clone()).collect();
        for wu in &raw_wus {
            all_wu_ids.insert(wu.task.clone());
        }

        let mut wu_views = Vec::new();
        for wu_id in all_wu_ids {
            let matching_wus: Vec<&WorkUnit> = raw_wus.iter().filter(|w| w.task == wu_id).collect();
            // A task can have several candidate WorkUnits (e.g. a rejected attempt and its fix) and
            // they are stored sorted by commit sha, so "last" is arbitrary. Pick deterministically:
            // the one the caller asked about, else Confirmed > Pending > Rejected, else the last.
            let wanted = match target {
                LedgerTarget::Commit(sha) => matching_wus
                    .iter()
                    .copied()
                    .find(|w| w.candidate.starts_with(sha) || w.commit.starts_with(sha)),
                _ => None,
            };
            let rank = |w: &&WorkUnit| {
                let subject = if w.candidate.is_empty() {
                    w.commit.as_str()
                } else {
                    w.candidate.as_str()
                };
                match dec_map.get(subject).map(|d| d.outcome) {
                    Some(DecisionOutcome::Confirmed) => 2,
                    Some(DecisionOutcome::Pending) | None => 1,
                    Some(DecisionOutcome::Rejected) => 0,
                }
            };
            let latest_wu = wanted.or_else(|| {
                matching_wus
                    .iter()
                    .enumerate()
                    .max_by_key(|(i, w)| (rank(w), *i))
                    .map(|(_, w)| *w)
            });
            let cand_sha = latest_wu
                .map(|w| {
                    if !w.candidate.is_empty() {
                        w.candidate.clone()
                    } else {
                        w.commit.clone()
                    }
                })
                .unwrap_or_default();
            let base_sha = latest_wu
                .map(|w| w.base.clone())
                .or_else(|| task_map.get(wu_id.as_str()).map(|t| t.base.clone()))
                .unwrap_or_default();
            let objective = task_map
                .get(wu_id.as_str())
                .map(|t| t.objective.clone())
                .unwrap_or_default();

            let dec = dec_map.get(cand_sha.as_str()).copied();
            let decision_outcome = match dec.map(|d| d.outcome) {
                Some(DecisionOutcome::Confirmed) => "CONFIRMED".to_string(),
                Some(DecisionOutcome::Rejected) => "REJECTED".to_string(),
                Some(DecisionOutcome::Pending) | None => "PENDING".to_string(),
            };
            let decision_reason = dec
                .map(|d| d.reason.clone())
                .unwrap_or_else(|| "Awaiting verification".to_string());

            let wu_proofs: Vec<_> = proofs.iter().filter(|p| p.subject == cand_sha).collect();
            let passing_proofs = wu_proofs
                .iter()
                .filter(|p| p.verdict == Verdict::Pass)
                .count();
            let failing_proofs = wu_proofs
                .iter()
                .filter(|p| p.verdict == Verdict::Fail)
                .count();

            let wu_active_rw: Vec<String> = active_rw
                .iter()
                .filter(|l| l.work_unit_id == wu_id)
                .map(|l| l.ledger_id.clone())
                .collect();
            let wu_archived_rw: Vec<String> = archived_rw
                .iter()
                .filter(|l| l.work_unit_id == wu_id)
                .map(|l| l.ledger_id.clone())
                .collect();

            let wu_execs: Vec<_> = executions
                .iter()
                .filter(|e| {
                    let from_commit = latest_wu
                        .map(|w| w.commits.iter().any(|c| c.actor == e.node_id))
                        .unwrap_or(false);
                    let from_rw = active_rw
                        .iter()
                        .chain(archived_rw.iter())
                        .any(|l| l.work_unit_id == wu_id && l.execution_id == e.execution_id);
                    from_commit || from_rw
                })
                .collect();

            let mut assigned_node_ids: Vec<String> = latest_wu
                .map(|w| w.commits.iter().map(|c| c.actor.clone()).collect())
                .unwrap_or_default();
            for ex in &wu_execs {
                if !assigned_node_ids.contains(&ex.node_id) {
                    assigned_node_ids.push(ex.node_id.clone());
                }
            }

            if !can_read_project
                && !assigned_node_ids
                    .iter()
                    .any(|n| principal.assigned_node_ids.contains(n) || n == &principal.actor_id)
            {
                continue;
            }

            let execution_ids: Vec<String> = wu_execs
                .iter()
                .map(|e| e.execution_id.clone())
                .chain(
                    active_rw
                        .iter()
                        .chain(archived_rw.iter())
                        .filter(|l| l.work_unit_id == wu_id)
                        .map(|l| l.execution_id.clone()),
                )
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();

            let causal_trace = vec![
                TraceStage {
                    stage: "Spec".into(),
                    object_id: wu_id.clone(),
                    status: "ADMITTED".into(),
                    detail: objective.clone(),
                    digest: task_map
                        .get(wu_id.as_str())
                        .map(|t| t.compute_digest())
                        .unwrap_or_default(),
                },
                TraceStage {
                    stage: "WorkUnit".into(),
                    object_id: cand_sha.clone(),
                    status: if cand_sha.is_empty() {
                        "UNSUBMITTED"
                    } else {
                        "SUBMITTED"
                    }
                    .into(),
                    detail: format!("base={}", base_sha),
                    digest: cand_sha.clone(),
                },
                TraceStage {
                    stage: "Validators".into(),
                    object_id: format!("proofs:{}", wu_proofs.len()),
                    status: format!("pass={},fail={}", passing_proofs, failing_proofs),
                    detail: format!(
                        "active_rw={},archived_rw={}",
                        wu_active_rw.len(),
                        wu_archived_rw.len()
                    ),
                    digest: String::new(),
                },
                TraceStage {
                    stage: "Decision".into(),
                    object_id: cand_sha.clone(),
                    status: decision_outcome.clone(),
                    detail: decision_reason.clone(),
                    digest: cand_sha.clone(),
                },
            ];

            wu_views.push(WorkUnitView {
                work_unit_id: wu_id,
                objective,
                base_commit: base_sha,
                candidate_commit: cand_sha,
                decision_outcome,
                decision_reason,
                assigned_node_ids,
                execution_ids,
                passing_proofs,
                failing_proofs,
                active_role_ledgers: wu_active_rw,
                archived_role_ledgers: wu_archived_rw,
                causal_trace,
            });
        }

        // Filter WorkUnits by LedgerTarget
        let filtered_wus: Vec<WorkUnitView> = match target {
            LedgerTarget::WorkUnit(id) => wu_views
                .into_iter()
                .filter(|w| w.work_unit_id == *id)
                .collect(),
            LedgerTarget::Issue(issue_ref) => wu_views
                .into_iter()
                .filter(|w| w.objective.contains(issue_ref) || w.work_unit_id.contains(issue_ref))
                .collect(),
            LedgerTarget::Commit(sha) => wu_views
                .into_iter()
                .filter(|w| w.candidate_commit.starts_with(sha) || w.base_commit.starts_with(sha))
                .collect(),
            _ => wu_views,
        };

        let mut exec_views: Vec<ExecutionView> = executions
            .into_iter()
            .filter(|e| {
                if !can_read_project
                    && !principal.assigned_node_ids.contains(&e.node_id)
                    && e.node_id != principal.actor_id
                {
                    return false;
                }
                match target {
                    LedgerTarget::Execution(id) => e.execution_id == *id,
                    _ => true,
                }
            })
            .map(|e| {
                let prov = prov_map.get(e.execution_id.as_str()).copied();
                ExecutionView {
                    execution_id: e.execution_id,
                    node_id: e.node_id,
                    mode: format!("{:?}", e.mode),
                    agent: prov
                        .map(|p| p.harness.name.clone())
                        .unwrap_or_else(|| "UNKNOWN".to_string()),
                    model: prov
                        .map(|p| p.model.resolved.clone())
                        .unwrap_or_else(|| "UNKNOWN".to_string()),
                    candidate_sha: e.project_id.unwrap_or_default(),
                    task_id: e.parent_execution_id.unwrap_or_default(),
                    verdict: "MINTED".to_string(),
                }
            })
            .collect();
        exec_views.sort_by(|a, b| a.execution_id.cmp(&b.execution_id));

        let filtered_regs: Vec<RegressionAttributionProof> = if can_read_project {
            match target {
                LedgerTarget::Regression(id) => regressions
                    .into_iter()
                    .filter(|r| r.regression_id == *id)
                    .collect(),
                _ => regressions,
            }
        } else {
            Vec::new()
        };

        let why = match target {
            LedgerTarget::Commit(sha) => {
                let matching_links: Vec<_> = causal_links
                    .iter()
                    .filter(|l| l.canonical_commit.starts_with(sha))
                    .collect();
                let parent_commit = matching_links
                    .first()
                    .map(|l| l.parent_commit.clone())
                    .or_else(|| filtered_wus.first().map(|w| w.base_commit.clone()))
                    .unwrap_or_default();
                let decs: Vec<String> = filtered_wus
                    .iter()
                    .map(|w| {
                        format!(
                            "{}: {} ({})",
                            w.work_unit_id, w.decision_outcome, w.decision_reason
                        )
                    })
                    .collect();
                let proof_sums: Vec<String> = filtered_wus
                    .iter()
                    .map(|w| {
                        format!(
                            "{}: pass={} fail={}",
                            w.work_unit_id, w.passing_proofs, w.failing_proofs
                        )
                    })
                    .collect();
                let reg_ids: Vec<String> = filtered_regs
                    .iter()
                    .filter(|r| {
                        r.known_bad_canonical.starts_with(sha)
                            || r.known_good_canonical.starts_with(sha)
                    })
                    .map(|r| format!("{}: {:?}", r.regression_id, r.attribution.class))
                    .collect();
                let causal_trace: Vec<TraceStage> = filtered_wus
                    .iter()
                    .flat_map(|w| w.causal_trace.clone())
                    .collect();
                // Adaptive assurance visible in `vwl why` (M0-ADAPT-001 §598.1/§598.2 E3).
                let assurance_store =
                    crate::adaptive_assurance::AdaptiveAssuranceStore::new(repo_root);
                let mut assurance: Vec<String> = Vec::new();
                for w in &filtered_wus {
                    if let Ok(Some(a)) = assurance_store.get(&w.work_unit_id) {
                        assurance.push(a.render_why());
                    }
                }
                Some(WhyExplanation {
                    commit_sha: sha.clone(),
                    parent_commit,
                    work_units: filtered_wus.clone(),
                    decisions: decs,
                    proof_summaries: proof_sums,
                    regressions: reg_ids,
                    causal_trace,
                    summary: format!(
                        "Commit '{}' linked to {} WorkUnit(s) in '{}' (Git=what, VWL=why)",
                        sha,
                        filtered_wus.len(),
                        repo_info.root.display()
                    ),
                    assurance,
                })
            }
            _ => None,
        };

        let audit_summary = if can_audit_project {
            Some(AuditSummary {
                total_tasks: tasks.len(),
                total_work_units: raw_wus.len(),
                confirmed_decisions: decisions
                    .iter()
                    .filter(|d| d.outcome == DecisionOutcome::Confirmed)
                    .count(),
                rejected_decisions: decisions
                    .iter()
                    .filter(|d| d.outcome == DecisionOutcome::Rejected)
                    .count(),
                proof_count: proofs.len(),
                execution_count: exec_views.len(),
                active_role_ledgers: active_rw.len(),
                archived_role_ledgers: archived_rw.len(),
                causal_links: causal_links.len(),
                runtime_segments,
                telemetry_recipes: telem_recipes,
                telemetry_capability_uses: telem_uses,
            })
        } else {
            None
        };

        let redactions_applied = vec![
            "raw_pdk_keys_excluded".to_string(),
            "private_signing_encryption_keys_excluded".to_string(),
            "hidden_validator_recipes_excluded".to_string(),
            "internal_storage_indexes_excluded".to_string(),
        ];

        let canonical_head = repo_info.canonical_base.unwrap_or(repo_info.head_sha);
        let parity_input = serde_json::json!({
            "work_units": &filtered_wus,
            "why": &why,
        });
        let parity_digest = format!(
            "sha256:{}",
            hex::encode(Sha256::digest(
                serde_json::to_string(&parity_input)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?
                    .as_bytes()
            ))
        );

        Ok(CustomerLedgerProjection {
            schema_epoch: 1,
            target: target.label(),
            viewer_actor: principal.actor_id.clone(),
            viewer_role: principal.role,
            repo_name: repo_info.root.to_string_lossy().to_string(),
            canonical_head,
            work_units: filtered_wus,
            executions: exec_views,
            regressions: filtered_regs,
            why,
            audit_summary,
            redactions_applied,
            parity_digest,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SupportLevel {
    Diagnostic,
    Evidence,
    Source,
}

impl SupportLevel {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "diagnostic" => Ok(Self::Diagnostic),
            "evidence" => Ok(Self::Evidence),
            "source" => Ok(Self::Source),
            _ => Err(VwlError::InvalidTask(format!(
                "Unknown support disclosure level '{}' (expected diagnostic|evidence|source)",
                raw
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SupportScope {
    WorkUnit(String),
    Execution(String),
    Regression(String),
    Commit(String),
    Issue(String),
    ProjectDiagnostics,
}

impl SupportScope {
    pub fn parse(object: &str) -> Self {
        let trimmed = object.trim();
        let upper = trimmed.to_ascii_uppercase();
        if upper == "PROJECT" {
            Self::ProjectDiagnostics
        } else if upper.starts_with("EX-") {
            Self::Execution(trimmed.to_string())
        } else if upper.starts_with("R-") {
            Self::Regression(trimmed.to_string())
        } else if upper.starts_with("GH-") {
            Self::Issue(trimmed.to_string())
        } else if trimmed.len() >= 7 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
            Self::Commit(trimmed.to_string())
        } else {
            Self::WorkUnit(trimmed.to_string())
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::WorkUnit(id) => format!("wu:{}", id),
            Self::Execution(id) => format!("ex:{}", id),
            Self::Regression(id) => format!("regression:{}", id),
            Self::Commit(sha) => format!("commit:{}", sha),
            Self::Issue(id) => format!("issue:{}", id),
            Self::ProjectDiagnostics => "project:diagnostics".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSnippet {
    pub path: String,
    pub sanitized_content: String,
    pub redacted_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportBundle {
    pub bundle_id: String,
    pub schema_epoch: u32,
    pub scope: String,
    pub level: SupportLevel,
    pub diagnostics: Vec<String>,
    pub evidence_work_units: Vec<WorkUnitView>,
    pub evidence_executions: Vec<ExecutionView>,
    pub evidence_regressions: Vec<RegressionAttributionProof>,
    pub source_snippets: Vec<SourceSnippet>,
    pub bundle_digest: String,
    pub created_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportBundlePreview {
    pub bundle_id: String,
    pub scope_label: String,
    pub level: SupportLevel,
    pub causal_object_ids: Vec<String>,
    pub included_sections: Vec<String>,
    pub excluded_secret_paths: Vec<String>,
    pub redacted_secret_count: usize,
    pub warning_note: String,
    pub bundle: SupportBundle,
}

pub struct SupportBundler;

impl SupportBundler {
    fn is_forbidden_secret_path(rel_path: &str) -> bool {
        const FORBIDDEN: &[&str] = &[
            ".key",
            ".pem",
            "envelopes",
            ".vwl/identity",
            ".vwl/org",
            ".vwl/nodes",
            "secret",
            "credentials",
        ];
        let lower = rel_path.to_ascii_lowercase();
        FORBIDDEN.iter().any(|pat| lower.contains(pat))
    }

    pub fn redact_text(input: &str) -> (String, usize) {
        let mut count = 0usize;
        let mut out_lines = Vec::new();
        for line in input.lines() {
            if contains_raw_secret(line) {
                count += 1;
                out_lines.push("[REDACTED]".to_string());
            } else {
                out_lines.push(line.to_string());
            }
        }
        (out_lines.join("\n"), count)
    }

    pub fn preview(
        repo_root: &Path,
        principal: &CustomerPrincipal,
        scope: SupportScope,
        level: SupportLevel,
        explicit_sources: &[String],
        now: u64,
    ) -> Result<SupportBundlePreview> {
        if !principal.has_capability(CustomerCapability::SupportExport) {
            return Err(VwlError::VerificationFailed(format!(
                "AUTHORIZATION_DENIED: role {:?} lacks customer SupportExport authority",
                principal.role
            )));
        }

        let target = match &scope {
            SupportScope::WorkUnit(id) => LedgerTarget::WorkUnit(id.clone()),
            SupportScope::Execution(id) => LedgerTarget::Execution(id.clone()),
            SupportScope::Regression(id) => LedgerTarget::Regression(id.clone()),
            SupportScope::Commit(sha) => LedgerTarget::Commit(sha.clone()),
            SupportScope::Issue(id) => LedgerTarget::Issue(id.clone()),
            SupportScope::ProjectDiagnostics => LedgerTarget::Audit,
        };
        let proj = LedgerProjector::project(repo_root, principal, &target)?;

        let mut causal_ids = Vec::new();
        for w in &proj.work_units {
            causal_ids.push(w.work_unit_id.clone());
        }
        for e in &proj.executions {
            causal_ids.push(e.execution_id.clone());
        }
        for r in &proj.regressions {
            causal_ids.push(r.regression_id.clone());
        }

        let diagnostics = vec![
            format!("repo={}", proj.repo_name),
            format!("canonical_head={}", proj.canonical_head),
            format!("parity_digest={}", proj.parity_digest),
            format!("scope={}", scope.label()),
        ];

        let mut included_sections = vec!["DIAGNOSTICS".to_string()];
        let (evidence_work_units, evidence_executions, evidence_regressions) =
            if matches!(level, SupportLevel::Evidence | SupportLevel::Source) {
                included_sections.push("CAUSAL_EVIDENCE_SLICE".to_string());
                (proj.work_units, proj.executions, proj.regressions)
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };

        let mut source_snippets = Vec::new();
        let mut excluded_secret_paths = Vec::new();
        let mut redacted_secret_count = 0usize;

        if level == SupportLevel::Source {
            included_sections.push("EXPLICIT_SOURCE_FILES".to_string());
            for rel in explicit_sources {
                if Self::is_forbidden_secret_path(rel) {
                    excluded_secret_paths.push(rel.clone());
                    continue;
                }
                let abs = repo_root.join(rel);
                if abs.is_file() {
                    let raw = fs::read_to_string(&abs)?;
                    let (sanitized, c) = Self::redact_text(&raw);
                    redacted_secret_count += c;
                    source_snippets.push(SourceSnippet {
                        path: rel.clone(),
                        sanitized_content: sanitized,
                        redacted_lines: c,
                    });
                }
            }
        }

        let bundle_id = format!(
            "SUP-{}-{}",
            &hex::encode(Sha256::digest(scope.label().as_bytes()))[..8],
            now
        );
        let mut bundle = SupportBundle {
            bundle_id: bundle_id.clone(),
            schema_epoch: 1,
            scope: scope.label(),
            level,
            diagnostics,
            evidence_work_units,
            evidence_executions,
            evidence_regressions,
            source_snippets,
            bundle_digest: String::new(),
            created_at: now,
        };
        let digest_raw = serde_json::to_string(&bundle)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        bundle.bundle_digest = format!(
            "sha256:{}",
            hex::encode(Sha256::digest(digest_raw.as_bytes()))
        );

        Ok(SupportBundlePreview {
            bundle_id,
            scope_label: scope.label(),
            level,
            causal_object_ids: causal_ids,
            included_sections,
            excluded_secret_paths,
            redacted_secret_count,
            warning_note: "Explicit customer approval required before writing support bundle"
                .to_string(),
            bundle,
        })
    }

    pub fn export(
        repo_root: &Path,
        preview: &SupportBundlePreview,
        approved_by_customer: bool,
        output_path: Option<&Path>,
    ) -> Result<PathBuf> {
        if !approved_by_customer {
            return Err(VwlError::VerificationFailed(
                "SUPPORT_APPROVAL_REQUIRED: support bundle export refused without explicit customer approval"
                    .to_string(),
            ));
        }

        let serialized = serde_json::to_string_pretty(&preview.bundle)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        for line in serialized.lines() {
            if contains_raw_secret(line) {
                return Err(VwlError::VerificationFailed(
                    "SUPPORT_SECRET_SCAN_FAILED: unredacted secret material detected in bundle"
                        .to_string(),
                ));
            }
        }

        let target_path = if let Some(p) = output_path {
            p.to_path_buf()
        } else {
            repo_root
                .join(".vwl")
                .join("support_bundles")
                .join(format!("{}.json", preview.bundle_id))
        };
        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&target_path, serialized)?;
        Ok(target_path)
    }
}
