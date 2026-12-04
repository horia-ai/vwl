use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

const MINUTES_PER_DAY: u16 = 24 * 60;
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
const LOCK_SPIN_LIMIT: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WakeSource {
    Schedule,
    Ci,
    Deployment,
    Monitoring,
    Custom,
    Poll,
    Webhook,
}

impl WakeSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Schedule => "SCHEDULE",
            Self::Ci => "CI",
            Self::Deployment => "DEPLOYMENT",
            Self::Monitoring => "MONITORING",
            Self::Custom => "CUSTOM",
            Self::Poll => "POLL",
            Self::Webhook => "WEBHOOK",
        }
    }

    fn requires_authentication(&self) -> bool {
        matches!(
            self,
            Self::Webhook | Self::Ci | Self::Deployment | Self::Monitoring | Self::Custom
        )
    }
}

impl fmt::Display for WakeSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeEvent {
    pub source: WakeSource,
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub payload_digest: String,
    pub authenticated: bool,
    pub received_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_actor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WakeOutcome {
    Accepted { wake_id: String },
    Duplicate { of: String },
    SuppressedSelfProjection,
    RejectedUnauthenticated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingWake {
    pub wake_id: String,
    pub source: WakeSource,
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub payload_digest: String,
    pub authenticated: bool,
    pub received_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_actor: Option<String>,
    pub idempotency_key: String,
}

impl PendingWake {
    fn from_event(wake_id: String, idempotency_key: String, event: WakeEvent) -> Self {
        Self {
            wake_id,
            source: event.source,
            source_id: event.source_id,
            delivery_id: event.delivery_id,
            subject: event.subject,
            payload_digest: event.payload_digest,
            authenticated: event.authenticated,
            received_at: event.received_at,
            origin_actor: event.origin_actor,
            idempotency_key,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleWindow {
    pub start_minute_utc: u16,
    pub end_minute_utc: u16,
    pub days: Vec<u8>,
}

impl ScheduleWindow {
    pub fn contains(&self, unix_ts: u64) -> bool {
        if self.start_minute_utc >= MINUTES_PER_DAY || self.end_minute_utc >= MINUTES_PER_DAY {
            return false;
        }

        let allowed_days: BTreeSet<u8> =
            self.days.iter().copied().filter(|day| *day <= 6).collect();
        if allowed_days.is_empty() {
            return false;
        }

        let day = weekday_monday_zero(unix_ts);
        let minute = minute_of_day_utc(unix_ts);

        if self.start_minute_utc == self.end_minute_utc {
            return allowed_days.contains(&day);
        }

        if self.start_minute_utc < self.end_minute_utc {
            return allowed_days.contains(&day)
                && minute >= self.start_minute_utc
                && minute < self.end_minute_utc;
        }

        let previous_day = (day + 6) % 7;
        (allowed_days.contains(&day) && minute >= self.start_minute_utc)
            || (allowed_days.contains(&previous_day) && minute < self.end_minute_utc)
    }
}

pub fn recheck_in_claim(
    window: Option<&ScheduleWindow>,
    claim_time: u64,
) -> std::result::Result<(), String> {
    match window {
        None => Ok(()),
        Some(window) if window.contains(claim_time) => Ok(()),
        Some(_) => Err("SCHEDULE_WINDOW_CLOSED".to_string()),
    }
}

#[derive(Debug, Clone, Serialize)]
struct SuppressedWakeRecord {
    outcome: &'static str,
    source: WakeSource,
    source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subject: Option<String>,
    payload_digest: String,
    authenticated: bool,
    received_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin_actor: Option<String>,
    idempotency_key: String,
}

struct CasLockGuard {
    lock_path: PathBuf,
}

impl Drop for CasLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

pub struct WakeStore;

impl WakeStore {
    pub fn record(
        repo_root: &Path,
        event: &WakeEvent,
        projection_actors: &[String],
    ) -> Result<WakeOutcome> {
        let event = canonicalize_event(event)?;
        Self::ensure_dirs(repo_root)?;

        let idempotency_key = compute_idempotency_key(&event);
        if is_self_projection(&event, projection_actors) {
            Self::append_suppressed(
                repo_root,
                &SuppressedWakeRecord {
                    outcome: "SUPPRESSED_SELF_PROJECTION",
                    source: event.source,
                    source_id: event.source_id.clone(),
                    delivery_id: event.delivery_id.clone(),
                    subject: event.subject.clone(),
                    payload_digest: event.payload_digest.clone(),
                    authenticated: event.authenticated,
                    received_at: event.received_at,
                    origin_actor: event.origin_actor.clone(),
                    idempotency_key,
                },
            )?;
            return Ok(WakeOutcome::SuppressedSelfProjection);
        }

        if event.source.requires_authentication() && !event.authenticated {
            return Ok(WakeOutcome::RejectedUnauthenticated);
        }

        let wake_id = wake_id_from_key(&idempotency_key);
        let event_path = Self::event_path(repo_root, &wake_id);
        if event_path.exists() {
            return Ok(WakeOutcome::Duplicate { of: wake_id });
        }

        for _ in 0..LOCK_SPIN_LIMIT {
            if let Some(_guard) =
                Self::try_acquire_lock(Self::event_lock_path(repo_root, &wake_id))?
            {
                if event_path.exists() {
                    return Ok(WakeOutcome::Duplicate { of: wake_id });
                }

                let stored = PendingWake::from_event(
                    wake_id.clone(),
                    idempotency_key.clone(),
                    event.clone(),
                );
                write_yaml_atomic(&event_path, &stored)?;
                return Ok(WakeOutcome::Accepted { wake_id });
            }

            if event_path.exists() {
                return Ok(WakeOutcome::Duplicate { of: wake_id });
            }

            thread::yield_now();
        }

        Err(VwlError::LedgerError(format!(
            "WAKE_RECORD_TIMEOUT: Timed out recording wake '{}'",
            wake_id
        )))
    }

    pub fn pending(repo_root: &Path) -> Result<Vec<PendingWake>> {
        let events_dir = Self::events_dir(repo_root);
        if !events_dir.exists() {
            return Ok(Vec::new());
        }

        let mut pending = Vec::new();
        for entry in fs::read_dir(&events_dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
                continue;
            }
            let wake: PendingWake = read_yaml(&path)?;
            if !Self::reconciled_marker_path(repo_root, &wake.wake_id).exists() {
                pending.push(wake);
            }
        }
        pending.sort_by(|a, b| a.wake_id.cmp(&b.wake_id));
        Ok(pending)
    }

    pub fn mark_reconciled(repo_root: &Path, wake_id: &str) -> Result<()> {
        let event_path = Self::event_path(repo_root, wake_id);
        if !event_path.exists() {
            return Ok(());
        }

        let marker = Self::reconciled_marker_path(repo_root, wake_id);
        if marker.exists() {
            return Ok(());
        }

        write_atomic_bytes(&marker, b"reconciled\n")
    }

    fn ensure_dirs(repo_root: &Path) -> Result<()> {
        fs::create_dir_all(Self::events_dir(repo_root))?;
        fs::create_dir_all(Self::wake_dir(repo_root))?;
        Ok(())
    }

    fn wake_dir(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("wake")
    }

    fn events_dir(repo_root: &Path) -> PathBuf {
        Self::wake_dir(repo_root).join("events")
    }

    fn event_path(repo_root: &Path, wake_id: &str) -> PathBuf {
        Self::events_dir(repo_root).join(format!("{wake_id}.yaml"))
    }

    fn event_lock_path(repo_root: &Path, wake_id: &str) -> PathBuf {
        Self::events_dir(repo_root).join(format!("{wake_id}.cas.lock"))
    }

    fn reconciled_marker_path(repo_root: &Path, wake_id: &str) -> PathBuf {
        Self::events_dir(repo_root).join(format!("{wake_id}.reconciled"))
    }

    fn suppressed_log_path(repo_root: &Path) -> PathBuf {
        Self::wake_dir(repo_root).join("suppressed.jsonl")
    }

    fn suppressed_lock_path(repo_root: &Path) -> PathBuf {
        Self::wake_dir(repo_root).join("suppressed.cas.lock")
    }

    fn append_suppressed(repo_root: &Path, record: &SuppressedWakeRecord) -> Result<()> {
        for _ in 0..LOCK_SPIN_LIMIT {
            if let Some(_guard) = Self::try_acquire_lock(Self::suppressed_lock_path(repo_root))? {
                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(Self::suppressed_log_path(repo_root))?;
                let line = serde_json::to_string(record)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                writeln!(file, "{line}")?;
                file.sync_all()?;
                return Ok(());
            }
            thread::yield_now();
        }

        Err(VwlError::LedgerError(
            "WAKE_SUPPRESS_TIMEOUT: Timed out appending suppressed wake log".to_string(),
        ))
    }

    fn try_acquire_lock(lock_path: PathBuf) -> Result<Option<CasLockGuard>> {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                writeln!(file, "lock")?;
                Ok(Some(CasLockGuard { lock_path }))
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
            Err(error) => Err(VwlError::Io(error)),
        }
    }
}

fn canonicalize_event(event: &WakeEvent) -> Result<WakeEvent> {
    Ok(WakeEvent {
        source: event.source,
        source_id: normalize_required(event.source_id.clone(), "source_id")?,
        delivery_id: normalize_optional(event.delivery_id.clone()),
        subject: normalize_optional(event.subject.clone()),
        payload_digest: normalize_required(event.payload_digest.clone(), "payload_digest")?,
        authenticated: event.authenticated,
        received_at: event.received_at,
        origin_actor: normalize_optional(event.origin_actor.clone()),
    })
}

fn normalize_required(value: String, field: &str) -> Result<String> {
    let normalized = value.trim().to_string();
    if normalized.is_empty() {
        return Err(VwlError::InvalidTask(format!(
            "WakeEvent {field} must be non-empty"
        )));
    }
    Ok(normalized)
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn is_self_projection(event: &WakeEvent, projection_actors: &[String]) -> bool {
    let Some(actor) = event.origin_actor.as_deref() else {
        return false;
    };
    projection_actors
        .iter()
        .map(|entry| entry.trim())
        .filter(|entry| !entry.is_empty())
        .any(|entry| entry == actor)
}

fn compute_idempotency_key(event: &WakeEvent) -> String {
    let dedup_value = event
        .delivery_id
        .as_deref()
        .unwrap_or(&event.payload_digest);
    let subject = event.subject.as_deref().unwrap_or("");
    let payload = format!("{}|{}|{}", event.source, dedup_value, subject);
    hex::encode(Sha256::digest(payload.as_bytes()))
}

fn wake_id_from_key(idempotency_key: &str) -> String {
    format!("WAKE-{idempotency_key}")
}

fn weekday_monday_zero(unix_ts: u64) -> u8 {
    let days_since_epoch = unix_ts / SECONDS_PER_DAY;
    ((days_since_epoch + 3) % 7) as u8
}

fn minute_of_day_utc(unix_ts: u64) -> u16 {
    ((unix_ts % SECONDS_PER_DAY) / 60) as u16
}

fn read_yaml<T>(path: &Path) -> Result<T>
where
    T: for<'de> Deserialize<'de>,
{
    let raw = fs::read_to_string(path)?;
    serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))
}

fn write_yaml_atomic<T>(target: &Path, value: &T) -> Result<()>
where
    T: Serialize,
{
    let yaml =
        serde_yaml::to_string(value).map_err(|e| VwlError::SerializationError(e.to_string()))?;
    write_atomic_bytes(target, yaml.as_bytes())
}

fn write_atomic_bytes(target: &Path, content: &[u8]) -> Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("wake-record");
    let tmp = target.with_file_name(format!(".{file_name}.writing.{nanos}"));

    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(content)?;
        file.sync_all()?;
    }

    fs::rename(&tmp, target)?;
    Ok(())
}
