use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

/// Used by status output to explain what process shutdown does and does not change.
pub const STOP_SURVIVAL_NOTE: &str = "Stopping the local VWL process stops this instance's discovery; durable Node/scope configuration is unchanged and a restarted watcher reconciles before resuming";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NodeOpState {
    #[default]
    ManualOnly,
    ActiveAutonomous,
    PausedDrain,
    PausedNow,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Occupancy {
    #[default]
    Idle,
    Claimed,
    Working,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PauseMode {
    Drain,
    Now,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NodeAutonomyState {
    pub alias: String,
    #[serde(default)]
    pub autonomy_enabled: bool,
    #[serde(default)]
    pub op_state: NodeOpState,
    #[serde(default)]
    pub occupancy: Occupancy,
    #[serde(default)]
    pub updated_at: u64,
}

impl NodeAutonomyState {
    fn default_for_alias(alias: &str) -> Self {
        Self {
            alias: alias.to_string(),
            autonomy_enabled: false,
            op_state: NodeOpState::ManualOnly,
            occupancy: Occupancy::Idle,
            updated_at: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AutonomyAuditEvent {
    seq: u64,
    alias: String,
    action: String,
    autonomy_enabled: bool,
    op_state: NodeOpState,
    occupancy: Occupancy,
    updated_at: u64,
}

struct FileLockGuard {
    lock_path: PathBuf,
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let parent = path.parent().ok_or_else(|| {
        VwlError::InvalidTask(format!(
            "Cannot determine parent directory for '{}'",
            path.display()
        ))
    })?;
    fs::create_dir_all(parent)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = parent.join(format!(
        ".{}.writing.{nanos}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("state")
    ));
    let mut file = fs::File::create(&tmp)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    Ok(())
}

fn acquire_exclusive_lock(lock_path: &Path, owner: &str) -> std::io::Result<FileLockGuard> {
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }

    for _ in 0..20_000 {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_path)
        {
            Ok(mut file) => {
                let _ = writeln!(file, "owner={owner}");
                return Ok(FileLockGuard {
                    lock_path: lock_path.to_path_buf(),
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => thread::yield_now(),
            Err(err) => return Err(err),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::WouldBlock,
        format!(
            "timed out acquiring lock '{}': owner={owner}",
            lock_path.display()
        ),
    ))
}

fn validate_alias(alias: &str) -> Result<&str> {
    let alias = alias.trim();
    if alias.is_empty() {
        return Err(VwlError::InvalidTask(
            "Node alias cannot be empty".to_string(),
        ));
    }
    if alias.contains('\\') || alias.contains('\0') {
        return Err(VwlError::InvalidTask(format!(
            "Invalid node alias '{}': path traversal is not allowed",
            alias
        )));
    }

    let mut components = Path::new(alias).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) if alias != "." && alias != ".." => Ok(alias),
        _ => Err(VwlError::InvalidTask(format!(
            "Invalid node alias '{}': path traversal is not allowed",
            alias
        ))),
    }
}

pub struct AutonomyStore {
    dir: PathBuf,
    events_path: PathBuf,
    lock_path: PathBuf,
}

impl AutonomyStore {
    pub fn new(repo_root: &Path) -> Self {
        let dir = repo_root.join(".vwl").join("nodes").join("autonomy");
        Self {
            events_path: dir.join("events.jsonl"),
            lock_path: dir.join(".autonomy.lock"),
            dir,
        }
    }

    fn state_path(&self, alias: &str) -> Result<PathBuf> {
        let alias = validate_alias(alias)?;
        Ok(self.dir.join(format!("{alias}.yaml")))
    }

    fn load_state(&self, alias: &str) -> Result<NodeAutonomyState> {
        let alias = validate_alias(alias)?;
        let path = self.state_path(alias)?;
        if !path.exists() {
            return Ok(NodeAutonomyState::default_for_alias(alias));
        }

        let raw = fs::read_to_string(path)?;
        let mut state: NodeAutonomyState = serde_yaml::from_str(&raw)
            .map_err(|err| VwlError::SerializationError(err.to_string()))?;
        if state.alias.trim().is_empty() {
            state.alias = alias.to_string();
        }
        Ok(state)
    }

    fn save_state(&self, state: &NodeAutonomyState) -> Result<()> {
        let yaml = serde_yaml::to_string(state)
            .map_err(|err| VwlError::SerializationError(err.to_string()))?;
        let path = self.state_path(&state.alias)?;
        write_atomic(&path, &yaml)
    }

    fn next_event_seq(&self) -> Result<u64> {
        if !self.events_path.exists() {
            return Ok(1);
        }

        let raw = fs::read_to_string(&self.events_path)?;
        let mut last_seq = 0;
        for line in raw.lines().filter(|line| !line.trim().is_empty()) {
            let event: AutonomyAuditEvent = serde_json::from_str(line)
                .map_err(|err| VwlError::SerializationError(err.to_string()))?;
            last_seq = event.seq;
        }
        Ok(last_seq + 1)
    }

    fn append_event(&self, action: &str, state: &NodeAutonomyState) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let event = AutonomyAuditEvent {
            seq: self.next_event_seq()?,
            alias: state.alias.clone(),
            action: action.to_string(),
            autonomy_enabled: state.autonomy_enabled,
            op_state: state.op_state,
            occupancy: state.occupancy,
            updated_at: state.updated_at,
        };
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.events_path)?;
        serde_json::to_writer(&mut file, &event)
            .map_err(|err| VwlError::SerializationError(err.to_string()))?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        Ok(())
    }

    fn update_state<F>(&self, alias: &str, action: &str, update: F) -> Result<NodeAutonomyState>
    where
        F: FnOnce(&mut NodeAutonomyState),
    {
        let alias = validate_alias(alias)?;
        let _guard = acquire_exclusive_lock(&self.lock_path, alias).map_err(VwlError::Io)?;
        let mut state = self.load_state(alias)?;
        update(&mut state);
        state.updated_at = now_epoch_secs();
        self.save_state(&state)?;
        self.append_event(action, &state)?;
        Ok(state)
    }

    pub fn set_autonomy(&self, alias: &str, on: bool) -> Result<NodeAutonomyState> {
        self.update_state(alias, "set_autonomy", |state| {
            state.autonomy_enabled = on;
            state.op_state = match state.op_state {
                NodeOpState::PausedDrain | NodeOpState::PausedNow => state.op_state,
                _ if on => NodeOpState::ActiveAutonomous,
                _ => NodeOpState::ManualOnly,
            };
        })
    }

    pub fn pause(&self, alias: &str, mode: PauseMode) -> Result<NodeAutonomyState> {
        self.update_state(alias, "pause", |state| {
            state.op_state = match mode {
                PauseMode::Drain => NodeOpState::PausedDrain,
                PauseMode::Now => NodeOpState::PausedNow,
            };
        })
    }

    pub fn resume(&self, alias: &str) -> Result<NodeAutonomyState> {
        self.update_state(alias, "resume", |state| {
            state.op_state = if state.autonomy_enabled {
                NodeOpState::ActiveAutonomous
            } else {
                NodeOpState::ManualOnly
            };
        })
    }

    pub fn state(&self, alias: &str) -> Result<NodeAutonomyState> {
        self.load_state(alias)
    }

    pub fn set_occupancy(&self, alias: &str, occupancy: Occupancy) -> Result<NodeAutonomyState> {
        self.update_state(alias, "set_occupancy", |state| {
            state.occupancy = occupancy;
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum AutonomyDenied {
    #[error("accepts only authorized manual requests")]
    ManualOnly,
    #[error("is paused and will not accept new claims")]
    Paused,
    #[error("autonomy alone never discovers work without a matching active scope")]
    NoActiveDemand,
}

pub fn may_claim_autonomously(
    state: NodeOpState,
    has_matching_active_scope: bool,
) -> std::result::Result<(), AutonomyDenied> {
    match state {
        NodeOpState::ManualOnly => Err(AutonomyDenied::ManualOnly),
        NodeOpState::PausedDrain | NodeOpState::PausedNow => Err(AutonomyDenied::Paused),
        NodeOpState::ActiveAutonomous if has_matching_active_scope => Ok(()),
        NodeOpState::ActiveAutonomous => Err(AutonomyDenied::NoActiveDemand),
    }
}

pub fn may_continue_current(state: NodeOpState) -> bool {
    matches!(
        state,
        NodeOpState::ActiveAutonomous | NodeOpState::ManualOnly | NodeOpState::PausedDrain
    )
}

pub fn may_accept_manual(state: NodeOpState) -> bool {
    !matches!(state, NodeOpState::PausedNow)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapacityPolicy {
    #[serde(default = "CapacityPolicy::default_max_concurrent_per_node")]
    pub max_concurrent_per_node: usize,
    #[serde(default = "CapacityPolicy::default_max_concurrent_per_host")]
    pub max_concurrent_per_host: usize,
    #[serde(default)]
    pub role_capacity: BTreeMap<String, usize>,
}

impl CapacityPolicy {
    const fn default_max_concurrent_per_node() -> usize {
        1
    }

    const fn default_max_concurrent_per_host() -> usize {
        2
    }

    fn path(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("factory").join("capacity.yaml")
    }

    pub fn load(repo_root: &Path) -> Result<Self> {
        let path = Self::path(repo_root);
        if !path.exists() {
            return Ok(Self::default());
        }

        let raw = fs::read_to_string(path)?;
        serde_yaml::from_str(&raw).map_err(|err| VwlError::SerializationError(err.to_string()))
    }

    pub fn save(&self, repo_root: &Path) -> Result<PathBuf> {
        let path = Self::path(repo_root);
        let yaml = serde_yaml::to_string(self)
            .map_err(|err| VwlError::SerializationError(err.to_string()))?;
        write_atomic(&path, &yaml)?;
        Ok(path)
    }
}

impl Default for CapacityPolicy {
    fn default() -> Self {
        Self {
            max_concurrent_per_node: Self::default_max_concurrent_per_node(),
            max_concurrent_per_host: Self::default_max_concurrent_per_host(),
            role_capacity: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reservation {
    pub alias: String,
    pub host_id: String,
    pub role: String,
    pub slot_id: String,
    pub reserved_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CapacityDenied {
    #[error("node capacity limit hit for '{alias}' (max {max})")]
    NodeLimit { alias: String, max: usize },
    #[error("host capacity limit hit for '{host_id}' (max {max})")]
    HostLimit { host_id: String, max: usize },
    #[error("role capacity limit hit for '{role}' (max {max})")]
    RoleLimit { role: String, max: usize },
    #[error("invalid capacity input: {0}")]
    InvalidInput(String),
    #[error("capacity store error: {0}")]
    Store(String),
}

pub struct CapacityLedger {
    repo_root: PathBuf,
    dir: PathBuf,
    lock_path: PathBuf,
}

impl CapacityLedger {
    pub fn new(repo_root: &Path) -> Self {
        let dir = repo_root.join(".vwl").join("factory").join("capacity");
        Self {
            repo_root: repo_root.to_path_buf(),
            lock_path: dir.join(".capacity.lock"),
            dir,
        }
    }

    fn reservation_path(&self, slot_id: &str) -> PathBuf {
        let digest = Sha256::digest(slot_id.as_bytes());
        self.dir.join(format!("{}.yaml", hex::encode(digest)))
    }

    fn acquire_lock(&self, owner: &str) -> std::result::Result<FileLockGuard, CapacityDenied> {
        acquire_exclusive_lock(&self.lock_path, owner)
            .map_err(|err| CapacityDenied::Store(err.to_string()))
    }

    fn load_reservation(&self, slot_id: &str) -> Result<Option<Reservation>> {
        let path = self.reservation_path(slot_id);
        if !path.exists() {
            return Ok(None);
        }

        let raw = fs::read_to_string(path)?;
        let reservation = serde_yaml::from_str(&raw)
            .map_err(|err| VwlError::SerializationError(err.to_string()))?;
        Ok(Some(reservation))
    }

    fn save_reservation(&self, reservation: &Reservation) -> Result<()> {
        let yaml = serde_yaml::to_string(reservation)
            .map_err(|err| VwlError::SerializationError(err.to_string()))?;
        write_atomic(&self.reservation_path(&reservation.slot_id), &yaml)
    }

    fn validate_reserve_input(
        alias: &str,
        host_id: &str,
        role: &str,
        slot_id: &str,
    ) -> std::result::Result<(), CapacityDenied> {
        for (label, value) in [
            ("alias", alias),
            ("host_id", host_id),
            ("role", role),
            ("slot_id", slot_id),
        ] {
            if value.trim().is_empty() {
                return Err(CapacityDenied::InvalidInput(format!(
                    "{label} must be non-empty"
                )));
            }
        }
        Ok(())
    }

    pub fn reserve(
        &self,
        alias: &str,
        host_id: &str,
        role: &str,
        slot_id: &str,
    ) -> std::result::Result<Reservation, CapacityDenied> {
        Self::validate_reserve_input(alias, host_id, role, slot_id)?;
        let _guard = self.acquire_lock(slot_id)?;

        if let Some(existing) = self.load_reservation(slot_id).map_err(|err| {
            CapacityDenied::Store(format!("cannot load reservation for '{slot_id}': {err}"))
        })? {
            return Ok(existing);
        }

        let policy = CapacityPolicy::load(&self.repo_root)
            .map_err(|err| CapacityDenied::Store(format!("cannot load capacity policy: {err}")))?;
        let reservations = self
            .list_reservations()
            .map_err(|err| CapacityDenied::Store(format!("cannot list reservations: {err}")))?;

        let node_count = reservations
            .iter()
            .filter(|item| item.alias == alias)
            .count();
        if node_count >= policy.max_concurrent_per_node {
            return Err(CapacityDenied::NodeLimit {
                alias: alias.to_string(),
                max: policy.max_concurrent_per_node,
            });
        }

        let host_count = reservations
            .iter()
            .filter(|item| item.host_id == host_id)
            .count();
        if host_count >= policy.max_concurrent_per_host {
            return Err(CapacityDenied::HostLimit {
                host_id: host_id.to_string(),
                max: policy.max_concurrent_per_host,
            });
        }

        if let Some(limit) = policy.role_capacity.get(role) {
            let role_count = reservations.iter().filter(|item| item.role == role).count();
            if role_count >= *limit {
                return Err(CapacityDenied::RoleLimit {
                    role: role.to_string(),
                    max: *limit,
                });
            }
        }

        let reservation = Reservation {
            alias: alias.to_string(),
            host_id: host_id.to_string(),
            role: role.to_string(),
            slot_id: slot_id.to_string(),
            reserved_at: now_epoch_secs(),
        };
        self.save_reservation(&reservation).map_err(|err| {
            CapacityDenied::Store(format!("cannot save reservation for '{slot_id}': {err}"))
        })?;
        Ok(reservation)
    }

    pub fn release(&self, slot_id: &str) -> Result<()> {
        if slot_id.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "slot_id must be non-empty".to_string(),
            ));
        }

        let _guard = self.acquire_lock(slot_id).map_err(|err| match err {
            CapacityDenied::Store(msg)
            | CapacityDenied::InvalidInput(msg)
            | CapacityDenied::NodeLimit { alias: msg, .. }
            | CapacityDenied::HostLimit { host_id: msg, .. }
            | CapacityDenied::RoleLimit { role: msg, .. } => VwlError::LedgerError(msg),
        })?;
        let path = self.reservation_path(slot_id);
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub fn list_reservations(&self) -> Result<Vec<Reservation>> {
        let mut reservations = Vec::new();
        if !self.dir.exists() {
            return Ok(reservations);
        }

        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
                continue;
            }
            let raw = fs::read_to_string(&path)?;
            let reservation: Reservation = serde_yaml::from_str(&raw)
                .map_err(|err| VwlError::SerializationError(err.to_string()))?;
            reservations.push(reservation);
        }

        reservations.sort_by(|left, right| left.slot_id.cmp(&right.slot_id));
        Ok(reservations)
    }
}
