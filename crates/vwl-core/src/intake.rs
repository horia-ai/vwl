//! Governed GitHub-Issue intake and the Triage/Spec slot chain (VWL wiki v7.7
//! Scoped Factory sections 474, 484 issue/project path, 487, 512-515;
//! GitHub issue horia-ai/vwl#413).
//!
//! This module performs NO network access. GitHub issue snapshots arrive as
//! recorded fixtures or externally-captured `gh api` output and are fed in via
//! [`GithubIssueSnapshot::from_json`]. Atomic claims reuse
//! [`crate::claim_lease::ClaimLeaseStore`]. Lineage emitted by
//! [`IntakeStore::lineage`] is the ONLY source for factory scope membership;
//! labels/text mentioning an issue number never admit a task.

use crate::claim_lease::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind};
use crate::error::{Result, VwlError};
use crate::factory_scope::Lineage;
pub use crate::validation_slots::SlotClaim;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Body line marking an issue as a VWL projection (self-loop suppression).
pub const PROJECTION_MARKER: &str = "<!-- vwl:projection -->";
/// Label marking an issue as a VWL projection (self-loop suppression).
pub const PROJECTION_LABEL: &str = "vwl:projection";
/// Intake id prefix; `INT-<issue>`.
pub const INTAKE_ID_PREFIX: &str = "INT-";
/// Triage slot id prefix; `TRI-<issue>`.
pub const TRIAGE_SLOT_PREFIX: &str = "TRI-";
/// Spec slot id prefix; `SPEC-<issue>`.
pub const SPEC_SLOT_PREFIX: &str = "SPEC-";
/// Provenance marker for DirectDeveloper routing.
pub const DERIVED_BY_DEVELOPER: &str = "developer";

/// Developer-derived contract provenance: raw issue body is the contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeveloperDerivedContract {
    /// always `developer`
    pub derived_by: String,
    /// the issue's raw body, used as the contract
    pub contract: String,
    pub source_intake: String,
    pub issue_number: u64,
}

/// Recorded GitHub REST issue snapshot. No network access is performed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubIssueSnapshot {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub milestone: Option<String>,
    /// `open` | `closed`
    pub state: String,
    pub author: String,
    pub updated_at: String,
}

impl GithubIssueSnapshot {
    /// Parse the GitHub REST shape:
    /// `number,title,body,labels:[{name}],milestone:{title},state,user:{login},updated_at`.
    /// `body` may be null; `milestone` may be null. Labels accept `{name}` objects
    /// or plain strings. Missing optional fields default; `number` is required.
    pub fn from_json(value: &serde_json::Value) -> Result<Self> {
        let number = value
            .get("number")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                VwlError::InvalidTask("GitHub issue snapshot missing numeric `number`".to_string())
            })?;

        let title = value
            .get("title")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();

        // body may be null
        let body = match value.get("body") {
            Some(serde_json::Value::String(s)) => s.clone(),
            _ => String::new(),
        };

        let labels = match value.get("labels") {
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .filter_map(|item| match item {
                    serde_json::Value::String(s) => Some(s.clone()),
                    serde_json::Value::Object(_) => item
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };

        let milestone = match value.get("milestone") {
            Some(serde_json::Value::Object(_)) => value
                .get("milestone")
                .and_then(|m| m.get("title"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            _ => None,
        };

        let state = value
            .get("state")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("open")
            .to_string();

        let author = value
            .get("user")
            .and_then(|u| u.get("login"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| value.get("author").and_then(serde_json::Value::as_str))
            .unwrap_or_default()
            .to_string();

        let updated_at = value
            .get("updated_at")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();

        Ok(Self {
            number,
            title,
            body,
            labels,
            milestone,
            state,
            author,
            updated_at,
        })
    }

    /// Content digest over the issue's stable content (title/body/labels/milestone/
    /// state/author/number); `updated_at` alone does not change the digest.
    pub fn content_digest(&self) -> String {
        let mut labels = self.labels.clone();
        labels.sort();
        labels.dedup();
        let payload = serde_json::json!({
            "number": self.number,
            "title": self.title,
            "body": self.body,
            "labels": labels,
            "milestone": self.milestone,
            "state": self.state,
            "author": self.author,
        });
        sha256_hex(payload.to_string().as_bytes())
    }

    /// Whether the issue carries a VWL projection marker (self-loop suppression).
    pub fn is_self_projection(&self) -> bool {
        self.body
            .lines()
            .any(|line| line.trim() == PROJECTION_MARKER)
            || self
                .labels
                .iter()
                .any(|label| label.trim() == PROJECTION_LABEL)
    }

    /// Whether the issue is closed.
    pub fn is_closed(&self) -> bool {
        self.state.eq_ignore_ascii_case("closed")
    }
}

/// Outcome of [`IntakeStore::admit_issue`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntakeOutcome {
    Admitted { intake_id: String },
    Duplicate { of: String },
    SkippedClosed,
    SkippedSelfProjection,
}

/// Routing decision produced by a Triage slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TriageRouting {
    Spec { reason: String },
    DirectDeveloper { reason: String },
    NeedsHuman { why: String },
    NotActionable { reason: String },
}

/// Persisted Triage submission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriageRecord {
    pub routing: TriageRouting,
    pub node_alias: String,
    pub fence: u64,
    pub submitted_at: u64,
}

/// Persisted Spec submission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecRecord {
    pub tasks: Vec<String>,
    pub node_alias: String,
    pub fence: u64,
    pub submitted_at: u64,
}

/// Durable intake record persisted at `.vwl/ledger/intake/<intake_id>.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntakeRecord {
    pub intake_id: String,
    pub issue_number: u64,
    pub content_digest: String,
    pub snapshot: GithubIssueSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triage: Option<TriageRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec: Option<SpecRecord>,
    #[serde(default)]
    pub linked_tasks: Vec<String>,
    /// Provenance marker; `derived_by: developer` when Triage routed DirectDeveloper.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_by: Option<String>,
    #[serde(default)]
    pub closed: bool,
    pub created_at: u64,
    pub updated_at: u64,
}

/// Lineage links persisted under `.vwl/ledger/intake/links.yaml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct IntakeLinks {
    #[serde(default)]
    task_issue: BTreeMap<String, u64>,
    #[serde(default)]
    descendants: BTreeMap<String, Vec<String>>,
}

/// Intake stage for `vwl factory status` and `/why`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntakeStage {
    Admitted,
    Triaging,
    Triaged { routing: TriageRouting },
    Specifying,
    Specified { tasks: Vec<String> },
    Closed,
}

/// Slot lifecycle state surfaced in [`IntakeStatus::slots`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntakeSlotState {
    Open,
    Claimed { node: String },
    Submitted,
}

/// One slot in [`IntakeStatus::slots`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntakeSlotStatus {
    pub slot_id: String,
    pub slot_kind: SlotKind,
    pub state: IntakeSlotState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fence: Option<u64>,
}

/// [`IntakeStore::status`] result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntakeStatus {
    pub stage: IntakeStage,
    pub slots: Vec<IntakeSlotStatus>,
}

/// Appended event line in `.vwl/ledger/intake/events.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntakeEvent {
    pub event: String,
    pub intake_id: String,
    pub issue_number: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub timestamp: u64,
}

/// Governed intake store. No network access.
pub struct IntakeStore;

impl IntakeStore {
    fn intake_dir(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("ledger").join("intake")
    }

    fn record_path(repo_root: &Path, intake_id: &str) -> PathBuf {
        Self::intake_dir(repo_root).join(format!("{intake_id}.yaml"))
    }

    fn events_path(repo_root: &Path) -> PathBuf {
        Self::intake_dir(repo_root).join("events.jsonl")
    }

    fn links_path(repo_root: &Path) -> PathBuf {
        Self::intake_dir(repo_root).join("links.yaml")
    }

    fn leases(repo_root: &Path) -> ClaimLeaseStore {
        ClaimLeaseStore::new(repo_root)
    }

    /// `INT-<issue>`.
    pub fn intake_id_for_issue(issue_number: u64) -> String {
        format!("{INTAKE_ID_PREFIX}{issue_number}")
    }

    /// `TRI-<issue>`.
    pub fn triage_slot(intake_id: &str) -> String {
        format!("{TRIAGE_SLOT_PREFIX}{}", issue_number_of(intake_id))
    }

    /// `SPEC-<issue>`.
    pub fn spec_slot(intake_id: &str) -> String {
        format!("{SPEC_SLOT_PREFIX}{}", issue_number_of(intake_id))
    }

    // ---------------------------------------------------------------- intake

    /// Admit a GitHub issue snapshot. Idempotent by issue number.
    pub fn admit_issue(
        repo_root: &Path,
        snapshot: &GithubIssueSnapshot,
        wake_id: Option<&str>,
    ) -> Result<IntakeOutcome> {
        // closed issues are skipped
        if snapshot.is_closed() {
            return Ok(IntakeOutcome::SkippedClosed);
        }
        // VWL projection self-loop suppression
        if snapshot.is_self_projection() {
            return Ok(IntakeOutcome::SkippedSelfProjection);
        }

        let intake_id = Self::intake_id_for_issue(snapshot.number);
        let digest = snapshot.content_digest();
        let now = unix_now_secs();
        let dir = Self::intake_dir(repo_root);
        fs::create_dir_all(&dir)?;
        let path = Self::record_path(repo_root, &intake_id);

        // serialize concurrent admission of the same issue
        let _guard = acquire_lock(&dir.join(format!("{intake_id}.cas.lock")), &intake_id)?;

        let existing = read_yaml::<IntakeRecord>(&path)?;

        match existing {
            Some(mut record) => {
                if record.content_digest == digest {
                    // identical content: creates nothing
                    return Ok(IntakeOutcome::Duplicate {
                        of: record.intake_id,
                    });
                }
                // changed title/body/metadata: update stored snapshot + digest,
                // append `updated`, do not create a second intake.
                record.content_digest = digest;
                record.snapshot = snapshot.clone();
                record.updated_at = now;
                if let Some(w) = wake_id {
                    record.wake_id = Some(w.to_string());
                }
                write_yaml_atomic(&path, &record)?;
                Self::append_event(
                    repo_root,
                    IntakeEvent {
                        event: "updated".to_string(),
                        intake_id: intake_id.clone(),
                        issue_number: snapshot.number,
                        wake_id: wake_id.map(str::to_string),
                        node_alias: None,
                        detail: Some("content digest changed".to_string()),
                        timestamp: now,
                    },
                )?;
                Ok(IntakeOutcome::Admitted { intake_id })
            }
            None => {
                let record = IntakeRecord {
                    intake_id: intake_id.clone(),
                    issue_number: snapshot.number,
                    content_digest: digest,
                    snapshot: snapshot.clone(),
                    wake_id: wake_id.map(str::to_string),
                    triage: None,
                    spec: None,
                    linked_tasks: Vec::new(),
                    derived_by: None,
                    closed: false,
                    created_at: now,
                    updated_at: now,
                };
                write_yaml_atomic(&path, &record)?;
                Self::append_event(
                    repo_root,
                    IntakeEvent {
                        event: "admitted".to_string(),
                        intake_id: intake_id.clone(),
                        issue_number: snapshot.number,
                        wake_id: wake_id.map(str::to_string),
                        node_alias: None,
                        detail: None,
                        timestamp: now,
                    },
                )?;
                Ok(IntakeOutcome::Admitted { intake_id })
            }
        }
    }

    /// For DirectDeveloper routing: raw issue body + `derived_by: developer`, nothing fabricated.
    pub fn developer_derived_contract(
        repo_root: &Path,
        intake_id: &str,
    ) -> Result<Option<DeveloperDerivedContract>> {
        let record = Self::load_required(repo_root, intake_id)?;
        Ok(
            if record.derived_by.as_deref() == Some(DERIVED_BY_DEVELOPER) {
                Some(DeveloperDerivedContract {
                    derived_by: DERIVED_BY_DEVELOPER.to_string(),
                    contract: record.snapshot.body.clone(),
                    source_intake: record.intake_id.clone(),
                    issue_number: record.issue_number,
                })
            } else {
                None
            },
        )
    }

    /// Load an intake record.
    pub fn get(repo_root: &Path, intake_id: &str) -> Result<Option<IntakeRecord>> {
        read_yaml(&Self::record_path(repo_root, intake_id))
    }

    fn load_required(repo_root: &Path, intake_id: &str) -> Result<IntakeRecord> {
        Self::get(repo_root, intake_id)?
            .ok_or_else(|| VwlError::InvalidTask(format!("Unknown intake '{intake_id}'")))
    }

    fn save_record(repo_root: &Path, record: &IntakeRecord) -> Result<()> {
        write_yaml_atomic(&Self::record_path(repo_root, &record.intake_id), record)
    }

    /// Close an intake (no further slots claimable).
    pub fn close(repo_root: &Path, intake_id: &str) -> Result<()> {
        let mut record = Self::load_required(repo_root, intake_id)?;
        record.closed = true;
        record.updated_at = unix_now_secs();
        Self::save_record(repo_root, &record)?;
        Self::append_event(
            repo_root,
            IntakeEvent {
                event: "closed".to_string(),
                intake_id: intake_id.to_string(),
                issue_number: record.issue_number,
                wake_id: None,
                node_alias: None,
                detail: None,
                timestamp: record.updated_at,
            },
        )
    }

    // ------------------------------------------------- (3) lineage reconciliation

    /// Record `task_id -> issue` link. lineage is the ONLY source for scope membership.
    pub fn link_task(repo_root: &Path, intake_id: &str, task_id: &str) -> Result<()> {
        if task_id.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "task_id must be non-empty".to_string(),
            ));
        }
        let record = Self::load_required(repo_root, intake_id)?;
        let issue = record.issue_number;
        let dir = Self::intake_dir(repo_root);
        fs::create_dir_all(&dir)?;
        let _guard = acquire_lock(&dir.join("links.cas.lock"), "link_task")?;

        let mut links = read_yaml::<IntakeLinks>(&Self::links_path(repo_root))?.unwrap_or_default();
        links.task_issue.insert(task_id.to_string(), issue);
        write_yaml_atomic(&Self::links_path(repo_root), &links)?;

        // mirror on the intake record
        let mut record = record;
        if !record.linked_tasks.iter().any(|t| t == task_id) {
            record.linked_tasks.push(task_id.to_string());
            record.updated_at = unix_now_secs();
            Self::save_record(repo_root, &record)?;
        }

        Self::append_event(
            repo_root,
            IntakeEvent {
                event: "task_linked".to_string(),
                intake_id: intake_id.to_string(),
                issue_number: issue,
                wake_id: None,
                node_alias: None,
                detail: Some(task_id.to_string()),
                timestamp: unix_now_secs(),
            },
        )
    }

    /// Record `parent_task -> child_task` lineage.
    pub fn link_descendant(repo_root: &Path, parent_task: &str, child_task: &str) -> Result<()> {
        if parent_task.trim().is_empty() || child_task.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "parent_task and child_task must be non-empty".to_string(),
            ));
        }
        let dir = Self::intake_dir(repo_root);
        fs::create_dir_all(&dir)?;
        let _guard = acquire_lock(&dir.join("links.cas.lock"), "link_descendant")?;

        let mut links = read_yaml::<IntakeLinks>(&Self::links_path(repo_root))?.unwrap_or_default();
        let children = links
            .descendants
            .entry(parent_task.to_string())
            .or_default();
        if !children.iter().any(|c| c == child_task) {
            children.push(child_task.to_string());
        }
        write_yaml_atomic(&Self::links_path(repo_root), &links)?;
        Ok(())
    }

    /// Build [`Lineage`] from intake records + lineage links. The scope store's
    /// membership comes ONLY from this lineage. `issue_milestone` reflects the
    /// latest reconciled milestone on each admitted issue.
    pub fn lineage(repo_root: &Path, project: &str) -> Result<Lineage> {
        let mut issue_milestone: BTreeMap<u64, String> = BTreeMap::new();
        let dir = Self::intake_dir(repo_root);
        if dir.exists() {
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
                    continue;
                }
                // skip the links file
                if path.file_name().and_then(|n| n.to_str()) == Some("links.yaml") {
                    continue;
                }
                let Some(record) = read_yaml::<IntakeRecord>(&path)? else {
                    continue;
                };
                if let Some(milestone) = &record.snapshot.milestone {
                    issue_milestone.insert(record.issue_number, milestone.clone());
                } else {
                    issue_milestone.remove(&record.issue_number);
                }
            }
        }

        let links = read_yaml::<IntakeLinks>(&Self::links_path(repo_root))?.unwrap_or_default();

        Ok(Lineage {
            task_issue: links.task_issue,
            issue_milestone,
            task_project: project.to_string(),
            descendants: links.descendants,
        })
    }

    // ------------------------------------------------------- (4) slot chain

    /// Claim the Triage slot (`TRI-<issue>`) atomically.
    pub fn claim_triage(
        repo_root: &Path,
        intake_id: &str,
        node_alias: &str,
        ttl: impl Into<Option<u64>>,
        now: u64,
    ) -> Result<SlotClaim> {
        let record = Self::load_required(repo_root, intake_id)?;
        if record.closed {
            return Err(VwlError::LedgerError(format!(
                "SLOT_NOT_CLAIMABLE: intake '{intake_id}' is closed"
            )));
        }
        let slot_id = Self::triage_slot(intake_id);
        let decision = Self::acquire(
            repo_root,
            &slot_id,
            SlotKind::Triage,
            node_alias,
            ttl.into(),
            now,
        )?;
        Self::append_event(
            repo_root,
            IntakeEvent {
                event: "triage_claimed".to_string(),
                intake_id: intake_id.to_string(),
                issue_number: record.issue_number,
                wake_id: None,
                node_alias: Some(node_alias.to_string()),
                detail: Some(format!("fence {}", decision.lease.fencing_token)),
                timestamp: now,
            },
        )?;
        Ok(SlotClaim {
            slot_id,
            node_id: node_alias.to_string(),
            fence: decision.lease.fencing_token,
        })
    }

    /// Submit Triage routing with fenced authority. Stale fence -> `STALE_FENCE`;
    /// a node that does not hold the lease cannot submit.
    pub fn submit_triage(
        repo_root: &Path,
        intake_id: &str,
        node_alias: &str,
        fence: u64,
        routing: TriageRouting,
    ) -> Result<()> {
        let slot_id = Self::triage_slot(intake_id);
        let mut record = Self::load_required(repo_root, intake_id)?;
        let lease_store = Self::leases(repo_root);
        check_authority(&lease_store, &slot_id, node_alias, fence)?;

        let now = unix_now_secs();
        record.triage = Some(TriageRecord {
            routing: routing.clone(),
            node_alias: node_alias.to_string(),
            fence,
            submitted_at: now,
        });
        if matches!(routing, TriageRouting::DirectDeveloper { .. }) {
            // raw issue body is the developer-derived contract; nothing fabricated
            record.derived_by = Some(DERIVED_BY_DEVELOPER.to_string());
        }
        record.updated_at = now;
        Self::save_record(repo_root, &record)?;

        lease_store.release_lease(&slot_id, Some(node_alias), Some(fence))?;
        Self::append_event(
            repo_root,
            IntakeEvent {
                event: "triage_submitted".to_string(),
                intake_id: intake_id.to_string(),
                issue_number: record.issue_number,
                wake_id: None,
                node_alias: Some(node_alias.to_string()),
                detail: Some(routing_label(&routing)),
                timestamp: now,
            },
        )
    }

    /// Claim the Spec slot (`SPEC-<issue>`). Only claimable after Triage routed to Spec.
    pub fn claim_spec(
        repo_root: &Path,
        intake_id: &str,
        node_alias: &str,
        ttl: impl Into<Option<u64>>,
        now: u64,
    ) -> Result<SlotClaim> {
        let record = Self::load_required(repo_root, intake_id)?;
        if record.closed {
            return Err(VwlError::LedgerError(format!(
                "SLOT_NOT_CLAIMABLE: intake '{intake_id}' is closed"
            )));
        }
        let routed_to_spec = record
            .triage
            .as_ref()
            .is_some_and(|t| matches!(t.routing, TriageRouting::Spec { .. }));
        if !routed_to_spec {
            return Err(VwlError::LedgerError(format!(
                "SLOT_NOT_CLAIMABLE: Spec slot for '{intake_id}' requires Triage routing to Spec first"
            )));
        }
        let slot_id = Self::spec_slot(intake_id);
        let decision = Self::acquire(
            repo_root,
            &slot_id,
            SlotKind::Spec,
            node_alias,
            ttl.into(),
            now,
        )?;
        Self::append_event(
            repo_root,
            IntakeEvent {
                event: "spec_claimed".to_string(),
                intake_id: intake_id.to_string(),
                issue_number: record.issue_number,
                wake_id: None,
                node_alias: Some(node_alias.to_string()),
                detail: Some(format!("fence {}", decision.lease.fencing_token)),
                timestamp: now,
            },
        )?;
        Ok(SlotClaim {
            slot_id,
            node_id: node_alias.to_string(),
            fence: decision.lease.fencing_token,
        })
    }

    /// Submit Spec output. Links every produced task to the issue via [`Self::link_task`].
    pub fn submit_spec(
        repo_root: &Path,
        intake_id: &str,
        node_alias: &str,
        fence: u64,
        task_ids: Vec<String>,
    ) -> Result<()> {
        let slot_id = Self::spec_slot(intake_id);
        let mut record = Self::load_required(repo_root, intake_id)?;
        let lease_store = Self::leases(repo_root);
        check_authority(&lease_store, &slot_id, node_alias, fence)?;

        let routed_to_spec = record
            .triage
            .as_ref()
            .is_some_and(|t| matches!(t.routing, TriageRouting::Spec { .. }));
        if !routed_to_spec {
            return Err(VwlError::LedgerError(format!(
                "SLOT_NOT_CLAIMABLE: Spec slot for '{intake_id}' requires Triage routing to Spec first"
            )));
        }

        let now = unix_now_secs();
        let mut tasks: Vec<String> = task_ids
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        tasks.sort();
        tasks.dedup();

        record.spec = Some(SpecRecord {
            tasks: tasks.clone(),
            node_alias: node_alias.to_string(),
            fence,
            submitted_at: now,
        });
        record.updated_at = now;
        Self::save_record(repo_root, &record)?;
        lease_store.release_lease(&slot_id, Some(node_alias), Some(fence))?;

        // link produced tasks to the issue (lineage is the only membership source)
        for task_id in &tasks {
            Self::link_task(repo_root, intake_id, task_id)?;
        }

        Self::append_event(
            repo_root,
            IntakeEvent {
                event: "spec_submitted".to_string(),
                intake_id: intake_id.to_string(),
                issue_number: record.issue_number,
                wake_id: None,
                node_alias: Some(node_alias.to_string()),
                detail: Some(tasks.join(",")),
                timestamp: now,
            },
        )
    }

    fn acquire(
        repo_root: &Path,
        slot_id: &str,
        slot_kind: SlotKind,
        node_alias: &str,
        ttl: Option<u64>,
        now: u64,
    ) -> Result<crate::claim_lease::LeaseDecision> {
        if node_alias.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "node_alias must be non-empty".to_string(),
            ));
        }
        Self::leases(repo_root)
            .acquire_lease(&ClaimLeaseRequest {
                slot_id: slot_id.to_string(),
                slot_kind,
                owner_node_id: node_alias.to_string(),
                execution_id: None,
                ttl_secs: ttl,
                now,
            })
            .map_err(|err| {
                let msg = err.to_string();
                if msg.contains("CLAIM_CONFLICT") || msg.contains("CLAIM_MISSING") {
                    VwlError::LedgerError(format!(
                        "SLOT_CLAIMED: slot '{slot_id}' is already actively claimed"
                    ))
                } else {
                    err
                }
            })
    }

    // ------------------------------------------------------------- (5) status

    /// Full intake status for `vwl factory status` and `/why`.
    pub fn status(repo_root: &Path, intake_id: &str) -> Result<IntakeStatus> {
        let record = Self::load_required(repo_root, intake_id)?;
        let lease_store = Self::leases(repo_root);

        let triage_slot = Self::triage_slot(intake_id);
        let spec_slot = Self::spec_slot(intake_id);

        let slots = vec![
            slot_status(
                &lease_store,
                &triage_slot,
                SlotKind::Triage,
                record.triage.is_some(),
            )?,
            slot_status(
                &lease_store,
                &spec_slot,
                SlotKind::Spec,
                record.spec.is_some(),
            )?,
        ];

        let stage = if record.closed {
            IntakeStage::Closed
        } else if let Some(spec) = &record.spec {
            IntakeStage::Specified {
                tasks: spec.tasks.clone(),
            }
        } else if slot_active(&lease_store, &spec_slot)? {
            IntakeStage::Specifying
        } else if let Some(triage) = &record.triage {
            IntakeStage::Triaged {
                routing: triage.routing.clone(),
            }
        } else if slot_active(&lease_store, &triage_slot)? {
            IntakeStage::Triaging
        } else {
            IntakeStage::Admitted
        };

        Ok(IntakeStatus { stage, slots })
    }

    // --------------------------------------------------------------- events

    fn append_event(repo_root: &Path, event: IntakeEvent) -> Result<()> {
        let dir = Self::intake_dir(repo_root);
        fs::create_dir_all(&dir)?;
        let line = serde_json::to_string(&event)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(Self::events_path(repo_root))?;
        writeln!(file, "{line}")?;
        file.sync_all()?;
        Ok(())
    }
}

// ------------------------------------------------------------------- helpers

fn issue_number_of(intake_id: &str) -> String {
    intake_id
        .strip_prefix(INTAKE_ID_PREFIX)
        .unwrap_or(intake_id)
        .to_string()
}

fn routing_label(routing: &TriageRouting) -> String {
    match routing {
        TriageRouting::Spec { .. } => "Spec".to_string(),
        TriageRouting::DirectDeveloper { .. } => "DirectDeveloper".to_string(),
        TriageRouting::NeedsHuman { .. } => "NeedsHuman".to_string(),
        TriageRouting::NotActionable { .. } => "NotActionable".to_string(),
    }
}

/// Fenced authority check without depending on wall-clock at submit time.
/// stale fence -> `STALE_FENCE`; non-holder -> `CLAIM_CONFLICT`.
fn check_authority(
    lease_store: &ClaimLeaseStore,
    slot_id: &str,
    node_alias: &str,
    fence: u64,
) -> Result<()> {
    let lease = lease_store.get_lease(slot_id)?.ok_or_else(|| {
        VwlError::LedgerError(format!(
            "CLAIM_MISSING: No active ClaimLease exists for slot '{slot_id}'"
        ))
    })?;

    if lease.released {
        return Err(VwlError::LedgerError(format!(
            "STALE_FENCE: ClaimLease for slot '{slot_id}' at fence {fence} was already released"
        )));
    }
    if fence != lease.fencing_token {
        return Err(VwlError::LedgerError(format!(
            "STALE_FENCE: Submission for slot '{slot_id}' carried fence {fence} but current authoritative fence is {}",
            lease.fencing_token
        )));
    }
    if lease.owner_node_id != node_alias {
        return Err(VwlError::LedgerError(format!(
            "CLAIM_CONFLICT: Slot '{slot_id}' fence {} belongs to '{}', not '{node_alias}'",
            lease.fencing_token, lease.owner_node_id
        )));
    }
    Ok(())
}

fn slot_active(lease_store: &ClaimLeaseStore, slot_id: &str) -> Result<bool> {
    Ok(lease_store.get_lease(slot_id)?.is_some_and(|l| !l.released))
}

fn slot_status(
    lease_store: &ClaimLeaseStore,
    slot_id: &str,
    slot_kind: SlotKind,
    submitted: bool,
) -> Result<IntakeSlotStatus> {
    let lease = lease_store.get_lease(slot_id)?;
    let (state, claimed_by, fence) = if submitted {
        (IntakeSlotState::Submitted, None, None)
    } else if let Some(l) = &lease {
        if !l.released {
            (
                IntakeSlotState::Claimed {
                    node: l.owner_node_id.clone(),
                },
                Some(l.owner_node_id.clone()),
                Some(l.fencing_token),
            )
        } else {
            (IntakeSlotState::Open, None, None)
        }
    } else {
        (IntakeSlotState::Open, None, None)
    };
    Ok(IntakeSlotStatus {
        slot_id: slot_id.to_string(),
        slot_kind,
        state,
        claimed_by,
        fence,
    })
}

struct LockGuard {
    path: PathBuf,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn acquire_lock(path: &Path, owner: &str) -> Result<LockGuard> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => {
            let _ = writeln!(file, "owner={owner}");
            let _ = file.sync_all();
            Ok(LockGuard {
                path: path.to_path_buf(),
            })
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(VwlError::LedgerError(format!(
                "CLAIM_CONFLICT: Atomic CAS contention on '{}'",
                path.display()
            )))
        }
        Err(err) => Err(VwlError::Io(err)),
    }
}

fn read_yaml<T>(path: &Path) -> Result<Option<T>>
where
    T: for<'de> Deserialize<'de>,
{
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path)?;
    let value =
        serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
    Ok(Some(value))
}

fn write_yaml_atomic<T>(target: &Path, value: &T) -> Result<()>
where
    T: Serialize,
{
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let yaml =
        serde_yaml::to_string(value).map_err(|e| VwlError::SerializationError(e.to_string()))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("record");
    let tmp = target.with_file_name(format!(".{file_name}.writing.{nanos}"));
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(yaml.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, target)?;
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
