use crate::error::{Result, VwlError};
use crate::extensions::ExtensionRegistry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const KIT_SCHEMA_VERSION: u32 = 1;
pub const KIT_VERSION: &str = "1";

struct MandatorySkillSpec {
    name: &'static str,
    description: &'static str,
    body: &'static str,
}

const MANDATORY_SKILLS: &[MandatorySkillSpec] = &[
    MandatorySkillSpec {
        name: "vwl-triage",
        description: "Validator:Triage role grounding issues before they enter the work frontier",
        body: "- You are the VWL triage role for this repository.\n- Ground every intake in repository files or a reproducer command.\n- Start with `vwl triage <issue> [--file ...] [--repro ...]`.\n- Route clear work to spec and escalate ambiguous requests to humans.\n- Do not skip triage and jump straight into implementation.\n",
    },
    MandatorySkillSpec {
        name: "vwl-spec",
        description: "Adversarial spec writer producing falsifiable VWL tasks",
        body: "- You are the VWL spec writer for this repository.\n- Turn goals into falsifiable tasks with explicit acceptance commands.\n- Start with `vwl spec new --id <task-id> --objective \"...\" -a \"<cmd>\"`.\n- Reject subjective requirements and conversational drift.\n- Record invariants, edge cases, and failure semantics before development starts.\n",
    },
    MandatorySkillSpec {
        name: "vwl-developer",
        description: "Developer role that claims work, edits only the task worktree, and submits candidates",
        body: "- You are the VWL developer role for this repository.\n- Claim work with `vwl take [--task <task-id>]` and finish with `vwl finish`.\n- Work only inside the isolated task worktree created by VWL.\n- Follow strict TDD: failing test first, then the smallest fix.\n- Submit only real candidate commits; never fabricate completion.\n",
    },
    MandatorySkillSpec {
        name: "vwl-validator",
        description: "Independent validator role that checks candidates without implementer chat",
        body: "- You are the VWL validator role for this repository.\n- Verify candidates independently with `vwl validate [--task <task-id>]`.\n- Use only the task, candidate, and acceptance commands as ground truth.\n- Report defects with evidence instead of rewriting the candidate.\n- Keep validation isolated from developer conversational context.\n",
    },
    MandatorySkillSpec {
        name: "vwl-factory",
        description: "Verification factory role that executes the configured verification gates",
        body: "- You are the VWL verification factory role for this repository.\n- Run the verification factory with `vwl factory` commands from the validator workflow.\n- Execute the configured gates and record concrete evidence for each result.\n- Distinguish deterministic failures from judgment findings.\n- Never mark a candidate confirmed without the required gate evidence.\n",
    },
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KitManifestSkill {
    pub name: String,
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KitManifest {
    pub schema_version: u32,
    pub kit_version: String,
    pub core_version: String,
    pub skills: Vec<KitManifestSkill>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum KitSkillStatus {
    Ok,
    Modified,
    Missing,
}

impl KitSkillStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Modified => "MODIFIED",
            Self::Missing => "MISSING",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KitSkillReport {
    pub name: String,
    pub status: KitSkillStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KitReport {
    pub manifest_present: bool,
    pub core_version_matches: bool,
    pub kit_version_matches: bool,
    pub manifest: Option<KitManifest>,
    pub skills: Vec<KitSkillReport>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum KitInstallState {
    Created,
    Updated,
    Unchanged,
    Repaired,
    PreservedModified,
}

impl KitInstallState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Created => "CREATED",
            Self::Updated => "UPDATED",
            Self::Unchanged => "UNCHANGED",
            Self::Repaired => "REPAIRED",
            Self::PreservedModified => "PRESERVED_MODIFIED",
        }
    }

    pub fn changed(self) -> bool {
        !matches!(self, Self::Unchanged)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KitInstallItem {
    pub name: String,
    pub path: String,
    pub state: KitInstallState,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KitInstallReport {
    pub manifest: KitInstallItem,
    pub skills: Vec<KitInstallItem>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CapabilityKind {
    Skill,
    Mcp,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CapabilitySource {
    Mandatory,
    Project,
    Global,
}

impl CapabilitySource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mandatory => "mandatory",
            Self::Project => "project",
            Self::Global => "global",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapabilityDescriptor {
    pub name: String,
    pub kind: CapabilityKind,
    pub source: CapabilitySource,
    pub digest: Option<String>,
    #[serde(default)]
    pub roles: Vec<String>,
    pub authorized: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum DoctorFindingSeverity {
    Fatal,
    Degraded,
    Optional,
}

impl DoctorFindingSeverity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fatal => "FATAL",
            Self::Degraded => "DEGRADED",
            Self::Optional => "OPTIONAL",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DoctorFinding {
    pub severity: DoctorFindingSeverity,
    pub message: String,
}

pub struct Kit;

#[derive(Clone)]
struct DesiredSkill {
    name: String,
    path: String,
    content: String,
    sha256: String,
}

type RoleMap = BTreeMap<String, Vec<String>>;

#[derive(Default)]
struct GlobalCapabilities {
    skills: Vec<GlobalSkill>,
    mcps: Vec<String>,
}

#[derive(Clone)]
struct GlobalSkill {
    name: String,
    sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    Ok(sha256_hex(&fs::read(path)?))
}

fn render_skill(skill: &MandatorySkillSpec) -> String {
    format!(
        "---\nname: {}\ndescription: {}\n---\n\n{}",
        skill.name, skill.description, skill.body
    )
}

fn desired_skills() -> Vec<DesiredSkill> {
    MANDATORY_SKILLS
        .iter()
        .map(|skill| {
            let content = render_skill(skill);
            DesiredSkill {
                name: skill.name.to_string(),
                path: format!(".vwl/kit/skills/{}/SKILL.md", skill.name),
                sha256: sha256_hex(content.as_bytes()),
                content,
            }
        })
        .collect()
}

fn desired_manifest() -> KitManifest {
    KitManifest {
        schema_version: KIT_SCHEMA_VERSION,
        kit_version: KIT_VERSION.to_string(),
        core_version: env!("CARGO_PKG_VERSION").to_string(),
        skills: desired_skills()
            .into_iter()
            .map(|skill| KitManifestSkill {
                name: skill.name,
                path: skill.path,
                sha256: skill.sha256,
            })
            .collect(),
    }
}

fn manifest_path(repo_root: &Path) -> PathBuf {
    repo_root.join(".vwl").join("kit").join("manifest.yaml")
}

fn load_manifest_if_present(repo_root: &Path) -> Result<Option<KitManifest>> {
    let path = manifest_path(repo_root);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path)?;
    match serde_yaml::from_str::<KitManifest>(&raw) {
        Ok(manifest) => Ok(Some(manifest)),
        Err(_) => Ok(None),
    }
}

fn write_if_changed(path: &Path, contents: &str) -> Result<bool> {
    if path.exists() && fs::read_to_string(path).is_ok_and(|existing| existing == contents) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)?;
    Ok(true)
}

fn registry_role_maps(repo_root: &Path) -> Result<(RoleMap, RoleMap)> {
    let manifest = ExtensionRegistry::new(repo_root).load()?;
    let mut skill_roles = BTreeMap::new();
    let mut mcp_roles = BTreeMap::new();
    for skill in manifest.skills {
        skill_roles.insert(skill.name, skill.roles);
    }
    for mcp in manifest.mcps {
        mcp_roles.insert(mcp.spec.name, mcp.roles);
    }
    Ok((skill_roles, mcp_roles))
}

fn global_config_dir() -> Option<PathBuf> {
    match std::env::var("VWL_GLOBAL_CONFIG_DIR") {
        Ok(dir) if !dir.trim().is_empty() => Some(PathBuf::from(dir)),
        _ => std::env::var("HOME")
            .ok()
            .filter(|home| !home.trim().is_empty())
            .map(|home| PathBuf::from(home).join(".config").join("opencode")),
    }
}

fn load_global_capabilities() -> Result<GlobalCapabilities> {
    let Some(dir) = global_config_dir() else {
        return Ok(GlobalCapabilities::default());
    };

    let mut skills = Vec::new();
    let skills_dir = dir.join("skills");
    if let Ok(entries) = fs::read_dir(skills_dir) {
        for entry in entries.flatten() {
            let path = entry.path().join("SKILL.md");
            if !path.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            skills.push(GlobalSkill {
                name,
                sha256: sha256_file(&path)?,
            });
        }
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));

    let mut mcps = Vec::new();
    let opencode = dir.join("opencode.json");
    if opencode.is_file() {
        let json: Value = serde_json::from_str(&fs::read_to_string(opencode)?)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        if let Some(map) = json.get("mcp").and_then(|value| value.as_object()) {
            mcps.extend(map.keys().cloned());
            mcps.sort();
        }
    }

    Ok(GlobalCapabilities { skills, mcps })
}

pub fn detect_harness_adapters(repo_root: &Path) -> Vec<String> {
    let mut adapters = Vec::new();
    for (name, path) in [
        ("opencode", repo_root.join(".opencode")),
        ("claude", repo_root.join(".claude")),
        ("gemini", repo_root.join(".gemini")),
        ("agents", repo_root.join(".agents")),
    ] {
        if path.exists() {
            adapters.push(name.to_string());
        }
    }
    if repo_root
        .join(".github")
        .join("copilot-instructions.md")
        .exists()
    {
        adapters.push("copilot".to_string());
    }
    adapters
}

pub fn list_capabilities(repo_root: &Path) -> Result<Vec<CapabilityDescriptor>> {
    let manifest = load_manifest_if_present(repo_root)?;
    let desired = desired_skills();
    let (skill_roles, mcp_roles) = registry_role_maps(repo_root)?;
    let global = load_global_capabilities()?;

    let manifest_digests: BTreeMap<String, String> = manifest
        .as_ref()
        .map(|manifest| {
            manifest
                .skills
                .iter()
                .map(|skill| (skill.name.clone(), skill.sha256.clone()))
                .collect()
        })
        .unwrap_or_default();

    let mut capabilities = Vec::new();
    for skill in desired {
        capabilities.push(CapabilityDescriptor {
            name: skill.name.clone(),
            kind: CapabilityKind::Skill,
            source: CapabilitySource::Mandatory,
            digest: Some(
                manifest_digests
                    .get(&skill.name)
                    .cloned()
                    .unwrap_or(skill.sha256.clone()),
            ),
            roles: Vec::new(),
            authorized: true,
        });
    }

    let project = ExtensionRegistry::new(repo_root).load()?;
    for skill in project.skills {
        capabilities.push(CapabilityDescriptor {
            name: skill.name,
            kind: CapabilityKind::Skill,
            source: CapabilitySource::Project,
            digest: Some(skill.sha256),
            roles: skill.roles,
            authorized: true,
        });
    }
    for mcp in project.mcps {
        capabilities.push(CapabilityDescriptor {
            name: mcp.spec.name,
            kind: CapabilityKind::Mcp,
            source: CapabilitySource::Project,
            digest: Some(mcp.sha256),
            roles: mcp.roles,
            authorized: true,
        });
    }

    for skill in global.skills {
        let authorized = skill_roles.contains_key(&skill.name);
        capabilities.push(CapabilityDescriptor {
            name: skill.name.clone(),
            kind: CapabilityKind::Skill,
            source: CapabilitySource::Global,
            digest: Some(skill.sha256),
            roles: skill_roles.get(&skill.name).cloned().unwrap_or_default(),
            authorized,
        });
    }

    for name in global.mcps {
        let authorized = mcp_roles.contains_key(&name);
        capabilities.push(CapabilityDescriptor {
            name: name.clone(),
            kind: CapabilityKind::Mcp,
            source: CapabilitySource::Global,
            digest: None,
            roles: mcp_roles.get(&name).cloned().unwrap_or_default(),
            authorized,
        });
    }

    capabilities.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| match (a.kind, b.kind) {
                (CapabilityKind::Skill, CapabilityKind::Mcp) => std::cmp::Ordering::Less,
                (CapabilityKind::Mcp, CapabilityKind::Skill) => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            })
            .then_with(|| match (a.source, b.source) {
                (CapabilitySource::Mandatory, CapabilitySource::Project)
                | (CapabilitySource::Mandatory, CapabilitySource::Global)
                | (CapabilitySource::Project, CapabilitySource::Global) => std::cmp::Ordering::Less,
                (CapabilitySource::Project, CapabilitySource::Mandatory)
                | (CapabilitySource::Global, CapabilitySource::Mandatory)
                | (CapabilitySource::Global, CapabilitySource::Project) => {
                    std::cmp::Ordering::Greater
                }
                _ => std::cmp::Ordering::Equal,
            })
    });
    Ok(capabilities)
}

pub fn doctor_findings(repo_root: &Path) -> Result<Vec<DoctorFinding>> {
    let report = Kit::verify(repo_root)?;
    let mut findings = Vec::new();

    if !report.manifest_present {
        findings.push(DoctorFinding {
            severity: DoctorFindingSeverity::Degraded,
            message: "Project VWL Kit manifest is missing (.vwl/kit/manifest.yaml)".to_string(),
        });
    }
    if report.manifest_present && !report.kit_version_matches {
        findings.push(DoctorFinding {
            severity: DoctorFindingSeverity::Degraded,
            message: format!(
                "Project VWL Kit version mismatch (expected kit version {})",
                KIT_VERSION
            ),
        });
    }
    if report.manifest_present && !report.core_version_matches {
        findings.push(DoctorFinding {
            severity: DoctorFindingSeverity::Degraded,
            message: format!(
                "Project VWL Kit core version mismatch (expected core version {})",
                env!("CARGO_PKG_VERSION")
            ),
        });
    }

    for skill in &report.skills {
        match skill.status {
            KitSkillStatus::Modified => findings.push(DoctorFinding {
                severity: DoctorFindingSeverity::Fatal,
                message: format!(
                    "Mandatory Project VWL Kit skill '{}' is MODIFIED",
                    skill.name
                ),
            }),
            KitSkillStatus::Missing => findings.push(DoctorFinding {
                severity: DoctorFindingSeverity::Fatal,
                message: format!(
                    "Mandatory Project VWL Kit skill '{}' is MISSING",
                    skill.name
                ),
            }),
            KitSkillStatus::Ok => {}
        }
    }

    let global = load_global_capabilities()?;
    let global_skills: BTreeSet<String> =
        global.skills.into_iter().map(|skill| skill.name).collect();
    let global_mcps: BTreeSet<String> = global.mcps.into_iter().collect();
    let project = ExtensionRegistry::new(repo_root).load()?;
    for skill in project.skills {
        if !global_skills.contains(&skill.name) {
            findings.push(DoctorFinding {
                severity: DoctorFindingSeverity::Optional,
                message: format!(
                    "Global skill '{}' authorized by the project registry is not available in the global OpenCode config",
                    skill.name
                ),
            });
        }
    }
    for mcp in project.mcps {
        if !global_mcps.contains(&mcp.spec.name) {
            findings.push(DoctorFinding {
                severity: DoctorFindingSeverity::Optional,
                message: format!(
                    "Global MCP '{}' authorized by the project registry is not available in the global OpenCode config",
                    mcp.spec.name
                ),
            });
        }
    }

    Ok(findings)
}

impl Kit {
    pub fn install(repo_root: &Path, repair: bool) -> Result<KitInstallReport> {
        let desired_manifest = desired_manifest();
        let desired_skills = desired_skills();
        let current_manifest = load_manifest_if_present(repo_root)?;
        let current_digests: BTreeMap<String, String> = current_manifest
            .as_ref()
            .map(|manifest| {
                manifest
                    .skills
                    .iter()
                    .map(|skill| (skill.name.clone(), skill.sha256.clone()))
                    .collect()
            })
            .unwrap_or_default();

        let mut skills = Vec::new();
        for desired in desired_skills {
            let path = repo_root.join(&desired.path);
            let state = match fs::read(&path) {
                Ok(existing) => {
                    let existing_digest = sha256_hex(&existing);
                    let expected_old = current_digests.get(&desired.name);
                    if existing_digest == desired.sha256 {
                        KitInstallState::Unchanged
                    } else if expected_old.is_some_and(|digest| digest == &existing_digest) {
                        fs::write(&path, desired.content.as_bytes())?;
                        KitInstallState::Updated
                    } else if repair {
                        fs::write(&path, desired.content.as_bytes())?;
                        KitInstallState::Repaired
                    } else {
                        KitInstallState::PreservedModified
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    if let Some(parent) = path.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&path, desired.content.as_bytes())?;
                    KitInstallState::Created
                }
                Err(err) => return Err(err.into()),
            };
            skills.push(KitInstallItem {
                name: desired.name,
                path: desired.path,
                state,
            });
        }

        let manifest_yaml = serde_yaml::to_string(&desired_manifest)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let manifest_path = manifest_path(repo_root);
        let manifest_state = if !manifest_path.exists() {
            write_if_changed(&manifest_path, &manifest_yaml)?;
            KitInstallState::Created
        } else if write_if_changed(&manifest_path, &manifest_yaml)? {
            KitInstallState::Updated
        } else {
            KitInstallState::Unchanged
        };

        Ok(KitInstallReport {
            manifest: KitInstallItem {
                name: "manifest".to_string(),
                path: ".vwl/kit/manifest.yaml".to_string(),
                state: manifest_state,
            },
            skills,
        })
    }

    pub fn verify(repo_root: &Path) -> Result<KitReport> {
        let manifest_present = manifest_path(repo_root).exists();
        let manifest = load_manifest_if_present(repo_root)?;
        let desired = desired_skills();
        let desired_digests: BTreeMap<String, String> = desired
            .iter()
            .map(|skill| (skill.name.clone(), skill.sha256.clone()))
            .collect();
        let manifest_digests: BTreeMap<String, String> = manifest
            .as_ref()
            .map(|manifest| {
                manifest
                    .skills
                    .iter()
                    .map(|skill| (skill.name.clone(), skill.sha256.clone()))
                    .collect()
            })
            .unwrap_or_default();

        let skills = desired
            .into_iter()
            .map(|skill| {
                let path = repo_root.join(&skill.path);
                let status = match fs::read(&path) {
                    Ok(bytes) => {
                        let actual = sha256_hex(&bytes);
                        let expected = manifest_digests
                            .get(&skill.name)
                            .cloned()
                            .or_else(|| desired_digests.get(&skill.name).cloned())
                            .unwrap_or(skill.sha256.clone());
                        if actual == expected {
                            KitSkillStatus::Ok
                        } else {
                            KitSkillStatus::Modified
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        KitSkillStatus::Missing
                    }
                    Err(_) => KitSkillStatus::Missing,
                };
                KitSkillReport {
                    name: skill.name,
                    status,
                }
            })
            .collect();

        let kit_version_matches = manifest.as_ref().is_some_and(|manifest| {
            manifest.schema_version == KIT_SCHEMA_VERSION
                && manifest.kit_version == KIT_VERSION
                && manifest.skills.len() == MANDATORY_SKILLS.len()
        });
        let core_version_matches = manifest
            .as_ref()
            .is_some_and(|manifest| manifest.core_version == env!("CARGO_PKG_VERSION"));

        Ok(KitReport {
            manifest_present,
            core_version_matches,
            kit_version_matches,
            manifest,
            skills,
        })
    }
}
