use crate::claim_lease::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind};
use crate::error::{Result, VwlError};
use crate::escalation::{EscalationEngine, EscalationStatus, EscalationStore, HumanDecisionInput};
use crate::queues::{
    IngestOutcome, ObjectKind, ObjectProvenance, OriginType, QueueItemStatus, QueueKind,
    TypedQueueItem, TypedQueueStore,
};
use crate::taxonomy::{Mode, NodeRegistryStore, NodeResolutionRequest, ValidatorRole};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// Per-node local autonomy state decoupled from Node eligibility (v6.3 / M0-AUTO-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalAutonomyMode {
    Manual,
    Autonomous,
    Paused,
}

impl LocalAutonomyMode {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Ok(Self::Manual),
            "autonomous" => Ok(Self::Autonomous),
            "paused" => Ok(Self::Paused),
            other => Err(VwlError::InvalidTask(format!(
                "Invalid autonomy mode '{}'. Expected: manual | autonomous | paused",
                other
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeAutonomyRecord {
    pub node_id: String,
    pub mode: LocalAutonomyMode,
    pub updated_at: u64,
}

/// Persists local node autonomy transitions without altering node eligibility.
pub struct AutonomyStore;

impl AutonomyStore {
    fn path(repo_root: &Path, node_id: &str) -> PathBuf {
        repo_root
            .join(".vwl")
            .join("nodes")
            .join(node_id)
            .join("autonomy.yaml")
    }

    pub fn set_mode(
        repo_root: &Path,
        node_id: &str,
        mode: LocalAutonomyMode,
        now: u64,
    ) -> Result<NodeAutonomyRecord> {
        if node_id.trim().is_empty() {
            return Err(VwlError::InvalidTask("node_id cannot be empty".to_string()));
        }
        let rec = NodeAutonomyRecord {
            node_id: node_id.to_string(),
            mode,
            updated_at: now,
        };
        let path = Self::path(repo_root, node_id);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml =
            serde_yaml::to_string(&rec).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(rec)
    }

    pub fn get_mode(repo_root: &Path, node_id: &str) -> Result<LocalAutonomyMode> {
        let path = Self::path(repo_root, node_id);
        if !path.exists() {
            return Ok(LocalAutonomyMode::Manual);
        }
        let raw = fs::read_to_string(path)?;
        let rec: NodeAutonomyRecord =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        Ok(rec.mode)
    }
}

/// Result of a single manual or autonomous node tick converging on `ClaimLeaseStore` & `TypedQueueStore`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeRunResult {
    pub node_id: String,
    pub autonomy_mode: LocalAutonomyMode,
    pub executed: bool,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fencing_token: Option<u64>,
}

/// Executes bounded single-host multi-node ticks over the canonical FSM & CAS lease pipeline.
pub struct NodeRunner;

impl NodeRunner {
    pub fn run_tick(
        repo_root: &Path,
        node_selector: &str,
        force_manual_step: bool,
        now: u64,
    ) -> Result<NodeRunResult> {
        let registry = NodeRegistryStore::new(repo_root);
        let nodes = registry.list_nodes()?;
        let node = nodes
            .into_iter()
            .find(|n| n.node_id == node_selector || n.alias == node_selector)
            .ok_or_else(|| {
                VwlError::InvalidTask(format!("Registered Node '{}' not found", node_selector))
            })?;

        if !node.verify()? {
            return Err(VwlError::VerificationFailed(format!(
                "Node '{}' signature verification failed",
                node.node_id
            )));
        }

        let autonomy_mode = AutonomyStore::get_mode(repo_root, &node.node_id)?;
        match autonomy_mode {
            LocalAutonomyMode::Paused => {
                return Ok(NodeRunResult {
                    node_id: node.node_id,
                    autonomy_mode,
                    executed: false,
                    reason: "NODE_PAUSED".to_string(),
                    execution_id: None,
                    claimed_slot: None,
                    fencing_token: None,
                });
            }
            LocalAutonomyMode::Manual if !force_manual_step => {
                return Ok(NodeRunResult {
                    node_id: node.node_id,
                    autonomy_mode,
                    executed: false,
                    reason: "NODE_MANUAL_MODE".to_string(),
                    execution_id: None,
                    claimed_slot: None,
                    fencing_token: None,
                });
            }
            _ => {}
        }

        let target_queues = match node.mode {
            Mode::Developer => vec![QueueKind::WorkQueue, QueueKind::RepairQueue],
            Mode::SpecWriter => vec![QueueKind::SpecQueue],
            Mode::Validator => vec![QueueKind::ValidationQueue, QueueKind::TriageQueue],
        };

        let queues = TypedQueueStore::new(repo_root);
        let leases = ClaimLeaseStore::new(repo_root);

        for q in target_queues {
            for item in queues.list_pending(q)? {
                let slot_id = item.provenance.vwl_object_id.clone();
                let req = NodeResolutionRequest::new(
                    Some(node.node_id.clone()),
                    node.mode,
                    node.allowed_roles
                        .first()
                        .copied()
                        .or(if node.mode == Mode::Validator {
                            Some(ValidatorRole::Integration)
                        } else {
                            None
                        }),
                );
                let exec = registry.mint_execution(&req, None, None, now)?;
                let slot_kind = match q {
                    QueueKind::TriageQueue => SlotKind::TriageSlot,
                    QueueKind::ValidationQueue => SlotKind::ValidationSlot,
                    _ => SlotKind::WorkUnit,
                };
                match leases.acquire_lease(&ClaimLeaseRequest {
                    slot_id: slot_id.clone(),
                    slot_kind,
                    owner_node_id: node.node_id.clone(),
                    execution_id: Some(exec.execution_id.clone()),
                    ttl_secs: Some(3600),
                    now,
                }) {
                    Ok(decision) => {
                        queues.mark_processed(&item.item_id)?;
                        return Ok(NodeRunResult {
                            node_id: node.node_id,
                            autonomy_mode,
                            executed: true,
                            reason: "CLAIMED_AND_EXECUTING".to_string(),
                            execution_id: Some(exec.execution_id),
                            claimed_slot: Some(slot_id),
                            fencing_token: Some(decision.lease.fencing_token),
                        });
                    }
                    Err(_) => {
                        // Contended by another concurrent node on host; continue scanning next frontier item
                        continue;
                    }
                }
            }
        }

        Ok(NodeRunResult {
            node_id: node.node_id,
            autonomy_mode,
            executed: false,
            reason: "NO_READY_WORK".to_string(),
            execution_id: None,
            claimed_slot: None,
            fencing_token: None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubIntakeEvent {
    pub delivery_id: String,
    pub source: String,
    pub repo: String,
    pub issue_number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub author_is_vwl_bot: bool,
    pub has_vwl_marker: bool,
    pub has_needs_human_label: bool,
    pub derived_intent: bool,
    pub received_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GithubIntakeOutcome {
    AcceptedToTriage,
    EscalationResumed,
    IgnoredDuplicate,
    IgnoredSelfLoop,
}

/// Hardened webhook + poller ingress preventing duplicates and VWL bot self-loops (M0-AUTO-001).
pub struct GithubEventIngress;

impl GithubEventIngress {
    fn dedup_dir(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("ledger").join("github_events")
    }

    pub fn process(repo_root: &Path, event: &GithubIntakeEvent) -> Result<GithubIntakeOutcome> {
        if event.delivery_id.trim().is_empty() || event.repo.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "GithubIntakeEvent delivery_id and repo cannot be empty".to_string(),
            ));
        }

        let dir = Self::dedup_dir(repo_root);
        fs::create_dir_all(&dir)?;
        let safe_key = hex::encode(Sha256::digest(event.delivery_id.as_bytes()));
        let marker_path = dir.join(format!("{}.yaml", &safe_key[..24]));
        if marker_path.exists() {
            return Ok(GithubIntakeOutcome::IgnoredDuplicate);
        }

        // Strict GitHub projection loop suppression: VWL-posted objects never re-enter TRIAGE_QUEUE unless DerivedIntent
        let is_vwl_self_post =
            event.author_is_vwl_bot || event.has_vwl_marker || event.body.contains("<!-- vwl-");
        if is_vwl_self_post && !event.derived_intent {
            return Ok(GithubIntakeOutcome::IgnoredSelfLoop);
        }

        // Human response on a waiting `vwl:needs-human` issue resolves Escalation cleanly without Triage re-entry
        let corr_key = format!("{}#{}", event.repo, event.issue_number);
        let esc_store = EscalationStore::new(repo_root);
        let queue_store = TypedQueueStore::new(repo_root);
        if event.has_needs_human_label && !event.author_is_vwl_bot {
            let waiting = esc_store
                .list_escalations()?
                .into_iter()
                .find(|e| e.status == EscalationStatus::Waiting && e.correlation_key == corr_key);
            if let Some(esc) = waiting {
                EscalationEngine::record_decision(
                    &esc_store,
                    &queue_store,
                    &HumanDecisionInput {
                        escalation_id: esc.escalation_id,
                        decided_by: event.author.clone(),
                        answer: event.body.clone(),
                        via_channel: format!("github:{}", event.source),
                        promote_as_new_intent: false,
                        now: event.received_at,
                    },
                )?;
                let yaml = serde_yaml::to_string(event)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                fs::write(marker_path, yaml)?;
                return Ok(GithubIntakeOutcome::EscalationResumed);
            }
        }

        let origin = if event.derived_intent {
            OriginType::DerivedIntent
        } else {
            OriginType::ExternalHuman
        };
        let item = TypedQueueItem {
            item_id: format!("GH-EV-{}", &safe_key[..12]),
            queue: QueueKind::TriageQueue,
            object_kind: ObjectKind::IssueIntake,
            event_dedup_key: event.delivery_id.clone(),
            provenance: ObjectProvenance::new(
                origin,
                format!("github:{}", event.source),
                None,
                Some(event.delivery_id.clone()),
                corr_key.clone(),
                corr_key,
            )?,
            payload_ref: format!("github://{}/issues/{}", event.repo, event.issue_number),
            status: QueueItemStatus::Pending,
            enqueued_at: event.received_at,
        };
        match queue_store.enqueue(&item)? {
            IngestOutcome::Deduplicated => Ok(GithubIntakeOutcome::IgnoredDuplicate),
            IngestOutcome::Enqueued => {
                let yaml = serde_yaml::to_string(event)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                fs::write(marker_path, yaml)?;
                Ok(GithubIntakeOutcome::AcceptedToTriage)
            }
        }
    }
}
