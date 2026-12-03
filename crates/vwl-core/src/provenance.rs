use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const UNKNOWN_PROVENANCE: &str = "UNKNOWN";

fn normalize_or_unknown(val: Option<String>) -> String {
    match val {
        Some(v) if !v.trim().is_empty() => v.trim().to_string(),
        _ => UNKNOWN_PROVENANCE.to_string(),
    }
}

/// Capability matrix declaring what each agent harness can control and reliably observe (Section 173).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HarnessCapabilityMatrix {
    pub harness: String,
    pub supports_model_selection: bool,
    pub supports_resolved_model_observation: bool,
    pub supports_effort_control: bool,
    pub supports_resolved_effort_observation: bool,
    pub supports_subagent_parent_id: bool,
    pub supports_sandbox_env: bool,
}

impl HarnessCapabilityMatrix {
    pub fn for_harness(harness: &str) -> Self {
        match harness.trim().to_ascii_lowercase().as_str() {
            "opencode" => Self {
                harness: "opencode".to_string(),
                supports_model_selection: true,
                supports_resolved_model_observation: false,
                supports_effort_control: true,
                supports_resolved_effort_observation: false,
                supports_subagent_parent_id: true,
                supports_sandbox_env: true,
            },
            "gemini" => Self {
                harness: "gemini".to_string(),
                supports_model_selection: true,
                supports_resolved_model_observation: false,
                supports_effort_control: true,
                supports_resolved_effort_observation: false,
                supports_subagent_parent_id: true,
                supports_sandbox_env: true,
            },
            "claude" => Self {
                harness: "claude".to_string(),
                supports_model_selection: true,
                supports_resolved_model_observation: true,
                supports_effort_control: true,
                supports_resolved_effort_observation: false,
                supports_subagent_parent_id: true,
                supports_sandbox_env: true,
            },
            "copilot" => Self {
                harness: "copilot".to_string(),
                supports_model_selection: false,
                supports_resolved_model_observation: false,
                supports_effort_control: false,
                supports_resolved_effort_observation: false,
                supports_subagent_parent_id: false,
                supports_sandbox_env: true,
            },
            "codex" => Self {
                harness: "codex".to_string(),
                supports_model_selection: true,
                supports_resolved_model_observation: false,
                supports_effort_control: true,
                supports_resolved_effort_observation: false,
                supports_subagent_parent_id: true,
                supports_sandbox_env: true,
            },
            other => Self {
                harness: other.to_string(),
                supports_model_selection: false,
                supports_resolved_model_observation: false,
                supports_effort_control: false,
                supports_resolved_effort_observation: false,
                supports_subagent_parent_id: false,
                supports_sandbox_env: false,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HarnessInfo {
    pub name: String,
    pub version: String,
    pub adapter_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderProvenance {
    pub requested: String,
    pub resolved: String,
}

impl ProviderProvenance {
    pub fn new(requested: impl Into<String>, resolved: Option<String>) -> Self {
        Self {
            requested: requested.into(),
            resolved: normalize_or_unknown(resolved),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelProvenance {
    pub requested: String,
    pub resolved: String,
    pub family: String,
}

impl ModelProvenance {
    pub fn new(
        requested: impl Into<String>,
        resolved: Option<String>,
        family: Option<String>,
    ) -> Self {
        Self {
            requested: requested.into(),
            resolved: normalize_or_unknown(resolved),
            family: normalize_or_unknown(family),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReasoningProvenance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_effort: Option<String>,
    pub resolved_effort: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_native_setting: Option<String>,
}

impl ReasoningProvenance {
    pub fn new(
        requested_effort: Option<String>,
        resolved_effort: Option<String>,
        provider_native_setting: Option<String>,
    ) -> Self {
        Self {
            requested_effort,
            resolved_effort: normalize_or_unknown(resolved_effort),
            provider_native_setting,
        }
    }
}

/// Canonical requested/resolved AI execution provenance bound to policy digests (Section 172).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AIExecutionProvenance {
    pub execution_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_execution_id: Option<String>,
    pub harness: HarnessInfo,
    pub provider: ProviderProvenance,
    pub model: ModelProvenance,
    pub reasoning: ReasoningProvenance,
    pub role: String,
    pub agent_profile_digest: String,
    pub prompt_policy_digest: String,
    pub skills_digest: String,
    pub tool_policy_digest: String,
    pub context_manifest_digest: String,
    pub sandbox_profile_digest: String,
}

impl AIExecutionProvenance {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        execution_id: impl Into<String>,
        parent_execution_id: Option<String>,
        harness: HarnessInfo,
        provider: ProviderProvenance,
        model: ModelProvenance,
        reasoning: ReasoningProvenance,
        role: impl Into<String>,
        agent_profile_digest: impl Into<String>,
        prompt_policy_digest: impl Into<String>,
        skills_digest: impl Into<String>,
        tool_policy_digest: impl Into<String>,
        context_manifest_digest: impl Into<String>,
        sandbox_profile_digest: impl Into<String>,
    ) -> Result<Self> {
        let execution_id = execution_id.into();
        let role = role.into();
        if execution_id.trim().is_empty() || role.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "AIExecutionProvenance execution_id and role must be non-empty".to_string(),
            ));
        }

        Ok(Self {
            execution_id,
            parent_execution_id,
            harness,
            provider,
            model,
            reasoning,
            role,
            agent_profile_digest: agent_profile_digest.into(),
            prompt_policy_digest: prompt_policy_digest.into(),
            skills_digest: skills_digest.into(),
            tool_policy_digest: tool_policy_digest.into(),
            context_manifest_digest: context_manifest_digest.into(),
            sandbox_profile_digest: sandbox_profile_digest.into(),
        })
    }
}

/// Enforce bootstrap independence invariant across Developer and Validator (Section 202.2–202.4).
pub fn assert_independent_executions(
    developer: &AIExecutionProvenance,
    validator: &AIExecutionProvenance,
) -> Result<()> {
    if developer.execution_id == validator.execution_id {
        return Err(VwlError::VerificationFailed(
            "INDEPENDENCE_VIOLATION: Developer and Validator must not share an ExecutionID"
                .to_string(),
        ));
    }
    if developer.role == validator.role {
        return Err(VwlError::VerificationFailed(format!(
            "INDEPENDENCE_VIOLATION: Developer and Validator share identical role '{}'",
            developer.role
        )));
    }
    if developer.context_manifest_digest == validator.context_manifest_digest {
        return Err(VwlError::VerificationFailed(
            "INDEPENDENCE_VIOLATION: Validator must use an isolated bounded context digest"
                .to_string(),
        ));
    }
    Ok(())
}

/// Persistent provenance store under `.vwl/ledger/provenance/`.
pub struct ExecutionProvenanceStore {
    prov_dir: PathBuf,
}

impl ExecutionProvenanceStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            prov_dir: repo_root.join(".vwl").join("ledger").join("provenance"),
        }
    }

    pub fn save(&self, prov: &AIExecutionProvenance) -> Result<()> {
        fs::create_dir_all(&self.prov_dir)?;
        let path = self.prov_dir.join(format!("{}.yaml", prov.execution_id));
        let yaml =
            serde_yaml::to_string(prov).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn get(&self, execution_id: &str) -> Result<AIExecutionProvenance> {
        let path = self.prov_dir.join(format!("{}.yaml", execution_id));
        if !path.exists() {
            return Err(VwlError::InvalidTask(format!(
                "AIExecutionProvenance '{}' not found",
                execution_id
            )));
        }
        let raw = fs::read_to_string(&path)?;
        serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn list(&self) -> Result<Vec<AIExecutionProvenance>> {
        let mut records = Vec::new();
        if self.prov_dir.exists() {
            for entry in fs::read_dir(&self.prov_dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let p: AIExecutionProvenance = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    records.push(p);
                }
            }
        }
        records.sort_by(|a, b| a.execution_id.cmp(&b.execution_id));
        Ok(records)
    }
}
