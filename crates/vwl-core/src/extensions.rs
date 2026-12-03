//! Project-defined skills and MCPs (`.vwl/extensions.yaml`): a registry with role allowlists and
//! sha256 digest pins. Extensions are additive (they can never shadow a built-in skill or the
//! reserved VWL MCPs), secrets are referenced by name only, and `harness refresh` renders them
//! only into the role profiles that are allowed to use them.

use crate::error::{Result, VwlError};
use crate::skills;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const VALID_ROLES: &[&str] = &["spec_writer", "developer", "validator"];
const RESERVED_MCPS: &[&str] = &["vwl-stripe", "github"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillEntry {
    pub name: String,
    /// Repository-relative path to SKILL.md.
    pub path: String,
    pub sha256: String,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpSpec {
    pub name: String,
    pub command: Vec<String>,
    /// Environment values must be `${VAR}` references; literals are rejected.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpEntry {
    #[serde(flatten)]
    pub spec: McpSpec,
    pub sha256: String,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtensionManifest {
    #[serde(default = "one")]
    pub version: u32,
    #[serde(default)]
    pub skills: Vec<SkillEntry>,
    #[serde(default)]
    pub mcps: Vec<McpEntry>,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleProfile {
    pub role: String,
    pub skills: Vec<String>,
    pub mcps: Vec<McpSpec>,
}

pub struct ExtensionRegistry {
    repo_root: PathBuf,
}

pub fn normalize_role(raw: &str) -> Result<String> {
    let r = raw.trim().to_ascii_lowercase().replace('-', "_");
    let r = match r.as_str() {
        "spec" | "specwriter" => "spec_writer".to_string(),
        "dev" => "developer".to_string(),
        "verifier" => "validator".to_string(),
        _ => r,
    };
    if VALID_ROLES.contains(&r.as_str()) {
        Ok(r)
    } else {
        Err(VwlError::InvalidTask(format!(
            "Unknown role '{raw}' (expected spec_writer, developer, validator)"
        )))
    }
}

fn normalize_roles(roles: &[String]) -> Result<Vec<String>> {
    if roles.is_empty() {
        return Err(VwlError::InvalidTask(
            "At least one role is required (explicit allowlist; nothing is granted by default)"
                .to_string(),
        ));
    }
    let mut out: Vec<String> = roles
        .iter()
        .map(|r| normalize_role(r))
        .collect::<Result<_>>()?;
    out.sort();
    out.dedup();
    Ok(out)
}

fn is_env_reference(v: &str) -> bool {
    v.len() > 3
        && v.starts_with("${")
        && v.ends_with('}')
        && v[2..v.len() - 1]
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn mcp_digest(spec: &McpSpec) -> String {
    let canonical = serde_json::to_string(&serde_json::to_value(spec).expect("spec serializes"))
        .expect("value serializes");
    hex::encode(Sha256::digest(canonical.as_bytes()))
}

impl ExtensionRegistry {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            repo_root: repo_root.to_path_buf(),
        }
    }

    fn manifest_path(&self) -> PathBuf {
        self.repo_root.join(".vwl").join("extensions.yaml")
    }

    pub fn load(&self) -> Result<ExtensionManifest> {
        let p = self.manifest_path();
        if !p.exists() {
            return Ok(ExtensionManifest {
                version: 1,
                ..Default::default()
            });
        }
        serde_yaml::from_str(&fs::read_to_string(&p)?)
            .map_err(|e| VwlError::SerializationError(format!("{}: {e}", p.display())))
    }

    fn save(&self, m: &ExtensionManifest) -> Result<()> {
        let p = self.manifest_path();
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml =
            serde_yaml::to_string(m).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(p, yaml)?;
        Ok(())
    }

    pub fn add_skill(&self, skill_md: &Path, roles: &[String]) -> Result<SkillEntry> {
        let roles = normalize_roles(roles)?;
        if skill_md.file_name().and_then(|n| n.to_str()) != Some("SKILL.md") || !skill_md.is_file()
        {
            return Err(VwlError::InvalidTask(format!(
                "'{}' is not an existing SKILL.md file",
                skill_md.display()
            )));
        }
        let abs = skill_md.canonicalize()?;
        let root = self.repo_root.canonicalize()?;
        let rel = abs.strip_prefix(&root).map_err(|_| {
            VwlError::InvalidTask(
                "Skill must live inside this repository (extensions are project-scoped)"
                    .to_string(),
            )
        })?;
        let name = abs
            .parent()
            .and_then(|d| d.file_name())
            .and_then(|n| n.to_str())
            .ok_or_else(|| VwlError::InvalidTask("Cannot derive skill name".to_string()))?
            .to_string();
        if skills::list_skills().iter().any(|(n, _)| *n == name) {
            return Err(VwlError::InvalidTask(format!(
                "'{name}' is a built-in VWL skill and cannot be shadowed by an extension"
            )));
        }
        let entry = SkillEntry {
            name: name.clone(),
            path: rel.to_string_lossy().to_string(),
            sha256: hex::encode(Sha256::digest(fs::read(&abs)?)),
            roles,
        };
        let mut m = self.load()?;
        m.skills.retain(|s| s.name != name);
        m.skills.push(entry.clone());
        m.skills.sort_by(|a, b| a.name.cmp(&b.name));
        self.save(&m)?;
        Ok(entry)
    }

    pub fn add_mcp(&self, spec: &McpSpec, roles: &[String]) -> Result<McpEntry> {
        let roles = normalize_roles(roles)?;
        if spec.name.trim().is_empty() || spec.command.is_empty() {
            return Err(VwlError::InvalidTask(
                "MCP needs a name and a command".to_string(),
            ));
        }
        if RESERVED_MCPS.contains(&spec.name.as_str())
            || spec.command.iter().any(|c| c.contains("stripe-mcp"))
        {
            return Err(VwlError::InvalidTask(format!(
                "'{}' is a reserved VWL MCP (treasury/operator or role-managed) and cannot be registered as an extension",
                spec.name
            )));
        }
        for (k, v) in &spec.env {
            if !is_env_reference(v) {
                return Err(VwlError::InvalidTask(format!(
                    "env {k} must be an environment reference like ${{{k}}}; literal secrets are never stored"
                )));
            }
        }
        let entry = McpEntry {
            spec: spec.clone(),
            sha256: mcp_digest(spec),
            roles,
        };
        let mut m = self.load()?;
        if let Some(existing) = m.mcps.iter().find(|e| e.spec.name == spec.name) {
            if existing.sha256 != entry.sha256 {
                return Err(VwlError::InvalidTask(format!(
                    "MCP '{}' is already registered with a different definition; extensions are monotonic (remove it explicitly first)",
                    spec.name
                )));
            }
            let mut merged = existing.roles.clone();
            merged.extend(entry.roles.clone());
            merged.sort();
            merged.dedup();
            let updated = McpEntry {
                roles: merged,
                ..entry
            };
            m.mcps.retain(|e| e.spec.name != spec.name);
            m.mcps.push(updated.clone());
            m.mcps.sort_by(|a, b| a.spec.name.cmp(&b.spec.name));
            self.save(&m)?;
            return Ok(updated);
        }
        m.mcps.push(entry.clone());
        m.mcps.sort_by(|a, b| a.spec.name.cmp(&b.spec.name));
        self.save(&m)?;
        Ok(entry)
    }

    /// Digest drift (edited SKILL.md, hand-edited manifest) as human-readable problems.
    pub fn verify(&self) -> Result<Vec<String>> {
        let m = self.load()?;
        let mut problems = Vec::new();
        for s in &m.skills {
            match fs::read(self.repo_root.join(&s.path)) {
                Ok(bytes) => {
                    if hex::encode(Sha256::digest(&bytes)) != s.sha256 {
                        problems.push(format!(
                            "skill '{}' digest mismatch (file changed since registration)",
                            s.name
                        ));
                    }
                }
                Err(_) => problems.push(format!("skill '{}' file missing at {}", s.name, s.path)),
            }
        }
        for e in &m.mcps {
            if mcp_digest(&e.spec) != e.sha256 {
                problems.push(format!(
                    "mcp '{}' digest mismatch (definition edited since registration)",
                    e.spec.name
                ));
            }
        }
        Ok(problems)
    }

    pub fn role_profile(&self, role: &str) -> Result<RoleProfile> {
        let role = normalize_role(role)?;
        let m = self.load()?;
        Ok(RoleProfile {
            skills: m
                .skills
                .iter()
                .filter(|s| s.roles.contains(&role))
                .map(|s| s.name.clone())
                .collect(),
            mcps: m
                .mcps
                .iter()
                .filter(|e| e.roles.contains(&role))
                .map(|e| e.spec.clone())
                .collect(),
            role,
        })
    }
}
