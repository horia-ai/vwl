//! Project-scoped, role-scoped harness spawn isolation. A spawned agent must see only this
//! project's skills/agents and the MCP servers its role is allowed to use, never the user's global
//! harness config, and never ambient high-privilege credentials. Isolation is reported honestly:
//! `Full` only where the harness exposes a contract VWL can enforce, otherwise `Partial`/`None`.

use crate::error::{Result, VwlError};
use crate::git::GitInspector;
use crate::sandbox::SCRUBBED_SENSITIVE_ENV_VARS;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationLevel {
    Full,
    Partial,
    None,
}

impl IsolationLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Full => "FULL",
            Self::Partial => "PARTIAL",
            Self::None => "NONE",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SpawnPlan {
    pub harness: String,
    pub role: String,
    pub level: IsolationLevel,
    pub env_set: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub args: Vec<String>,
    pub allowed_mcps: Vec<String>,
    pub notes: Vec<String>,
    pub config_dir: Option<PathBuf>,
}

impl SpawnPlan {
    /// Fail closed for callers that demand full isolation (`VWL_STRICT_ISOLATION=1`).
    pub fn require_full(&self) -> Result<()> {
        if self.level == IsolationLevel::Full {
            return Ok(());
        }
        Err(VwlError::InvalidTask(format!(
            "ISOLATION_REQUIRED: harness '{}' is {} isolated for role '{}': {}",
            self.harness,
            self.level.as_str(),
            self.role,
            self.notes.join("; ")
        )))
    }
}

pub struct SpawnIsolation;

fn role_slug(role: &str) -> &'static str {
    match role.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "spec_writer" | "spec" | "specwriter" => "spec-writer",
        "validator" | "verifier" => "validator",
        _ => "developer",
    }
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// `${VAR}` references used by a role's MCP servers (these env vars must stay available to it).
fn env_refs(servers: &Map<String, Value>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for s in servers.values() {
        if let Some(env) = s.get("env").and_then(|e| e.as_object()) {
            for v in env.values().filter_map(|v| v.as_str()) {
                if let Some(name) = v.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
                    out.insert(name.to_string());
                }
            }
        }
    }
    out
}

fn to_opencode_env(v: &str) -> String {
    match v.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
        Some(name) => format!("{{env:{name}}}"),
        None => v.to_string(),
    }
}

impl SpawnIsolation {
    pub fn plan(project_root: &Path, harness: &str, role: &str) -> Result<SpawnPlan> {
        let slug = role_slug(role);
        let main_root = GitInspector::main_checkout_root(project_root).ok();

        // Role profile: this checkout first, then the main checkout (linked worktrees).
        let profile = std::iter::once(project_root.to_path_buf())
            .chain(main_root.clone())
            .find_map(|root| {
                read_json(&root.join(".vwl").join("mcp").join(format!("{slug}.json")))
            });
        let servers: Map<String, Value> = profile
            .as_ref()
            .and_then(|p| p.get("mcpServers"))
            .and_then(|s| s.as_object())
            .cloned()
            .unwrap_or_default();
        let allowed: Vec<String> = servers.keys().cloned().collect();

        // Project servers present in harness config that this role may not use.
        let project_servers: BTreeSet<String> = read_json(&project_root.join("opencode.json"))
            .and_then(|c| c.get("mcp").and_then(|m| m.as_object()).cloned())
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        let denied: Vec<String> = project_servers
            .iter()
            .filter(|n| !allowed.contains(n))
            .cloned()
            .collect();

        let keep_env = env_refs(&servers);
        let mut env_remove: Vec<String> = SCRUBBED_SENSITIVE_ENV_VARS
            .iter()
            .map(|s| s.to_string())
            .chain(["GITHUB_PERSONAL_ACCESS_TOKEN".to_string()])
            .filter(|v| !keep_env.contains(v))
            .collect();
        env_remove.sort();
        env_remove.dedup();

        let seed = format!("{}|{}|{}", project_root.display(), harness, slug);
        let iso = std::env::temp_dir().join("vwl-spawn").join(format!(
            "{}-{}-{}",
            &hex::encode(Sha256::digest(seed.as_bytes()))[..12],
            slug,
            harness
        ));

        let mut plan = SpawnPlan {
            harness: harness.to_string(),
            role: slug.to_string(),
            level: IsolationLevel::None,
            env_set: Vec::new(),
            env_remove,
            args: Vec::new(),
            allowed_mcps: allowed,
            notes: Vec::new(),
            config_dir: None,
        };

        match harness {
            "opencode" => {
                let mut oc_mcp = Map::new();
                for (name, s) in &servers {
                    let mut cmd = vec![s
                        .get("command")
                        .and_then(|c| c.as_str())
                        .unwrap_or("")
                        .to_string()];
                    if let Some(args) = s.get("args").and_then(|a| a.as_array()) {
                        cmd.extend(args.iter().filter_map(|a| a.as_str()).map(str::to_string));
                    }
                    let mut entry = json!({"type": "local", "command": cmd, "enabled": true});
                    if let Some(env) = s.get("env").and_then(|e| e.as_object()) {
                        let envs: Map<String, Value> = env
                            .iter()
                            .map(|(k, v)| {
                                (k.clone(), json!(to_opencode_env(v.as_str().unwrap_or(""))))
                            })
                            .collect();
                        entry["environment"] = Value::Object(envs);
                    }
                    oc_mcp.insert(name.clone(), entry);
                }
                let dir = iso.join("opencode");
                fs::create_dir_all(&dir)?;
                fs::write(
                    dir.join("opencode.json"),
                    serde_json::to_string_pretty(&json!({
                        "$schema": "https://opencode.ai/config.json",
                        "mcp": oc_mcp,
                    }))
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?,
                )?;
                let off: Map<String, Value> = denied
                    .iter()
                    .map(|n| (n.clone(), json!({"enabled": false})))
                    .collect();
                plan.env_set = vec![
                    ("XDG_CONFIG_HOME".into(), iso.display().to_string()),
                    (
                        "OPENCODE_CONFIG_CONTENT".into(),
                        json!({"mcp": off}).to_string(),
                    ),
                    ("OPENCODE_DISABLE_CLAUDE_CODE".into(), "1".into()),
                ];
                plan.level = IsolationLevel::Full;
                plan.config_dir = Some(iso);
            }
            "claude" => {
                fs::create_dir_all(&iso)?;
                let cfg = iso.join("mcp.json");
                fs::write(
                    &cfg,
                    serde_json::to_string_pretty(&json!({"mcpServers": servers}))
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?,
                )?;
                plan.args = vec![
                    "--strict-mcp-config".into(),
                    "--mcp-config".into(),
                    cfg.display().to_string(),
                ];
                plan.level = IsolationLevel::Partial;
                plan.notes.push(
                    "MCP servers are role-scoped (strict); user-global ~/.claude skills/agents/settings still load".into(),
                );
                plan.config_dir = Some(iso);
            }
            other => {
                plan.notes.push(format!(
                    "harness '{other}' is not isolated by VWL yet: it may load user-global skills/MCPs (only credential scrubbing applies)"
                ));
            }
        }
        Ok(plan)
    }
}
