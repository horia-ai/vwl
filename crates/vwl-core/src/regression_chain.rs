use crate::error::{Result, VwlError};
use crate::ledger::LocalLedger;
use crate::task::Task;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const HIGH_REPAIR_PRIORITY: u8 = u8::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RegressionSignalSource {
    Human,
    Ci,
    Test,
    Outcome,
    Validator,
    Security,
    Automation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegressionSignal {
    pub id: String,
    pub source: RegressionSignalSource,
    pub reporter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_canonical: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspected: Option<String>,
    pub symptom: String,
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_severity: Option<String>,
    pub fingerprint: String,
    pub created_at: u64,
}

impl RegressionSignal {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        source: RegressionSignalSource,
        reporter: impl Into<String>,
        observed_canonical: Option<String>,
        suspected: Option<String>,
        symptom: impl Into<String>,
        evidence: Vec<String>,
        claimed_severity: Option<String>,
        created_at: u64,
    ) -> Self {
        let mut signal = Self {
            id: String::new(),
            source,
            reporter: normalize_required(reporter.into()),
            observed_canonical: normalize_optional(observed_canonical),
            suspected: normalize_optional(suspected),
            symptom: normalize_required(symptom.into()),
            evidence: normalize_evidence(evidence),
            claimed_severity: normalize_optional(claimed_severity),
            fingerprint: String::new(),
            created_at,
        };
        signal.fingerprint = signal.compute_fingerprint();
        signal
    }

    pub fn compute_fingerprint(&self) -> String {
        let suspected = self.suspected.as_deref().unwrap_or("").trim();
        let symptom = self.symptom.trim().to_ascii_lowercase();
        let mut evidence = normalize_evidence(self.evidence.clone());
        evidence.sort();

        let mut payload = String::new();
        payload.push_str(&suspected.to_ascii_lowercase());
        payload.push('\n');
        payload.push_str(&symptom);
        payload.push('\n');
        for item in evidence {
            payload.push_str(&item);
            payload.push('\n');
        }

        format!("sha256:{}", hex::encode(Sha256::digest(payload.as_bytes())))
    }

    fn canonicalize_for_storage(mut self, id: String) -> Result<Self> {
        self.id = id;
        self.reporter = normalize_required(self.reporter);
        self.observed_canonical = normalize_optional(self.observed_canonical);
        self.suspected = normalize_optional(self.suspected);
        self.symptom = normalize_required(self.symptom);
        self.evidence = normalize_evidence(self.evidence);
        self.claimed_severity = normalize_optional(self.claimed_severity);
        if self.reporter.is_empty() || self.symptom.is_empty() {
            return Err(VwlError::InvalidTask(
                "RegressionSignal reporter and symptom must be non-empty".to_string(),
            ));
        }
        self.fingerprint = self.compute_fingerprint();
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitOutcome {
    pub signal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deduplicated_into: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TriageDecision {
    Admit { severity: String },
    NotActionable { reason: String },
    Duplicate { of: String },
    NeedsMoreEvidence { what: String },
    NeedsHuman { why: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriageResult {
    pub signal_id: String,
    pub decision: TriageDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regression_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_task_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RegressionStatus {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Regression {
    pub id: String,
    pub signals: Vec<String>,
    pub severity: String,
    pub status: RegressionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspected_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair_task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened_from: Option<String>,
}

impl Regression {
    pub fn reopen_linked(prior: &Self) -> Result<Self> {
        Ok(Self {
            id: next_id_from_existing(&prior.id, "R-")?,
            signals: prior.signals.clone(),
            severity: prior.severity.clone(),
            status: RegressionStatus::Open,
            suspected_origin: prior.suspected_origin.clone(),
            repair_task: None,
            reopened_from: Some(prior.id.clone()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairSpec {
    pub regression_id: String,
    pub task_id: String,
    pub objective: String,
    pub acceptance: Vec<String>,
    pub priority: u8,
}

impl RepairSpec {
    pub fn from_regression(regression: &Regression) -> Self {
        let task_id = format!("REPAIR-{}", regression.id);
        Self {
            regression_id: regression.id.clone(),
            task_id: task_id.clone(),
            objective: format!(
                "Roll forward a repair for regression {} without rewriting history",
                regression.id
            ),
            acceptance: vec![
                format!(
                    "Repair task {} resolves regression {} via roll-forward only",
                    task_id, regression.id
                ),
                format!(
                    "Regression {} remains traceable to its intake signal set",
                    regression.id
                ),
            ],
            priority: HIGH_REPAIR_PRIORITY,
        }
    }

    pub fn to_task(&self) -> Result<Task> {
        Task::new(
            self.task_id.clone(),
            self.objective.clone(),
            self.acceptance.clone(),
            default_task_base(),
        )
    }
}

pub struct RegressionIntake;

impl RegressionIntake {
    pub fn submit_signal(repo_root: &Path, new_signal: RegressionSignal) -> Result<SubmitOutcome> {
        let store = RegressionChainStore::new(repo_root);
        store.ensure_dirs()?;

        let next_signal_id = store.next_signal_id()?;
        let signal = new_signal.canonicalize_for_storage(next_signal_id)?;
        for existing in store.list_signal_records()? {
            if existing.signal.fingerprint == signal.fingerprint {
                return Ok(SubmitOutcome {
                    signal_id: existing.signal.id.clone(),
                    deduplicated_into: Some(existing.signal.id),
                });
            }
        }

        let record = StoredSignalRecord {
            signal: signal.clone(),
            triage: None,
        };
        store.save_signal_record(&record)?;
        Ok(SubmitOutcome {
            signal_id: signal.id,
            deduplicated_into: None,
        })
    }

    pub fn list_signals(repo_root: &Path) -> Result<Vec<RegressionSignal>> {
        let store = RegressionChainStore::new(repo_root);
        let mut signals: Vec<_> = store
            .list_signal_records()?
            .into_iter()
            .map(|record| record.signal)
            .collect();
        signals.sort_by(|a, b| compare_signal_ids(&a.id, &b.id));
        Ok(signals)
    }

    pub fn triage(
        repo_root: &Path,
        signal_id: &str,
        decision: TriageDecision,
    ) -> Result<TriageResult> {
        let store = RegressionChainStore::new(repo_root);
        store.ensure_dirs()?;

        let mut signal_record = store.load_signal_record(signal_id)?.ok_or_else(|| {
            VwlError::LedgerError(format!(
                "REGRESSION_SIGNAL_MISSING: signal '{}' was not found",
                signal_id
            ))
        })?;

        if let Some(existing) = signal_record.triage.clone() {
            return Ok(existing.result);
        }

        let result = match &decision {
            TriageDecision::Admit { severity } => {
                let severity = normalize_required(severity.clone());
                if severity.is_empty() {
                    return Err(VwlError::InvalidTask(
                        "Admit severity must be non-empty".to_string(),
                    ));
                }

                let regression = Regression {
                    id: store.next_regression_id()?,
                    signals: vec![signal_record.signal.id.clone()],
                    severity,
                    status: RegressionStatus::Open,
                    suspected_origin: signal_record.signal.suspected.clone(),
                    repair_task: None,
                    reopened_from: None,
                };
                let repair = RepairSpec::from_regression(&regression);

                store.save_regression_record(&StoredRegressionRecord {
                    regression: regression.clone(),
                    support_report_id: None,
                })?;
                store.save_repair_spec(&repair)?;

                let ledger = LocalLedger::new(repo_root)?;
                ledger.append_task(&repair.to_task()?)?;

                TriageResult {
                    signal_id: signal_record.signal.id.clone(),
                    decision: decision.clone(),
                    regression_id: Some(regression.id),
                    repair_task_id: Some(repair.task_id),
                }
            }
            _ => TriageResult {
                signal_id: signal_record.signal.id.clone(),
                decision: decision.clone(),
                regression_id: None,
                repair_task_id: None,
            },
        };

        signal_record.triage = Some(StoredTriageState {
            result: result.clone(),
        });
        store.save_signal_record(&signal_record)?;
        Ok(result)
    }
}

pub struct CrossReference;

impl CrossReference {
    pub fn link_support_report(
        repo_root: &Path,
        regression_id: &str,
        opaque_report_id: &str,
    ) -> Result<()> {
        let store = RegressionChainStore::new(repo_root);
        let mut record = store
            .load_regression_record(regression_id)?
            .ok_or_else(|| {
                VwlError::LedgerError(format!(
                    "REGRESSION_MISSING: regression '{}' was not found",
                    regression_id
                ))
            })?;
        record.support_report_id = Some(normalize_required(opaque_report_id.to_string()));
        if record
            .support_report_id
            .as_deref()
            .is_some_and(|value| value.is_empty())
        {
            return Err(VwlError::InvalidTask(
                "Opaque support report id must be non-empty".to_string(),
            ));
        }
        store.save_regression_record(&record)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredSignalRecord {
    #[serde(flatten)]
    signal: RegressionSignal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    triage: Option<StoredTriageState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredTriageState {
    result: TriageResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredRegressionRecord {
    #[serde(flatten)]
    regression: Regression,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    support_report_id: Option<String>,
}

struct RegressionChainStore {
    signals_dir: PathBuf,
    regressions_dir: PathBuf,
    repairs_dir: PathBuf,
}

impl RegressionChainStore {
    fn new(repo_root: &Path) -> Self {
        let base = repo_root
            .join(".vwl")
            .join("ledger")
            .join("regression_chain");
        Self {
            signals_dir: base.join("signals"),
            regressions_dir: base.join("regressions"),
            repairs_dir: base.join("repairs"),
        }
    }

    fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.signals_dir)?;
        fs::create_dir_all(&self.regressions_dir)?;
        fs::create_dir_all(&self.repairs_dir)?;
        Ok(())
    }

    fn signal_path(&self, signal_id: &str) -> Result<PathBuf> {
        validate_id(signal_id, "RS-", "signal")?;
        Ok(self.signals_dir.join(format!("{}.yaml", signal_id)))
    }

    fn regression_path(&self, regression_id: &str) -> Result<PathBuf> {
        validate_id(regression_id, "R-", "regression")?;
        Ok(self.regressions_dir.join(format!("{}.yaml", regression_id)))
    }

    fn repair_path(&self, task_id: &str) -> Result<PathBuf> {
        validate_id(task_id, "REPAIR-R-", "repair task")?;
        Ok(self.repairs_dir.join(format!("{}.yaml", task_id)))
    }

    fn list_signal_records(&self) -> Result<Vec<StoredSignalRecord>> {
        let mut items = Vec::new();
        if !self.signals_dir.exists() {
            return Ok(items);
        }
        for entry in fs::read_dir(&self.signals_dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("yaml") {
                items.push(read_yaml::<StoredSignalRecord>(&path)?);
            }
        }
        items.sort_by(|a, b| compare_signal_ids(&a.signal.id, &b.signal.id));
        Ok(items)
    }

    fn load_signal_record(&self, signal_id: &str) -> Result<Option<StoredSignalRecord>> {
        let path = self.signal_path(signal_id)?;
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(read_yaml(&path)?))
    }

    fn save_signal_record(&self, record: &StoredSignalRecord) -> Result<()> {
        self.ensure_dirs()?;
        write_yaml_atomic(&self.signal_path(&record.signal.id)?, record)
    }

    fn load_regression_record(
        &self,
        regression_id: &str,
    ) -> Result<Option<StoredRegressionRecord>> {
        let path = self.regression_path(regression_id)?;
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(read_yaml(&path)?))
    }

    fn save_regression_record(&self, record: &StoredRegressionRecord) -> Result<()> {
        self.ensure_dirs()?;
        write_yaml_atomic(&self.regression_path(&record.regression.id)?, record)
    }

    fn save_repair_spec(&self, repair: &RepairSpec) -> Result<()> {
        self.ensure_dirs()?;
        write_yaml_atomic(&self.repair_path(&repair.task_id)?, repair)
    }

    fn next_signal_id(&self) -> Result<String> {
        next_sequential_id(&self.signals_dir, "RS-")
    }

    fn next_regression_id(&self) -> Result<String> {
        next_sequential_id(&self.regressions_dir, "R-")
    }
}

fn normalize_required(value: String) -> String {
    value.trim().to_string()
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value
        .map(normalize_required)
        .filter(|value| !value.is_empty())
}

fn normalize_evidence(evidence: Vec<String>) -> Vec<String> {
    let mut normalized: Vec<String> = evidence
        .into_iter()
        .map(normalize_required)
        .filter(|item| !item.is_empty())
        .collect();
    normalized.sort();
    normalized.dedup();
    normalized
}

fn validate_id(id: &str, prefix: &str, kind: &str) -> Result<()> {
    let invalid = id.trim().is_empty()
        || !id.starts_with(prefix)
        || id.contains('/')
        || id.contains('\\')
        || id.contains("..");
    if invalid {
        return Err(VwlError::InvalidTask(format!("Invalid {kind} id '{id}'")));
    }
    Ok(())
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
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("record");
    let tmp = target.with_file_name(format!(".{}.writing.{}", file_name, nanos));
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(yaml.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, target)?;
    Ok(())
}

fn next_sequential_id(dir: &Path, prefix: &str) -> Result<String> {
    let mut max_id = 0_u64;
    if dir.exists() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if let Some(num) = stem.strip_prefix(prefix) {
                if let Ok(parsed) = num.parse::<u64>() {
                    max_id = max_id.max(parsed);
                }
            }
        }
    }
    Ok(format!("{}{}", prefix, max_id + 1))
}

fn next_id_from_existing(id: &str, prefix: &str) -> Result<String> {
    let Some(raw_num) = id.strip_prefix(prefix) else {
        return Err(VwlError::InvalidTask(format!(
            "Invalid regression id '{}'",
            id
        )));
    };
    let num = raw_num
        .parse::<u64>()
        .map_err(|_| VwlError::InvalidTask(format!("Invalid regression id '{}'", id)))?;
    Ok(format!("{}{}", prefix, num + 1))
}

fn compare_signal_ids(left: &str, right: &str) -> std::cmp::Ordering {
    numeric_suffix(left, "RS-")
        .cmp(&numeric_suffix(right, "RS-"))
        .then(left.cmp(right))
}

fn numeric_suffix(id: &str, prefix: &str) -> u64 {
    id.strip_prefix(prefix)
        .and_then(|raw| raw.parse::<u64>().ok())
        .unwrap_or(0)
}

fn default_task_base() -> String {
    "HEAD".to_string()
}
