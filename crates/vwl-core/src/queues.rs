use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Origin class of every object in VWL (Section 187).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OriginType {
    ExternalHuman,
    DerivedIntent,
    InternalSpec,
    InternalDeveloper,
    InternalValidator,
    VwlProjection,
}

impl OriginType {
    pub fn as_str(&self) -> &'static str {
        match self {
            OriginType::ExternalHuman => "EXTERNAL_HUMAN",
            OriginType::DerivedIntent => "DERIVED_INTENT",
            OriginType::InternalSpec => "INTERNAL_SPEC",
            OriginType::InternalDeveloper => "INTERNAL_DEVELOPER",
            OriginType::InternalValidator => "INTERNAL_VALIDATOR",
            OriginType::VwlProjection => "VWL_PROJECTION",
        }
    }

    pub fn is_external_intake(&self) -> bool {
        matches!(self, OriginType::ExternalHuman | OriginType::DerivedIntent)
    }
}

/// Canonical object kind for typed routing checks.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ObjectKind {
    IssueIntake,
    SpecTask,
    WorkUnit,
    Candidate,
    RepairTask,
    HumanQuestion,
    GitHubProjection,
}

impl ObjectKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ObjectKind::IssueIntake => "ISSUE_INTAKE",
            ObjectKind::SpecTask => "SPEC_TASK",
            ObjectKind::WorkUnit => "WORK_UNIT",
            ObjectKind::Candidate => "CANDIDATE",
            ObjectKind::RepairTask => "REPAIR_TASK",
            ObjectKind::HumanQuestion => "HUMAN_QUESTION",
            ObjectKind::GitHubProjection => "GITHUB_PROJECTION",
        }
    }
}

/// Segregated VWL work queues (Section 187).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum QueueKind {
    TriageQueue,
    SpecQueue,
    WorkQueue,
    ValidationQueue,
    RepairQueue,
    HumanQueue,
}

impl QueueKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            QueueKind::TriageQueue => "TRIAGE_QUEUE",
            QueueKind::SpecQueue => "SPEC_QUEUE",
            QueueKind::WorkQueue => "WORK_QUEUE",
            QueueKind::ValidationQueue => "VALIDATION_QUEUE",
            QueueKind::RepairQueue => "REPAIR_QUEUE",
            QueueKind::HumanQueue => "HUMAN_QUEUE",
        }
    }

    pub fn all() -> Vec<QueueKind> {
        vec![
            QueueKind::TriageQueue,
            QueueKind::SpecQueue,
            QueueKind::WorkQueue,
            QueueKind::ValidationQueue,
            QueueKind::RepairQueue,
            QueueKind::HumanQueue,
        ]
    }
}

impl fmt::Display for QueueKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum QueueItemStatus {
    Pending,
    Processed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum IngestOutcome {
    Enqueued,
    Deduplicated,
}

/// Typed causal provenance attached to every VWL queue item (Section 187).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ObjectProvenance {
    pub origin_type: OriginType,
    pub producer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causation_id: Option<String>,
    pub correlation_id: String,
    pub vwl_object_id: String,
}

impl ObjectProvenance {
    pub fn new(
        origin_type: OriginType,
        producer: impl Into<String>,
        parent_id: Option<String>,
        causation_id: Option<String>,
        correlation_id: impl Into<String>,
        vwl_object_id: impl Into<String>,
    ) -> Result<Self> {
        let producer = producer.into();
        let correlation_id = correlation_id.into();
        let vwl_object_id = vwl_object_id.into();
        if producer.trim().is_empty()
            || correlation_id.trim().is_empty()
            || vwl_object_id.trim().is_empty()
        {
            return Err(VwlError::InvalidTask(
                "ObjectProvenance producer, correlation_id, and vwl_object_id must be non-empty"
                    .to_string(),
            ));
        }
        Ok(Self {
            origin_type,
            producer,
            parent_id,
            causation_id,
            correlation_id,
            vwl_object_id,
        })
    }
}

/// Typed item stored in one segregated queue with idempotent deduplication key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TypedQueueItem {
    pub item_id: String,
    pub queue: QueueKind,
    pub object_kind: ObjectKind,
    pub event_dedup_key: String,
    pub provenance: ObjectProvenance,
    pub payload_ref: String,
    pub status: QueueItemStatus,
    pub enqueued_at: u64,
}

impl TypedQueueItem {
    pub fn new(
        item_id: impl Into<String>,
        queue: QueueKind,
        object_kind: ObjectKind,
        event_dedup_key: impl Into<String>,
        provenance: ObjectProvenance,
        payload_ref: impl Into<String>,
        enqueued_at: u64,
    ) -> Result<Self> {
        let item_id = item_id.into();
        let event_dedup_key = event_dedup_key.into();
        let payload_ref = payload_ref.into();
        if item_id.trim().is_empty()
            || event_dedup_key.trim().is_empty()
            || payload_ref.trim().is_empty()
        {
            return Err(VwlError::InvalidTask(
                "TypedQueueItem item_id, event_dedup_key, and payload_ref must be non-empty"
                    .to_string(),
            ));
        }

        Ok(Self {
            item_id,
            queue,
            object_kind,
            event_dedup_key,
            provenance,
            payload_ref,
            status: QueueItemStatus::Pending,
            enqueued_at,
        })
    }

    /// Enforce loop-prevention and typed queue invariants (Section 187).
    pub fn validate_transition(&self) -> Result<()> {
        let origin = self.provenance.origin_type;
        match self.queue {
            QueueKind::TriageQueue => {
                if !origin.is_external_intake() || self.object_kind != ObjectKind::IssueIntake {
                    return Err(VwlError::InvalidTask(format!(
                        "LOOP_PREVENTION: Only EXTERNAL_HUMAN or DERIVED_INTENT IssueIntake may enter TRIAGE_QUEUE (got origin={}, kind={})",
                        origin.as_str(),
                        self.object_kind.as_str()
                    )));
                }
            }
            QueueKind::SpecQueue => {
                if self.object_kind != ObjectKind::SpecTask
                    || origin == OriginType::ExternalHuman
                    || origin == OriginType::VwlProjection
                {
                    return Err(VwlError::InvalidTask(format!(
                        "INVALID_QUEUE_TRANSITION: SPEC_QUEUE requires internal SpecTask (got origin={}, kind={})",
                        origin.as_str(),
                        self.object_kind.as_str()
                    )));
                }
            }
            QueueKind::WorkQueue => {
                if self.object_kind != ObjectKind::WorkUnit
                    || !matches!(
                        origin,
                        OriginType::InternalSpec | OriginType::InternalValidator
                    )
                {
                    return Err(VwlError::InvalidTask(format!(
                        "INVALID_QUEUE_TRANSITION: WORK_QUEUE requires spec/repair WorkUnit (got origin={}, kind={})",
                        origin.as_str(),
                        self.object_kind.as_str()
                    )));
                }
            }
            QueueKind::ValidationQueue => {
                if !matches!(
                    self.object_kind,
                    ObjectKind::Candidate | ObjectKind::WorkUnit
                ) || origin != OriginType::InternalDeveloper
                {
                    return Err(VwlError::InvalidTask(format!(
                        "INVALID_QUEUE_TRANSITION: VALIDATION_QUEUE requires developer Candidate/WorkUnit (got origin={}, kind={})",
                        origin.as_str(),
                        self.object_kind.as_str()
                    )));
                }
            }
            QueueKind::RepairQueue => {
                if self.object_kind != ObjectKind::RepairTask
                    || !matches!(
                        origin,
                        OriginType::InternalValidator | OriginType::InternalSpec
                    )
                {
                    return Err(VwlError::InvalidTask(format!(
                        "INVALID_QUEUE_TRANSITION: REPAIR_QUEUE requires validator/spec RepairTask (got origin={}, kind={})",
                        origin.as_str(),
                        self.object_kind.as_str()
                    )));
                }
            }
            QueueKind::HumanQueue => {
                if self.object_kind != ObjectKind::HumanQuestion
                    || origin == OriginType::ExternalHuman
                    || origin == OriginType::VwlProjection
                {
                    return Err(VwlError::InvalidTask(format!(
                        "INVALID_QUEUE_TRANSITION: HUMAN_QUEUE requires internal HumanQuestion (got origin={}, kind={})",
                        origin.as_str(),
                        self.object_kind.as_str()
                    )));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedQueueState {
    items: Vec<TypedQueueItem>,
    seen_event_keys: HashSet<String>,
}

/// Persistent store for typed queues & webhook/poll event deduplication under `.vwl/queues/`.
pub struct TypedQueueStore {
    state_path: PathBuf,
}

impl TypedQueueStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            state_path: repo_root
                .join(".vwl")
                .join("queues")
                .join("queue_state.yaml"),
        }
    }

    fn load_state(&self) -> Result<PersistedQueueState> {
        if !self.state_path.exists() {
            return Ok(PersistedQueueState::default());
        }
        let raw = fs::read_to_string(&self.state_path)?;
        serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    fn save_state(&self, state: &PersistedQueueState) -> Result<()> {
        if let Some(parent) = self.state_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml = serde_yaml::to_string(state)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(&self.state_path, yaml)?;
        Ok(())
    }

    pub fn enqueue(&self, item: &TypedQueueItem) -> Result<IngestOutcome> {
        item.validate_transition()?;
        let mut state = self.load_state()?;
        if state.seen_event_keys.contains(&item.event_dedup_key) {
            return Ok(IngestOutcome::Deduplicated);
        }
        if state.items.iter().any(|i| i.item_id == item.item_id) {
            return Err(VwlError::InvalidTask(format!(
                "Queue item '{}' already exists",
                item.item_id
            )));
        }
        state.seen_event_keys.insert(item.event_dedup_key.clone());
        state.items.push(item.clone());
        self.save_state(&state)?;
        Ok(IngestOutcome::Enqueued)
    }

    pub fn mark_processed(&self, item_id: &str) -> Result<()> {
        let mut state = self.load_state()?;
        let item = state
            .items
            .iter_mut()
            .find(|i| i.item_id == item_id)
            .ok_or_else(|| VwlError::InvalidTask(format!("Queue item '{}' not found", item_id)))?;
        item.status = QueueItemStatus::Processed;
        self.save_state(&state)?;
        Ok(())
    }

    pub fn list_queue(&self, queue: QueueKind) -> Result<Vec<TypedQueueItem>> {
        let state = self.load_state()?;
        Ok(state
            .items
            .into_iter()
            .filter(|i| i.queue == queue)
            .collect())
    }

    pub fn list_pending(&self, queue: QueueKind) -> Result<Vec<TypedQueueItem>> {
        let state = self.load_state()?;
        Ok(state
            .items
            .into_iter()
            .filter(|i| i.queue == queue && i.status == QueueItemStatus::Pending)
            .collect())
    }
}
