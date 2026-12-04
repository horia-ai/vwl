use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Authoritative VWL slot types governed by atomic ClaimLease semantics (Section 189).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SlotKind {
    TriageSlot,
    SpecSlot,
    WorkUnit,
    ValidationSlot,
    CompositionSlot,
    RepairSlot,
    Triage,
    Spec,
    Developer,
    Composition,
}

impl SlotKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SlotKind::TriageSlot => "TRIAGE_SLOT",
            SlotKind::SpecSlot => "SPEC_SLOT",
            SlotKind::WorkUnit => "WORK_UNIT",
            SlotKind::ValidationSlot => "VALIDATION_SLOT",
            SlotKind::CompositionSlot => "COMPOSITION_SLOT",
            SlotKind::RepairSlot => "REPAIR_SLOT",
            SlotKind::Triage => "TRIAGE",
            SlotKind::Spec => "SPEC",
            SlotKind::Developer => "DEVELOPER",
            SlotKind::Composition => "COMPOSITION",
        }
    }
}

impl fmt::Display for SlotKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Fenced atomic lease granting temporary authoritative ownership over a single slot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClaimLease {
    pub slot_id: String,
    pub slot_kind: SlotKind,
    pub owner_node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    pub fencing_token: u64,
    pub acquired_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    #[serde(default)]
    pub released: bool,
}

impl ClaimLease {
    pub fn is_active(&self, now: u64) -> bool {
        if self.released {
            return false;
        }
        match self.expires_at {
            Some(exp) => now < exp,
            None => true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ClaimLeaseRequest {
    pub slot_id: String,
    pub slot_kind: SlotKind,
    pub owner_node_id: String,
    pub execution_id: Option<String>,
    pub ttl_secs: Option<u64>,
    pub now: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseDecision {
    pub lease: ClaimLease,
}

struct CasLockGuard {
    lock_path: PathBuf,
}

impl Drop for CasLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

/// Atomic filesystem CAS store for ClaimLeases and monotonic fencing tokens under `.vwl/leases/`.
pub struct ClaimLeaseStore {
    leases_dir: PathBuf,
}

impl ClaimLeaseStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            leases_dir: repo_root.join(".vwl").join("leases"),
        }
    }

    fn safe_id(slot_id: &str) -> String {
        slot_id.replace(['/', '\\', ':', ' '], "_")
    }

    fn lease_path(&self, slot_id: &str) -> PathBuf {
        self.leases_dir
            .join(format!("{}.yaml", Self::safe_id(slot_id)))
    }

    fn acquire_cas_lock(&self, slot_id: &str, owner: &str) -> Result<CasLockGuard> {
        fs::create_dir_all(&self.leases_dir)?;
        let lock_path = self
            .leases_dir
            .join(format!("{}.cas.lock", Self::safe_id(slot_id)));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "owner={}", owner);
                Ok(CasLockGuard { lock_path })
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(VwlError::LedgerError(format!(
                    "CLAIM_CONFLICT: Atomic CAS contention on slot '{}' (requested by '{}')",
                    slot_id, owner
                )))
            }
            Err(e) => Err(VwlError::Io(e)),
        }
    }

    fn write_lease_atomic(&self, lease: &ClaimLease) -> Result<()> {
        let path = self.lease_path(&lease.slot_id);
        let yaml = serde_yaml::to_string(lease)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp = self.leases_dir.join(format!(
            ".{}.writing.{}",
            Self::safe_id(&lease.slot_id),
            nanos
        ));
        let mut f = fs::File::create(&tmp)?;
        f.write_all(yaml.as_bytes())?;
        f.sync_all()?;
        fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn get_lease(&self, slot_id: &str) -> Result<Option<ClaimLease>> {
        let path = self.lease_path(slot_id);
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path)?;
        let lease: ClaimLease =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        Ok(Some(lease))
    }

    pub fn acquire_lease(&self, req: &ClaimLeaseRequest) -> Result<LeaseDecision> {
        if req.slot_id.trim().is_empty() || req.owner_node_id.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "ClaimLease slot_id and owner_node_id must be non-empty".to_string(),
            ));
        }

        let _guard = self.acquire_cas_lock(&req.slot_id, &req.owner_node_id)?;
        let existing = self.get_lease(&req.slot_id)?;

        if let Some(ref cur) = existing {
            if cur.is_active(req.now) && cur.owner_node_id != req.owner_node_id {
                return Err(VwlError::LedgerError(format!(
                    "CLAIM_CONFLICT: Slot '{}' actively held by '{}' at fence {}",
                    req.slot_id, cur.owner_node_id, cur.fencing_token
                )));
            }
        }

        let next_fence = existing.as_ref().map_or(1, |c| c.fencing_token + 1);
        let expires_at = req.ttl_secs.map(|ttl| req.now.saturating_add(ttl));

        let lease = ClaimLease {
            slot_id: req.slot_id.clone(),
            slot_kind: req.slot_kind,
            owner_node_id: req.owner_node_id.clone(),
            execution_id: req.execution_id.clone(),
            fencing_token: next_fence,
            acquired_at: req.now,
            expires_at,
            released: false,
        };
        self.write_lease_atomic(&lease)?;
        Ok(LeaseDecision { lease })
    }

    pub fn validate_authority(
        &self,
        slot_id: &str,
        owner_node_id: &str,
        fencing_token: u64,
        now: u64,
    ) -> Result<ClaimLease> {
        let lease = self.get_lease(slot_id)?.ok_or_else(|| {
            VwlError::LedgerError(format!(
                "CLAIM_MISSING: No active ClaimLease exists for slot '{}'",
                slot_id
            ))
        })?;

        if fencing_token != lease.fencing_token {
            return Err(VwlError::LedgerError(format!(
                "STALE_FENCE: Submission for slot '{}' carried fence {} but current authoritative fence is {}",
                slot_id, fencing_token, lease.fencing_token
            )));
        }

        if lease.released {
            return Err(VwlError::LedgerError(format!(
                "STALE_FENCE: ClaimLease for slot '{}' at fence {} was already released",
                slot_id, fencing_token
            )));
        }

        if !lease.is_active(now) {
            return Err(VwlError::LedgerError(format!(
                "STALE_FENCE: ClaimLease for slot '{}' at fence {} has expired",
                slot_id, fencing_token
            )));
        }

        if lease.owner_node_id != owner_node_id {
            return Err(VwlError::LedgerError(format!(
                "CLAIM_CONFLICT: Slot '{}' fence {} belongs to '{}', not '{}'",
                slot_id, fencing_token, lease.owner_node_id, owner_node_id
            )));
        }

        Ok(lease)
    }

    pub fn release_lease(
        &self,
        slot_id: &str,
        expected_owner: Option<&str>,
        expected_fence: Option<u64>,
    ) -> Result<()> {
        let owner_label = expected_owner.unwrap_or("system");
        let _guard = self.acquire_cas_lock(slot_id, owner_label)?;
        let Some(mut lease) = self.get_lease(slot_id)? else {
            return Ok(());
        };

        if let Some(exp_owner) = expected_owner {
            if lease.owner_node_id != exp_owner {
                return Err(VwlError::LedgerError(format!(
                    "CLAIM_CONFLICT: Cannot release slot '{}' owned by '{}' as '{}'",
                    slot_id, lease.owner_node_id, exp_owner
                )));
            }
        }

        if let Some(exp_fence) = expected_fence {
            if lease.fencing_token != exp_fence {
                return Err(VwlError::LedgerError(format!(
                    "STALE_FENCE: Cannot release slot '{}' with stale fence {} (current {})",
                    slot_id, exp_fence, lease.fencing_token
                )));
            }
        }

        lease.released = true;
        self.write_lease_atomic(&lease)?;
        Ok(())
    }

    pub fn list_leases(&self) -> Result<Vec<ClaimLease>> {
        let mut leases = Vec::new();
        if self.leases_dir.exists() {
            for entry in fs::read_dir(&self.leases_dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let lease: ClaimLease = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    leases.push(lease);
                }
            }
        }
        leases.sort_by(|a, b| a.slot_id.cmp(&b.slot_id));
        Ok(leases)
    }
}
