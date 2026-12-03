//! Harness-observed assurance records for honest `/why` disclosure.

use crate::error::{Result, VwlError};
use crate::spawn_isolation::IsolationLevel;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const POLICY_EPOCH_M0: u64 = 1;
const UNTRACKED_TOO_LARGE: &str = "skipped-too-large";
const UNTRACKED_MAX_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Observation {
    None,
    Partial,
    CompleteWithinBoundary,
}

impl Observation {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::Partial => "PARTIAL",
            Self::CompleteWithinBoundary => "COMPLETE_WITHIN_BOUNDARY",
        }
    }

    fn is_complete(&self) -> bool {
        matches!(self, Self::CompleteWithinBoundary)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Enforcement {
    None,
    AuditOnly,
    Allowlist,
    DenyByDefault,
}

impl Enforcement {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "NONE",
            Self::AuditOnly => "AUDIT_ONLY",
            Self::Allowlist => "ALLOWLIST",
            Self::DenyByDefault => "DENY_BY_DEFAULT",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EffectClass {
    Process,
    Filesystem,
    Network,
    Secrets,
    Git,
    Capability,
}

impl EffectClass {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Process => "PROCESS",
            Self::Filesystem => "FILESYSTEM",
            Self::Network => "NETWORK",
            Self::Secrets => "SECRETS",
            Self::Git => "GIT",
            Self::Capability => "CAPABILITY",
        }
    }

    fn all() -> [Self; 6] {
        [
            Self::Process,
            Self::Filesystem,
            Self::Network,
            Self::Secrets,
            Self::Git,
            Self::Capability,
        ]
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AssuranceProfile {
    HarnessObserved,
    SandboxMediated,
    HighAssurance,
}

impl AssuranceProfile {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::HarnessObserved => "HARNESS_OBSERVED",
            Self::SandboxMediated => "SANDBOX_MEDIATED",
            Self::HighAssurance => "HIGH_ASSURANCE",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClassAssurance {
    pub class: EffectClass,
    pub observation: Observation,
    pub enforcement: Enforcement,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UntrackedManifestEntry {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitProvenance {
    pub base_tree: String,
    pub candidate_tree: String,
    pub delta_digest: String,
    #[serde(default)]
    pub tracked_files_changed: Vec<String>,
    #[serde(default)]
    pub untracked_manifest: Vec<UntrackedManifestEntry>,
}

impl GitProvenance {
    pub fn verify_against(&self, repo_root: &Path, candidate_sha: &str) -> Result<()> {
        let current_candidate_tree = rev_parse_tree(repo_root, candidate_sha)?;
        let current_delta_digest =
            diff_digest(repo_root, &self.base_tree, &current_candidate_tree)?;

        if self.candidate_tree != current_candidate_tree
            || self.delta_digest != current_delta_digest
        {
            return Err(VwlError::VerificationFailed(format!(
                "ASSURANCE_DELTA_MISMATCH: recorded git provenance no longer matches candidate '{}'",
                candidate_sha
            )));
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssuranceObserver {
    pub name: String,
    pub digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssuranceRecord {
    pub execution_id: String,
    pub node_id: String,
    pub work_unit: String,
    pub profile: AssuranceProfile,
    pub classes: Vec<ClassAssurance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitProvenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observer: Option<AssuranceObserver>,
    #[serde(default)]
    pub dropped_events: u64,
    pub policy_epoch: u64,
    #[serde(default)]
    pub receipts: Vec<String>,
    pub created_at: u64,
}

impl AssuranceRecord {
    pub fn harness_observed(
        execution_id: impl Into<String>,
        node_id: impl Into<String>,
        work_unit: impl Into<String>,
        isolation: IsolationLevel,
        git: Option<GitProvenance>,
    ) -> Self {
        let git_observation = if git.is_some() {
            Observation::CompleteWithinBoundary
        } else {
            Observation::None
        };

        let capability_enforcement = match isolation {
            IsolationLevel::Full => Enforcement::Allowlist,
            IsolationLevel::Partial => Enforcement::AuditOnly,
            IsolationLevel::None => Enforcement::None,
        };
        let secrets_enforcement = match isolation {
            IsolationLevel::Full | IsolationLevel::Partial => Enforcement::AuditOnly,
            IsolationLevel::None => Enforcement::None,
        };

        let classes = EffectClass::all()
            .into_iter()
            .map(|class| match class {
                EffectClass::Process => ClassAssurance {
                    class,
                    observation: Observation::None,
                    enforcement: Enforcement::None,
                    note: "descendant processes are not guaranteed to be fully observed by the harness boundary"
                        .to_string(),
                },
                EffectClass::Filesystem => ClassAssurance {
                    class,
                    observation: Observation::None,
                    enforcement: Enforcement::None,
                    note: "arbitrary filesystem reads and writes are not guaranteed to be fully observed by the harness boundary"
                        .to_string(),
                },
                EffectClass::Network => ClassAssurance {
                    class,
                    observation: Observation::None,
                    enforcement: Enforcement::None,
                    note: "arbitrary network egress is not guaranteed to be fully observed or denied by the harness boundary"
                        .to_string(),
                },
                EffectClass::Secrets => ClassAssurance {
                    class,
                    observation: Observation::None,
                    enforcement: secrets_enforcement,
                    note: match isolation {
                        IsolationLevel::Full | IsolationLevel::Partial => {
                            "credential scrubbing is audit-only; secret access and use are not guaranteed to be fully observed"
                                .to_string()
                        }
                        IsolationLevel::None => {
                            "secret access is not guaranteed to be observed, and no secret boundary is enforced"
                                .to_string()
                        }
                    },
                },
                EffectClass::Git => ClassAssurance {
                    class,
                    observation: git_observation,
                    enforcement: Enforcement::None,
                    note: if git.is_some() {
                        "git provenance captured base tree, candidate tree, diff digest, tracked delta, and untracked manifest within the repo boundary"
                            .to_string()
                    } else {
                        "git provenance was not captured for this execution boundary"
                            .to_string()
                    },
                },
                EffectClass::Capability => ClassAssurance {
                    class,
                    observation: Observation::Partial,
                    enforcement: capability_enforcement,
                    note: "receipts cover only observable skills, MCPs, tools, and commands; missing receipts do not prove absence"
                        .to_string(),
                },
            })
            .collect();

        Self {
            execution_id: execution_id.into(),
            node_id: node_id.into(),
            work_unit: work_unit.into(),
            profile: AssuranceProfile::HarnessObserved,
            classes,
            git,
            observer: None,
            dropped_events: 0,
            policy_epoch: POLICY_EPOCH_M0,
            receipts: Vec::new(),
            created_at: unix_now_secs(),
        }
    }

    pub fn effective_profile(&self) -> AssuranceProfile {
        let observer_present = self.observer.as_ref().is_some_and(|observer| {
            !observer.name.trim().is_empty() && !observer.digest.trim().is_empty()
        });
        let all_complete = self
            .classes
            .iter()
            .all(|class| class.observation.is_complete());
        let network_locked = self
            .classes
            .iter()
            .find(|class| class.class == EffectClass::Network)
            .is_some_and(|class| class.enforcement == Enforcement::DenyByDefault);

        if observer_present && all_complete && network_locked {
            self.profile
        } else {
            AssuranceProfile::HarnessObserved
        }
    }

    pub fn render_why(&self) -> String {
        let mut lines = Vec::with_capacity(self.classes.len() * 2 + 4);
        lines.push(format!(
            "assurance profile: {}",
            self.effective_profile().as_str()
        ));
        for class in &self.classes {
            lines.push(format!(
                "{}: observation={} enforcement={}",
                class.class.as_str(),
                class.observation.as_str(),
                class.enforcement.as_str()
            ));
        }
        lines.push("gaps:".to_string());
        let mut wrote_gap = false;
        for class in &self.classes {
            if !class.observation.is_complete() {
                wrote_gap = true;
                lines.push(format!(
                    "NOT GUARANTEED: {} ({})",
                    class.class.as_str(),
                    class.note
                ));
            }
        }
        if !wrote_gap {
            lines.push("(none within recorded boundary)".to_string());
        }
        lines.push(
            "assurance is not validation; the Decision still requires independent validation"
                .to_string(),
        );
        lines.join("\n")
    }
}

pub fn capture_git_provenance(
    repo_root: &Path,
    base_sha: &str,
    candidate_sha: &str,
) -> Result<GitProvenance> {
    let base_tree = rev_parse_tree(repo_root, base_sha)?;
    let candidate_tree = rev_parse_tree(repo_root, candidate_sha)?;
    let delta_digest = diff_digest(repo_root, base_sha, candidate_sha)?;
    let tracked_files_changed = tracked_files_changed(repo_root, base_sha, candidate_sha)?;
    let untracked_manifest = untracked_manifest(repo_root)?;

    Ok(GitProvenance {
        base_tree,
        candidate_tree,
        delta_digest,
        tracked_files_changed,
        untracked_manifest,
    })
}

pub struct AssuranceStore {
    dir: PathBuf,
}

impl AssuranceStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root.join(".vwl").join("ledger").join("assurance"),
        }
    }

    pub fn record(&self, record: &AssuranceRecord) -> Result<()> {
        let path = self.path(&record.execution_id)?;
        fs::create_dir_all(&self.dir)?;
        let yaml = serde_yaml::to_string(record)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let tmp = self.dir.join(format!(".{}.tmp", record.execution_id));
        fs::write(&tmp, yaml)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn get(&self, execution_id: &str) -> Result<Option<AssuranceRecord>> {
        let path = self.path(execution_id)?;
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(path)?;
        serde_yaml::from_str(&raw)
            .map(Some)
            .map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn latest_for_wu(&self, work_unit: &str) -> Result<Option<AssuranceRecord>> {
        validate_identifier(work_unit, "work unit")?;
        let mut records = self.list()?;
        records.retain(|record| record.work_unit == work_unit);
        records.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then(a.execution_id.cmp(&b.execution_id))
        });
        Ok(records.pop())
    }

    fn path(&self, execution_id: &str) -> Result<PathBuf> {
        validate_identifier(execution_id, "execution id")?;
        Ok(self.dir.join(format!("{execution_id}.yaml")))
    }

    fn list(&self) -> Result<Vec<AssuranceRecord>> {
        let mut records = Vec::new();
        if !self.dir.exists() {
            return Ok(records);
        }

        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("yaml") {
                let raw = fs::read_to_string(path)?;
                let record: AssuranceRecord = serde_yaml::from_str(&raw)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                records.push(record);
            }
        }

        Ok(records)
    }
}

fn validate_identifier(id: &str, label: &str) -> Result<()> {
    if id.trim().is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
        return Err(VwlError::InvalidTask(format!("Invalid {label} '{id}'")));
    }
    Ok(())
}

fn git_cmd(repo_root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_root);
    for var in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

fn git_output(repo_root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = git_cmd(repo_root)
        .args(args)
        .output()
        .map_err(|e| VwlError::GitCommandFailed(e.to_string()))?;
    if !output.status.success() {
        return Err(VwlError::GitCommandFailed(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

fn rev_parse_tree(repo_root: &Path, sha: &str) -> Result<String> {
    let spec = format!("{sha}^{{tree}}");
    let out = git_output(repo_root, &["rev-parse", "--verify", "--quiet", &spec])?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

fn diff_digest(repo_root: &Path, base: &str, candidate: &str) -> Result<String> {
    let diff = git_output(
        repo_root,
        &["diff", "--no-ext-diff", "--binary", base, candidate],
    )?;
    Ok(hex::encode(Sha256::digest(&diff)))
}

fn tracked_files_changed(repo_root: &Path, base: &str, candidate: &str) -> Result<Vec<String>> {
    let out = git_output(
        repo_root,
        &["diff", "--no-ext-diff", "--name-only", base, candidate],
    )?;
    let mut files: Vec<String> = String::from_utf8_lossy(&out)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    files.sort();
    Ok(files)
}

fn untracked_manifest(repo_root: &Path) -> Result<Vec<UntrackedManifestEntry>> {
    let out = git_output(repo_root, &["ls-files", "--others", "--exclude-standard"])?;
    let mut entries = Vec::new();
    for rel in String::from_utf8_lossy(&out)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let full_path = repo_root.join(rel);
        let metadata = fs::metadata(&full_path)?;
        let sha256 = if metadata.len() > UNTRACKED_MAX_BYTES {
            UNTRACKED_TOO_LARGE.to_string()
        } else {
            let bytes = fs::read(&full_path)?;
            hex::encode(Sha256::digest(&bytes))
        };
        entries.push(UntrackedManifestEntry {
            path: rel.to_string(),
            sha256,
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
