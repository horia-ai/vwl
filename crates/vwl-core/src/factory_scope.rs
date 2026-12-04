use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread::yield_now;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScopeSelector {
    Issue(u64),
    Milestone(String),
    Project(String),
    WorkUnit(String),
}

impl ScopeSelector {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(VwlError::InvalidTask(
                "Scope selector cannot be empty".to_string(),
            ));
        }

        let (keyword, value) = if let Some((head, tail)) = trimmed.split_once(':') {
            if head.chars().any(char::is_whitespace) {
                let mut parts = trimmed.splitn(2, char::is_whitespace);
                let keyword = parts.next().unwrap_or_default();
                let value = parts.next().unwrap_or_default().trim();
                (keyword, value)
            } else {
                (head.trim(), tail.trim())
            }
        } else {
            let mut parts = trimmed.splitn(2, char::is_whitespace);
            let keyword = parts.next().unwrap_or_default();
            let value = parts.next().unwrap_or_default().trim();
            (keyword, value)
        };

        let normalized = keyword.trim().to_ascii_lowercase();
        let value = value.trim();

        if value.is_empty() {
            return Err(VwlError::InvalidTask(format!(
                "Invalid scope selector '{}'",
                raw
            )));
        }

        match normalized.as_str() {
            "issue" => {
                let issue = value.trim_start_matches('#').parse::<u64>().map_err(|_| {
                    VwlError::InvalidTask(format!("Invalid issue selector '{}'", raw))
                })?;
                Ok(Self::Issue(issue))
            }
            "milestone" => Ok(Self::Milestone(value.trim_start_matches('#').to_string())),
            "project" => Ok(Self::Project(value.trim_start_matches('#').to_string())),
            "wu" | "workunit" | "work-unit" => {
                Ok(Self::WorkUnit(value.trim_start_matches('#').to_string()))
            }
            _ => Err(VwlError::InvalidTask(format!(
                "Unknown scope selector '{}'",
                raw
            ))),
        }
    }

    pub fn canonical_key(&self) -> String {
        match self {
            Self::Issue(issue) => format!("issue:{issue}"),
            Self::Milestone(name) => format!("milestone:{name}"),
            Self::Project(name) => format!("project:{name}"),
            Self::WorkUnit(id) => format!("wu:{id}"),
        }
    }
}

impl fmt::Display for ScopeSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Issue(issue) => write!(f, "issue #{issue}"),
            Self::Milestone(name) => write!(f, "milestone {name}"),
            Self::Project(name) => write!(f, "project {name}"),
            Self::WorkUnit(id) => write!(f, "wu {id}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Lineage {
    #[serde(default)]
    pub task_issue: BTreeMap<String, u64>,
    #[serde(default)]
    pub issue_milestone: BTreeMap<u64, String>,
    #[serde(default)]
    pub task_project: String,
    #[serde(default)]
    pub descendants: BTreeMap<String, Vec<String>>,
}

pub fn admits(selector: &ScopeSelector, task_id: &str, lineage: &Lineage) -> bool {
    match selector {
        ScopeSelector::Issue(issue) => lineage.task_issue.get(task_id).copied() == Some(*issue),
        ScopeSelector::Milestone(milestone) => lineage
            .task_issue
            .get(task_id)
            .and_then(|issue| lineage.issue_milestone.get(issue))
            .is_some_and(|current| current == milestone),
        ScopeSelector::Project(project) => lineage.task_project == *project,
        ScopeSelector::WorkUnit(root) => admits_work_unit(root, task_id, lineage),
    }
}

fn admits_work_unit(root: &str, task_id: &str, lineage: &Lineage) -> bool {
    let mut stack = vec![root.to_string()];
    let mut visited = BTreeSet::new();

    while let Some(current) = stack.pop() {
        if current == task_id {
            return true;
        }

        if !visited.insert(current.clone()) {
            continue;
        }

        if let Some(children) = lineage.descendants.get(&current) {
            stack.extend(children.iter().cloned());
        }
    }

    false
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ScopeState {
    Active,
    Paused,
    Completed,
    Unknown,
}

impl ScopeState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
            Self::Unknown => "Unknown",
        }
    }
}

impl fmt::Display for ScopeState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NewAutonomousClaims {
    Open,
    Closed,
}

impl NewAutonomousClaims {
    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Closed => "Closed",
        }
    }
}

impl fmt::Display for NewAutonomousClaims {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScopeRecord {
    pub scope_key: String,
    pub state: ScopeState,
    pub since_seq: u64,
    #[serde(default)]
    pub in_flight: Vec<String>,
    #[serde(default)]
    pub actor: String,
    pub updated_at: u64,
}

impl ScopeRecord {
    fn selector(&self) -> Result<ScopeSelector> {
        ScopeSelector::parse(&self.scope_key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeStatus {
    pub state: ScopeState,
    pub since_seq: u64,
    pub new_autonomous_claims: NewAutonomousClaims,
    pub in_flight: Vec<String>,
}

impl ScopeStatus {
    fn from_record(record: Option<ScopeRecord>) -> Self {
        if let Some(record) = record {
            let new_autonomous_claims = match record.state {
                ScopeState::Active => NewAutonomousClaims::Open,
                ScopeState::Paused | ScopeState::Completed | ScopeState::Unknown => {
                    NewAutonomousClaims::Closed
                }
            };
            Self {
                state: record.state,
                since_seq: record.since_seq,
                new_autonomous_claims,
                in_flight: record.in_flight,
            }
        } else {
            Self {
                state: ScopeState::Unknown,
                since_seq: 0,
                new_autonomous_claims: NewAutonomousClaims::Closed,
                in_flight: Vec::new(),
            }
        }
    }
}

impl fmt::Display for ScopeStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "state: {}, since seq: {}, new autonomous claims: {}",
            self.state, self.since_seq, self.new_autonomous_claims
        )?;
        if !self.in_flight.is_empty() {
            write!(f, ", in flight: {}", self.in_flight.join(", "))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdmittedBy {
    pub scope_key: String,
    pub seq: u64,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum ScopeAction {
    Start,
    Pause,
    Resume,
}

struct LockGuard {
    path: PathBuf,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Debug, Serialize)]
struct ScopeEvent<'a> {
    seq: u64,
    scope_key: &'a str,
    action: ScopeAction,
    actor: &'a str,
    timestamp: u64,
}

#[derive(Debug, Deserialize)]
struct FactoryConfig {
    #[serde(default)]
    default_scope: Option<String>,
}

pub struct ScopeStore {
    factory_dir: PathBuf,
    scopes_dir: PathBuf,
}

impl ScopeStore {
    pub fn new(repo_root: &Path) -> Self {
        let factory_dir = repo_root.join(".vwl").join("factory");
        let scopes_dir = factory_dir.join("scopes");
        Self {
            factory_dir,
            scopes_dir,
        }
    }

    pub fn resolve_default(repo_root: &Path) -> Result<ScopeSelector> {
        let path = repo_root.join(".vwl").join("factory").join("config.yaml");
        if !path.exists() {
            return Err(VwlError::LedgerError(
                "SCOPE_DEFAULT_MISSING: pass an explicit selector".to_string(),
            ));
        }

        let raw = fs::read_to_string(path)?;
        let config: FactoryConfig =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let default_scope = config.default_scope.ok_or_else(|| {
            VwlError::LedgerError("SCOPE_DEFAULT_MISSING: pass an explicit selector".to_string())
        })?;

        if default_scope.trim().is_empty() {
            return Err(VwlError::LedgerError(
                "SCOPE_DEFAULT_MISSING: pass an explicit selector".to_string(),
            ));
        }

        ScopeSelector::parse(&default_scope)
    }

    pub fn start(&self, selector: &ScopeSelector, actor: &str) -> Result<ScopeRecord> {
        let scope_key = selector.canonical_key();
        let _scope_guard = self.acquire_scope_lock(&scope_key, actor)?;
        let _store_guard = self.acquire_store_lock(actor)?;
        self.ensure_dirs()?;

        if let Some(record) = self.read_record(&scope_key)? {
            if record.state == ScopeState::Active {
                return Ok(record);
            }
        }

        self.persist_transition(&scope_key, actor, ScopeAction::Start, ScopeState::Active)
    }

    pub fn pause(&self, selector: &ScopeSelector, actor: &str) -> Result<ScopeRecord> {
        let scope_key = selector.canonical_key();
        let _store_guard = self.acquire_store_lock(actor)?;
        self.ensure_dirs()?;

        let Some(record) = self.read_record(&scope_key)? else {
            return Err(VwlError::LedgerError(format!(
                "SCOPE_MISSING: scope '{}' is not active",
                scope_key
            )));
        };

        if record.state == ScopeState::Paused {
            return Ok(record);
        }

        if record.state == ScopeState::Completed {
            return Ok(record);
        }

        self.persist_transition(&scope_key, actor, ScopeAction::Pause, ScopeState::Paused)
    }

    pub fn resume(&self, selector: &ScopeSelector, actor: &str) -> Result<ScopeRecord> {
        let scope_key = selector.canonical_key();
        let _store_guard = self.acquire_store_lock(actor)?;
        self.ensure_dirs()?;

        let Some(record) = self.read_record(&scope_key)? else {
            return Err(VwlError::LedgerError(format!(
                "SCOPE_MISSING: scope '{}' is not paused",
                scope_key
            )));
        };

        if record.state == ScopeState::Active {
            return Ok(record);
        }

        if record.state == ScopeState::Completed {
            return Err(VwlError::LedgerError(format!(
                "SCOPE_COMPLETED: scope '{}' cannot be resumed",
                scope_key
            )));
        }

        self.persist_transition(&scope_key, actor, ScopeAction::Resume, ScopeState::Active)
    }

    pub fn set_in_flight(
        &self,
        selector: &ScopeSelector,
        in_flight: Vec<String>,
    ) -> Result<ScopeRecord> {
        let scope_key = selector.canonical_key();
        let _store_guard = self.acquire_store_lock("set_in_flight")?;
        self.ensure_dirs()?;

        let Some(mut record) = self.read_record(&scope_key)? else {
            return Err(VwlError::LedgerError(format!(
                "SCOPE_MISSING: scope '{}' is not active",
                scope_key
            )));
        };

        record.in_flight = in_flight;
        self.write_record(&record)?;
        Ok(record)
    }

    pub fn status(&self, selector: &ScopeSelector) -> Result<ScopeStatus> {
        let scope_key = selector.canonical_key();
        Ok(ScopeStatus::from_record(self.read_record(&scope_key)?))
    }

    pub fn list(&self) -> Result<Vec<ScopeRecord>> {
        self.read_all_records()
    }

    /// Does an ACTIVE or PAUSED (draining) scope admit this task? Used to decide whether a Node may
    /// resume a claim it already holds: new work needs an active scope, in-flight work may drain.
    pub fn admits_active_or_paused(repo_root: &Path, task_id: &str, lineage: &Lineage) -> bool {
        let store = Self::new(repo_root);
        let Ok(records) = store.read_all_records() else {
            return false;
        };
        records.iter().any(|record| {
            matches!(record.state, ScopeState::Active | ScopeState::Paused)
                && record
                    .selector()
                    .map(|sel| admits(&sel, task_id, lineage))
                    .unwrap_or(false)
        })
    }

    pub fn admit_claim(
        repo_root: &Path,
        task_id: &str,
        lineage: &Lineage,
        _now: u64,
    ) -> Result<AdmittedBy> {
        let store = Self::new(repo_root);
        let _store_guard = store.acquire_store_lock("admit_claim")?;
        let mut active_matches = Vec::new();
        let mut paused_matches = Vec::new();

        for record in store.read_all_records()? {
            let selector = record.selector()?;
            if !admits(&selector, task_id, lineage) {
                continue;
            }

            match record.state {
                ScopeState::Active => active_matches.push(AdmittedBy {
                    scope_key: record.scope_key,
                    seq: record.since_seq,
                }),
                ScopeState::Paused => paused_matches.push(record.scope_key),
                ScopeState::Completed | ScopeState::Unknown => {}
            }
        }

        active_matches.sort_by(|left, right| {
            left.scope_key
                .cmp(&right.scope_key)
                .then(left.seq.cmp(&right.seq))
        });
        if let Some(admitted) = active_matches.into_iter().next() {
            return Ok(admitted);
        }

        paused_matches.sort();
        if paused_matches.is_empty() {
            Err(VwlError::LedgerError(format!(
                "SCOPE_CLOSED: no active scope admits {task_id}"
            )))
        } else {
            Err(VwlError::LedgerError(format!(
                "SCOPE_CLOSED: no active scope admits {task_id}; paused scopes: {}",
                paused_matches.join(", ")
            )))
        }
    }

    fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.scopes_dir)?;
        Ok(())
    }

    fn scope_path(&self, scope_key: &str) -> PathBuf {
        self.scopes_dir
            .join(format!("{}.yaml", sanitize_key(scope_key)))
    }

    fn events_path(&self) -> PathBuf {
        self.factory_dir.join("scope_events.jsonl")
    }

    fn store_lock_path(&self) -> PathBuf {
        self.factory_dir.join("scope_state.lock")
    }

    fn scope_lock_path(&self, scope_key: &str) -> PathBuf {
        self.scopes_dir
            .join(format!("{}.lock", sanitize_key(scope_key)))
    }

    fn acquire_store_lock(&self, actor: &str) -> Result<LockGuard> {
        acquire_lock(&self.store_lock_path(), actor)
    }

    fn acquire_scope_lock(&self, scope_key: &str, actor: &str) -> Result<LockGuard> {
        acquire_lock(&self.scope_lock_path(scope_key), actor)
    }

    fn read_record(&self, scope_key: &str) -> Result<Option<ScopeRecord>> {
        let path = self.scope_path(scope_key);
        if !path.exists() {
            return Ok(None);
        }

        let raw = fs::read_to_string(path)?;
        let record =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        Ok(Some(record))
    }

    fn read_all_records(&self) -> Result<Vec<ScopeRecord>> {
        let mut records = Vec::new();
        if !self.scopes_dir.exists() {
            return Ok(records);
        }

        for entry in fs::read_dir(&self.scopes_dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
                continue;
            }

            let raw = fs::read_to_string(path)?;
            let record: ScopeRecord = serde_yaml::from_str(&raw)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?;
            records.push(record);
        }

        records.sort_by(|left, right| left.scope_key.cmp(&right.scope_key));
        Ok(records)
    }

    fn write_record(&self, record: &ScopeRecord) -> Result<()> {
        self.ensure_dirs()?;
        let path = self.scope_path(&record.scope_key);
        let yaml = serde_yaml::to_string(record)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let tmp = self.scopes_dir.join(format!(
            ".{}.writing.{}",
            sanitize_key(&record.scope_key),
            monotonic_timestamp_nanos()
        ));
        let mut file = fs::File::create(&tmp)?;
        file.write_all(yaml.as_bytes())?;
        file.sync_all()?;
        fs::rename(tmp, path)?;
        Ok(())
    }

    fn persist_transition(
        &self,
        scope_key: &str,
        actor: &str,
        action: ScopeAction,
        state: ScopeState,
    ) -> Result<ScopeRecord> {
        let timestamp = unix_timestamp_secs();
        let in_flight = self
            .read_record(scope_key)?
            .map(|record| record.in_flight)
            .unwrap_or_default();
        let seq = self.append_event(scope_key, action, actor, timestamp)?;

        let record = ScopeRecord {
            scope_key: scope_key.to_string(),
            state,
            since_seq: seq,
            in_flight,
            actor: actor.to_string(),
            updated_at: timestamp,
        };
        self.write_record(&record)?;
        Ok(record)
    }

    fn append_event(
        &self,
        scope_key: &str,
        action: ScopeAction,
        actor: &str,
        timestamp: u64,
    ) -> Result<u64> {
        if let Some(parent) = self.events_path().parent() {
            fs::create_dir_all(parent)?;
        }

        let next_seq = next_event_seq(&self.events_path())?;
        let event = ScopeEvent {
            seq: next_seq,
            scope_key,
            action,
            actor,
            timestamp,
        };
        let line = serde_json::to_string(&event)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.events_path())?;
        writeln!(file, "{line}")?;
        file.sync_all()?;
        Ok(next_seq)
    }
}

fn acquire_lock(path: &Path, owner: &str) -> Result<LockGuard> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    loop {
        match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(mut file) => {
                writeln!(file, "owner={owner}")?;
                file.sync_all()?;
                return Ok(LockGuard {
                    path: path.to_path_buf(),
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => yield_now(),
            Err(err) => return Err(VwlError::Io(err)),
        }
    }
}

fn next_event_seq(path: &Path) -> Result<u64> {
    if !path.exists() {
        return Ok(1);
    }

    let raw = fs::read_to_string(path)?;
    let Some(last_line) = raw.lines().rev().find(|line| !line.trim().is_empty()) else {
        return Ok(1);
    };
    #[derive(Deserialize)]
    struct LastSeq {
        seq: u64,
    }
    let last: LastSeq =
        serde_json::from_str(last_line).map_err(|e| VwlError::SerializationError(e.to_string()))?;
    Ok(last.seq.saturating_add(1))
}

fn sanitize_key(scope_key: &str) -> String {
    scope_key
        .chars()
        .map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => ch,
            _ => '_',
        })
        .collect()
}

fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn monotonic_timestamp_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}
