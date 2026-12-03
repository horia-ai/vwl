//! Where `/report` (VWL product/support feedback) goes. Decided by the VWL distribution or by trusted
//! user/Org configuration, never by the customer Project (wiki v7.6 §537, §551).

use crate::error::{Result, VwlError};
use serde::Deserialize;
use std::path::Path;

/// Canonical support repository baked into this distribution. A release channel may change it at build time
/// with `VWL_SUPPORT_REPO`; a customer Project cannot.
pub const DISTRIBUTION_SUPPORT_REPO: &str = match option_env!("VWL_SUPPORT_REPO") {
    Some(r) => r,
    None => "horia-ai/vwl",
};

/// Project-file keys that look like attempts to redirect support reports. They are ignored and surfaced.
const PROJECT_OVERRIDE_KEYS: [&str; 5] = [
    "support_repo",
    "support_url",
    "report_target",
    "report_url",
    "support",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupportSource {
    Distribution,
    UserConfig,
}

#[derive(Debug, Clone)]
pub struct SupportTarget {
    pub repo: String,
    pub source: SupportSource,
    pub ignored_project_overrides: Vec<String>,
}

#[derive(Deserialize)]
struct UserSupportConfig {
    repo: String,
}

impl SupportTarget {
    pub fn validate_repo(repo: &str) -> Result<()> {
        let invalid = |why: &str| {
            VwlError::InvalidTask(format!(
                "SUPPORT_TARGET_INVALID: '{repo}' {why}; expected owner/repo"
            ))
        };
        let (owner, name) = repo.split_once('/').ok_or_else(|| invalid("has no '/'"))?;
        let ok = |s: &str| {
            !s.is_empty()
                && s != "."
                && s != ".."
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        if !ok(owner) || !ok(name) {
            return Err(invalid("contains characters outside [A-Za-z0-9._-]"));
        }
        Ok(())
    }

    /// `vwl_home` is the per-user VWL home (trusted, outside the Project working tree).
    pub fn resolve(repo_root: &Path, vwl_home: &Path) -> Result<Self> {
        let ignored = ignored_project_overrides(repo_root);
        let user_cfg = vwl_home.join("support.yaml");
        if user_cfg.is_file() {
            let raw = std::fs::read_to_string(&user_cfg)?;
            let cfg: UserSupportConfig = serde_yaml::from_str(&raw).map_err(|e| {
                VwlError::InvalidTask(format!("SUPPORT_TARGET_INVALID: support.yaml: {e}"))
            })?;
            Self::validate_repo(&cfg.repo)?;
            return Ok(Self {
                repo: cfg.repo,
                source: SupportSource::UserConfig,
                ignored_project_overrides: ignored,
            });
        }
        Self::validate_repo(DISTRIBUTION_SUPPORT_REPO)?;
        Ok(Self {
            repo: DISTRIBUTION_SUPPORT_REPO.to_string(),
            source: SupportSource::Distribution,
            ignored_project_overrides: ignored,
        })
    }
}

fn ignored_project_overrides(repo_root: &Path) -> Vec<String> {
    let path = repo_root.join(".vwl").join("project.yaml");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(serde_yaml::Value::Mapping(map)) = serde_yaml::from_str::<serde_yaml::Value>(&raw)
    else {
        return Vec::new();
    };
    PROJECT_OVERRIDE_KEYS
        .iter()
        .filter(|k| map.contains_key(serde_yaml::Value::String((**k).to_string())))
        .map(|k| (*k).to_string())
        .collect()
}
