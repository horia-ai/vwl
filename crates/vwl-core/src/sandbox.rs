use crate::error::{Result, VwlError};
use crate::supervisor::compute_workspace_tree_digest;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SandboxDriver {
    IsolatedWorktree,
    ContainerDocker,
    ContainerPodman,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NetworkPolicy {
    Disabled,
    RestrictedAllowedHosts(Vec<String>),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GitPublicationMode {
    VwlNative,
    GithubPrCompat,
}

pub const SCRUBBED_SENSITIVE_ENV_VARS: &[&str] = &[
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "ATRIFAN_GITHUB_PAT_TOKEN",
    "STRIPE_SECRET_KEY",
    "PRIVATE_KEY",
];

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut stack: Vec<Component<'_>> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(stack.last(), Some(Component::Normal(_))) {
                    stack.pop();
                } else {
                    stack.push(comp);
                }
            }
            other => stack.push(other),
        }
    }
    stack.iter().collect()
}

/// Hardened bootstrap sandbox boundary definition (Section 31, #255).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SandboxProfile {
    pub sandbox_id: String,
    pub repo_root: PathBuf,
    pub workspace_root: PathBuf,
    #[serde(default)]
    pub read_only_mounts: Vec<PathBuf>,
    pub network_policy: NetworkPolicy,
    #[serde(default)]
    pub allowed_commands: Vec<String>,
    pub driver: SandboxDriver,
    pub publication_profile: GitPublicationMode,
}

impl SandboxProfile {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sandbox_id: impl Into<String>,
        repo_root: PathBuf,
        workspace_root: PathBuf,
        read_only_mounts: Vec<PathBuf>,
        network_policy: NetworkPolicy,
        allowed_commands: Vec<String>,
        driver: SandboxDriver,
        publication_profile: GitPublicationMode,
    ) -> Result<Self> {
        let sandbox_id = sandbox_id.into();
        if sandbox_id.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "SandboxProfile sandbox_id cannot be empty".to_string(),
            ));
        }

        let norm_repo = normalize_lexical(&repo_root);
        let norm_ws = normalize_lexical(&workspace_root);
        Ok(Self {
            sandbox_id,
            repo_root: norm_repo,
            workspace_root: norm_ws,
            read_only_mounts: read_only_mounts
                .into_iter()
                .map(|p| normalize_lexical(&p))
                .collect(),
            network_policy,
            allowed_commands,
            driver,
            publication_profile,
        })
    }

    pub fn compute_digest(&self) -> String {
        let json = serde_json::to_string(self).unwrap_or_default();
        hex::encode(Sha256::digest(json.as_bytes()))
    }

    pub fn validate_write_path(&self, target: &Path) -> Result<PathBuf> {
        let joined = if target.is_absolute() {
            target.to_path_buf()
        } else {
            self.workspace_root.join(target)
        };
        let normalized = normalize_lexical(&joined);

        let rel = normalized.strip_prefix(&self.workspace_root).map_err(|_| {
            VwlError::VerificationFailed(format!(
                "INTEGRITY_FAILURE: Write target '{}' escapes sandbox worktree '{}'",
                normalized.display(),
                self.workspace_root.display()
            ))
        })?;

        if rel
            .components()
            .any(|c| matches!(c, Component::Normal(s) if s == ".vwl" || s == ".git"))
        {
            return Err(VwlError::VerificationFailed(format!(
                "INTEGRITY_FAILURE: Protected internal VWL/Git path '{}' cannot be directly written inside agent sandbox",
                normalized.display()
            )));
        }

        for ro in &self.read_only_mounts {
            if normalized.starts_with(ro) {
                return Err(VwlError::VerificationFailed(format!(
                    "INTEGRITY_FAILURE: Target '{}' falls inside read-only mount '{}'",
                    normalized.display(),
                    ro.display()
                )));
            }
        }

        Ok(normalized)
    }

    pub fn scrub_environment(&self, env_vars: &HashMap<String, String>) -> HashMap<String, String> {
        env_vars
            .iter()
            .filter(|(k, _)| !SCRUBBED_SENSITIVE_ENV_VARS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    pub fn validate_command(&self, command: &str) -> Result<()> {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return Err(VwlError::VerificationFailed(
                "Sandbox command cannot be empty".to_string(),
            ));
        }

        if self.publication_profile == GitPublicationMode::VwlNative {
            let lower = trimmed.to_ascii_lowercase();
            if lower.contains("gh pr create") || lower.contains("git push") {
                return Err(VwlError::VerificationFailed(format!(
                    "PR_CREATION_NOT_PERMITTED: Direct remote push / PR command '{}' forbidden for sandbox '{}'",
                    trimmed, self.sandbox_id
                )));
            }
        }

        if !self.allowed_commands.is_empty() {
            let allowed = self
                .allowed_commands
                .iter()
                .any(|prefix| trimmed == prefix || trimmed.starts_with(&format!("{} ", prefix)));
            if !allowed {
                return Err(VwlError::VerificationFailed(format!(
                    "SANDBOX_POLICY_VIOLATION: Command '{}' not permitted by SandboxProfile '{}'",
                    trimmed, self.sandbox_id
                )));
            }
        }

        Ok(())
    }
}

/// Verifies that a workspace Git/filesystem tree was not mutated post-gate execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeStabilityGuard {
    workspace_root: PathBuf,
    baseline_tree_digest: String,
}

impl TreeStabilityGuard {
    pub fn capture(workspace_root: &Path) -> Result<Self> {
        if !workspace_root.exists() {
            return Err(VwlError::VerificationFailed(format!(
                "Workspace '{}' does not exist",
                workspace_root.display()
            )));
        }
        let baseline_tree_digest = compute_workspace_tree_digest(workspace_root);
        Ok(Self {
            workspace_root: workspace_root.to_path_buf(),
            baseline_tree_digest,
        })
    }

    pub fn baseline_digest(&self) -> &str {
        &self.baseline_tree_digest
    }

    pub fn verify_unchanged(&self) -> Result<()> {
        let current = compute_workspace_tree_digest(&self.workspace_root);
        if current != self.baseline_tree_digest {
            return Err(VwlError::VerificationFailed(format!(
                "EVIDENCE_FAILURE: Candidate tree mutated after gate capture (expected {}, observed {})",
                self.baseline_tree_digest, current
            )));
        }
        Ok(())
    }
}
