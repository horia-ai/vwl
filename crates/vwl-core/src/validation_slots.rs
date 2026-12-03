use crate::claim_lease::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind};
use crate::error::{Result, VwlError};
use crate::independence::{IndependencePolicy, NodeHostInfo};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ValidationVerdict {
    Confirmed,
    Rejected,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AssuranceLevel {
    SelfValidated,
    SameHostIndependentNode,
    Independent,
    Pending,
}

impl AssuranceLevel {
    pub fn describe(&self) -> &'static str {
        match self {
            Self::SelfValidated => {
                "This candidate does not have independent validation; only the author node or a non-independent validator has submitted."
            }
            Self::SameHostIndependentNode => {
                "This candidate does not have independent validation; submitted validators are different nodes but share a host, account, or trust domain boundary with the developer."
            }
            Self::Independent => {
                "This candidate has independent validation from a validator on a different host, account, and trust domain."
            }
            Self::Pending => "Validation assurance is pending because no validation slot has been submitted yet.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotClaim {
    pub slot_id: String,
    pub node_id: String,
    pub fence: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum SlotState {
    Open,
    Claimed {
        node: String,
    },
    Submitted {
        node: String,
        verdict: ValidationVerdict,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlotStatusEntry {
    pub id: String,
    pub state: SlotState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlotStatus {
    pub slots: Vec<SlotStatusEntry>,
    pub assurance: AssuranceLevel,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ValidationSlotLedger {
    candidate_sha: String,
    task_id: String,
    required: usize,
    slots: Vec<ValidationSlotRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    developer: Option<NodeHostInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ValidationSlotRecord {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claim: Option<ClaimRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    submission: Option<SubmissionRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct ClaimRecord {
    node: NodeHostInfo,
    fence: u64,
    claimed_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct SubmissionRecord {
    node: NodeHostInfo,
    fence: u64,
    verdict: ValidationVerdict,
    submitted_at: u64,
}

struct CandidateLockGuard {
    lock_path: PathBuf,
}

impl Drop for CandidateLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

struct ValidationSlotStore {
    dir: PathBuf,
    leases: ClaimLeaseStore,
}

pub struct ValidationSlotSet;

impl ValidationSlotSet {
    pub fn create(
        repo_root: &Path,
        candidate_sha: &str,
        task_id: &str,
        required: usize,
    ) -> Result<Vec<String>> {
        validate_candidate_sha(candidate_sha)?;
        if task_id.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "Validation slot task_id must be non-empty".to_string(),
            ));
        }
        if required == 0 {
            return Err(VwlError::InvalidTask(
                "Validation slot required count must be at least 1".to_string(),
            ));
        }

        let store = ValidationSlotStore::new(repo_root);
        let _guard = store.acquire_candidate_lock(candidate_sha, "create")?;

        if let Some(existing) = store.load(candidate_sha)? {
            return Ok(existing.slot_ids());
        }

        let slot_ids = make_slot_ids(candidate_sha, required);
        store.ensure_slot_id_uniqueness(candidate_sha, &slot_ids)?;

        let ledger = ValidationSlotLedger {
            candidate_sha: candidate_sha.to_string(),
            task_id: task_id.to_string(),
            required,
            slots: slot_ids
                .iter()
                .map(|id| ValidationSlotRecord {
                    id: id.clone(),
                    claim: None,
                    submission: None,
                })
                .collect(),
            developer: None,
        };
        store.write(&ledger)?;
        Ok(slot_ids)
    }

    pub fn claim(
        repo_root: &Path,
        slot_id: &str,
        node: &NodeHostInfo,
        developer: &NodeHostInfo,
        policy: IndependencePolicy,
        ttl_secs: Option<u64>,
        now: u64,
    ) -> Result<SlotClaim> {
        if slot_id.trim().is_empty()
            || node.node_id.trim().is_empty()
            || developer.node_id.trim().is_empty()
        {
            return Err(VwlError::InvalidTask(
                "Validation slot claim requires non-empty slot_id, node_id, and developer node_id"
                    .to_string(),
            ));
        }

        policy
            .check(developer, node)
            .map_err(VwlError::LedgerError)?;

        let store = ValidationSlotStore::new(repo_root);
        let candidate_sha = store.find_candidate_sha_for_slot(slot_id)?;
        let _guard = store.acquire_candidate_lock(&candidate_sha, &node.node_id)?;

        let mut ledger = store.load_required(&candidate_sha)?;
        bind_or_validate_developer(&mut ledger, developer)?;
        reject_duplicate_node_claim(&store, &ledger, slot_id, &node.node_id, now)?;

        let slot = ledger.slot_mut(slot_id)?;
        if let Some(submission) = &slot.submission {
            return Err(VwlError::LedgerError(format!(
                "SLOT_CLAIMED: Validation slot '{}' already has a submitted verdict from '{}'",
                slot_id, submission.node.node_id
            )));
        }

        let decision = match store.leases.acquire_lease(&ClaimLeaseRequest {
            slot_id: slot_id.to_string(),
            slot_kind: SlotKind::ValidationSlot,
            owner_node_id: node.node_id.clone(),
            execution_id: Some(format!("VAL-CLAIM-{}", now)),
            ttl_secs,
            now,
        }) {
            Ok(decision) => decision,
            Err(err) if err.to_string().contains("CLAIM_CONFLICT") => {
                return Err(VwlError::LedgerError(format!(
                    "SLOT_CLAIMED: Validation slot '{}' is already actively claimed by another node",
                    slot_id
                )));
            }
            Err(err) => return Err(err),
        };

        let fence = decision.lease.fencing_token;
        slot.claim = Some(ClaimRecord {
            node: node.clone(),
            fence,
            claimed_at: now,
            expires_at: decision.lease.expires_at,
        });

        if let Err(err) = store.write(&ledger) {
            let _ = store
                .leases
                .release_lease(slot_id, Some(&node.node_id), Some(fence));
            return Err(err);
        }

        Ok(SlotClaim {
            slot_id: slot_id.to_string(),
            node_id: node.node_id.clone(),
            fence,
        })
    }
}

pub fn submit(
    repo_root: &Path,
    slot_id: &str,
    node_id: &str,
    fence: u64,
    verdict: ValidationVerdict,
    now: u64,
) -> Result<()> {
    if slot_id.trim().is_empty() || node_id.trim().is_empty() {
        return Err(VwlError::InvalidTask(
            "Validation slot submission requires non-empty slot_id and node_id".to_string(),
        ));
    }

    let store = ValidationSlotStore::new(repo_root);
    let candidate_sha = store.find_candidate_sha_for_slot(slot_id)?;
    let _guard = store.acquire_candidate_lock(&candidate_sha, node_id)?;
    let mut ledger = store.load_required(&candidate_sha)?;
    let slot = ledger.slot_mut(slot_id)?;

    if let Some(existing) = &slot.submission {
        if existing.node.node_id == node_id
            && existing.fence == fence
            && existing.verdict == verdict
        {
            return Ok(());
        }
        return Err(VwlError::LedgerError(format!(
            "STALE_FENCE: Validation slot '{}' already has a recorded submission at fence {}",
            slot_id, existing.fence
        )));
    }

    let lease = store
        .leases
        .get_lease(slot_id)?
        .ok_or_else(|| stale_fence(slot_id, "no active validation slot lease exists"))?;

    if lease.released {
        return Err(stale_fence(
            slot_id,
            &format!(
                "lease at fence {} was already released",
                lease.fencing_token
            ),
        ));
    }
    if !lease.is_active(now) {
        return Err(stale_fence(
            slot_id,
            &format!("lease at fence {} has expired", lease.fencing_token),
        ));
    }
    if lease.owner_node_id != node_id {
        return Err(stale_fence(
            slot_id,
            &format!(
                "submission node '{}' does not match active lease owner '{}'",
                node_id, lease.owner_node_id
            ),
        ));
    }
    if lease.fencing_token != fence {
        return Err(stale_fence(
            slot_id,
            &format!(
                "submission fence {} does not match active fence {}",
                fence, lease.fencing_token
            ),
        ));
    }

    let claim = slot
        .claim
        .as_ref()
        .ok_or_else(|| stale_fence(slot_id, "submission is missing persisted claim metadata"))?;
    if claim.node.node_id != node_id || claim.fence != fence {
        return Err(stale_fence(
            slot_id,
            "submission does not match the current persisted claim owner/fence",
        ));
    }

    slot.submission = Some(SubmissionRecord {
        node: claim.node.clone(),
        fence,
        verdict,
        submitted_at: now,
    });
    slot.claim = None;
    store.write(&ledger)?;
    let _ = store
        .leases
        .release_lease(slot_id, Some(node_id), Some(fence));
    Ok(())
}

pub fn status(repo_root: &Path, candidate_sha: &str) -> Result<SlotStatus> {
    validate_candidate_sha(candidate_sha)?;
    let store = ValidationSlotStore::new(repo_root);
    let ledger = store.load_required(candidate_sha)?;
    let now = unix_now_secs();

    let mut slots = Vec::with_capacity(ledger.slots.len());
    for slot in &ledger.slots {
        let state = if let Some(submission) = &slot.submission {
            SlotState::Submitted {
                node: submission.node.node_id.clone(),
                verdict: submission.verdict,
            }
        } else if let Some(lease) = store.leases.get_lease(&slot.id)? {
            if lease.is_active(now) && !lease.released {
                SlotState::Claimed {
                    node: lease.owner_node_id,
                }
            } else {
                SlotState::Open
            }
        } else {
            SlotState::Open
        };

        slots.push(SlotStatusEntry {
            id: slot.id.clone(),
            state,
        });
    }

    Ok(SlotStatus {
        assurance: ledger.assurance(),
        slots,
    })
}

impl ValidationSlotLedger {
    fn slot_ids(&self) -> Vec<String> {
        self.slots.iter().map(|slot| slot.id.clone()).collect()
    }

    fn slot_mut(&mut self, slot_id: &str) -> Result<&mut ValidationSlotRecord> {
        self.slots
            .iter_mut()
            .find(|slot| slot.id == slot_id)
            .ok_or_else(|| VwlError::InvalidTask(format!("Unknown validation slot '{}'", slot_id)))
    }

    fn assurance(&self) -> AssuranceLevel {
        let submitted: Vec<&SubmissionRecord> = self
            .slots
            .iter()
            .filter_map(|slot| slot.submission.as_ref())
            .collect();
        if submitted.is_empty() {
            return AssuranceLevel::Pending;
        }

        let Some(developer) = self.developer.as_ref() else {
            return AssuranceLevel::SelfValidated;
        };

        if submitted
            .iter()
            .any(|submission| submission.node.node_id == developer.node_id)
        {
            return AssuranceLevel::SelfValidated;
        }

        if submitted
            .iter()
            .any(|submission| fully_independent(developer, &submission.node))
        {
            return AssuranceLevel::Independent;
        }

        if submitted
            .iter()
            .all(|submission| shares_host_account_or_domain(developer, &submission.node))
        {
            return AssuranceLevel::SameHostIndependentNode;
        }

        AssuranceLevel::SelfValidated
    }
}

impl ValidationSlotStore {
    fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root
                .join(".vwl")
                .join("ledger")
                .join("validation_slots"),
            leases: ClaimLeaseStore::new(repo_root),
        }
    }

    fn candidate_path(&self, candidate_sha: &str) -> PathBuf {
        self.dir.join(format!("{candidate_sha}.yaml"))
    }

    fn acquire_candidate_lock(
        &self,
        candidate_sha: &str,
        owner: &str,
    ) -> Result<CandidateLockGuard> {
        fs::create_dir_all(&self.dir)?;
        let lock_path = self.dir.join(format!("{candidate_sha}.cas.lock"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                let _ = writeln!(file, "owner={owner}");
                Ok(CandidateLockGuard { lock_path })
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(VwlError::LedgerError(format!(
                    "CLAIM_CONFLICT: Atomic CAS contention on validation slot set '{}' (requested by '{}')",
                    candidate_sha, owner
                )))
            }
            Err(err) => Err(VwlError::Io(err)),
        }
    }

    fn load(&self, candidate_sha: &str) -> Result<Option<ValidationSlotLedger>> {
        let path = self.candidate_path(candidate_sha);
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path)?;
        let ledger = serde_yaml::from_str(&raw)
            .map_err(|err| VwlError::SerializationError(err.to_string()))?;
        Ok(Some(ledger))
    }

    fn load_required(&self, candidate_sha: &str) -> Result<ValidationSlotLedger> {
        self.load(candidate_sha)?.ok_or_else(|| {
            VwlError::InvalidTask(format!(
                "No validation slot ledger exists for candidate '{}'",
                candidate_sha
            ))
        })
    }

    fn write(&self, ledger: &ValidationSlotLedger) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let yaml = serde_yaml::to_string(ledger)
            .map_err(|err| VwlError::SerializationError(err.to_string()))?;
        let path = self.candidate_path(&ledger.candidate_sha);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp = self
            .dir
            .join(format!(".{}.writing.{}", ledger.candidate_sha, nanos));
        let mut file = fs::File::create(&tmp)?;
        file.write_all(yaml.as_bytes())?;
        file.sync_all()?;
        fs::rename(tmp, path)?;
        Ok(())
    }

    fn find_candidate_sha_for_slot(&self, slot_id: &str) -> Result<String> {
        let mut found = None::<String>;
        if !self.dir.exists() {
            return Err(VwlError::InvalidTask(format!(
                "Unknown validation slot '{}'",
                slot_id
            )));
        }

        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
                continue;
            }
            let raw = fs::read_to_string(&path)?;
            let ledger: ValidationSlotLedger = serde_yaml::from_str(&raw)
                .map_err(|err| VwlError::SerializationError(err.to_string()))?;
            if ledger.slots.iter().any(|slot| slot.id == slot_id) {
                if found.is_some() {
                    return Err(VwlError::LedgerError(format!(
                        "SLOT_ID_COLLISION: Validation slot id '{}' resolves to multiple candidates",
                        slot_id
                    )));
                }
                found = Some(ledger.candidate_sha);
            }
        }

        found.ok_or_else(|| VwlError::InvalidTask(format!("Unknown validation slot '{}'", slot_id)))
    }

    fn ensure_slot_id_uniqueness(&self, candidate_sha: &str, slot_ids: &[String]) -> Result<()> {
        if !self.dir.exists() {
            return Ok(());
        }

        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
                continue;
            }
            let raw = fs::read_to_string(&path)?;
            let ledger: ValidationSlotLedger = serde_yaml::from_str(&raw)
                .map_err(|err| VwlError::SerializationError(err.to_string()))?;
            if ledger.candidate_sha == candidate_sha {
                continue;
            }

            for slot in &ledger.slots {
                if slot_ids
                    .iter()
                    .any(|candidate_slot| candidate_slot == &slot.id)
                {
                    return Err(VwlError::LedgerError(format!(
                        "SLOT_ID_COLLISION: Validation slot '{}' would collide with candidate '{}'",
                        slot.id, ledger.candidate_sha
                    )));
                }
            }
        }

        Ok(())
    }
}

fn bind_or_validate_developer(
    ledger: &mut ValidationSlotLedger,
    developer: &NodeHostInfo,
) -> Result<()> {
    match &ledger.developer {
        Some(existing) if existing != developer => Err(VwlError::InvalidTask(format!(
            "Validation slot set for candidate '{}' is already bound to developer node '{}'",
            ledger.candidate_sha, existing.node_id
        ))),
        Some(_) => Ok(()),
        None => {
            ledger.developer = Some(developer.clone());
            Ok(())
        }
    }
}

fn reject_duplicate_node_claim(
    store: &ValidationSlotStore,
    ledger: &ValidationSlotLedger,
    slot_id: &str,
    node_id: &str,
    now: u64,
) -> Result<()> {
    for slot in &ledger.slots {
        if slot.id != slot_id {
            if let Some(submission) = &slot.submission {
                if submission.node.node_id == node_id {
                    return Err(VwlError::LedgerError(format!(
                        "SLOT_DUPLICATE_NODE: Node '{}' already submitted validation slot '{}' for candidate '{}'",
                        node_id, slot.id, ledger.candidate_sha
                    )));
                }
            }
        }

        if let Some(lease) = store.leases.get_lease(&slot.id)? {
            if !lease.released && lease.is_active(now) {
                if slot.id == slot_id && lease.owner_node_id != node_id {
                    return Err(VwlError::LedgerError(format!(
                        "SLOT_CLAIMED: Validation slot '{}' is already actively claimed by '{}'",
                        slot.id, lease.owner_node_id
                    )));
                }

                if slot.id != slot_id && lease.owner_node_id == node_id {
                    return Err(VwlError::LedgerError(format!(
                        "SLOT_DUPLICATE_NODE: Node '{}' already holds validation slot '{}' for candidate '{}'",
                        node_id, slot.id, ledger.candidate_sha
                    )));
                }
            }
        }
    }

    Ok(())
}

fn make_slot_ids(candidate_sha: &str, required: usize) -> Vec<String> {
    let prefix: String = candidate_sha.chars().take(12).collect();
    (1..=required)
        .map(|index| format!("VAL-{prefix}-{index}"))
        .collect()
}

fn validate_candidate_sha(candidate_sha: &str) -> Result<()> {
    if candidate_sha.trim().is_empty()
        || candidate_sha.contains('/')
        || candidate_sha.contains("..")
    {
        return Err(VwlError::InvalidTask(format!(
            "Invalid candidate sha '{}'",
            candidate_sha
        )));
    }
    if candidate_sha.chars().count() < 12 {
        return Err(VwlError::InvalidTask(format!(
            "Candidate sha '{}' must be at least 12 characters to create validation slots",
            candidate_sha
        )));
    }
    Ok(())
}

fn stale_fence(slot_id: &str, detail: &str) -> VwlError {
    VwlError::LedgerError(format!(
        "STALE_FENCE: Validation slot '{}' {}",
        slot_id, detail
    ))
}

fn shares_host_account_or_domain(developer: &NodeHostInfo, validator: &NodeHostInfo) -> bool {
    match (&developer.host, &validator.host) {
        (Some(developer_host), Some(validator_host)) => {
            developer_host.host_id == validator_host.host_id
                || developer_host.os_account == validator_host.os_account
                || developer_host.trust_domain == validator_host.trust_domain
        }
        _ => false,
    }
}

fn fully_independent(developer: &NodeHostInfo, validator: &NodeHostInfo) -> bool {
    match (&developer.host, &validator.host) {
        (Some(developer_host), Some(validator_host)) => {
            developer_host.host_id != validator_host.host_id
                && developer_host.os_account != validator_host.os_account
                && developer_host.trust_domain != validator_host.trust_domain
        }
        _ => false,
    }
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
