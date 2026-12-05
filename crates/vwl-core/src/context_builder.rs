use crate::error::{Result, VwlError};
use crate::runtime_crypto::{EncryptedPayload, EncryptionKeypair, KeyEnvelope, ProjectDataKey};
use crate::taxonomy::{ExecutionIdentity, Mode, ValidatorRole};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

/// Path prefixes banned from every agent context/tool surface.
pub const FORBIDDEN_AGENT_PATH_PREFIXES: &[&str] = &[
    ".vwl/identity",
    ".vwl/ledger/envelopes",
    ".vwl/runtime_ledger",
];

/// Capability identifiers that agents/harnesses are strictly prohibited from requesting.
pub const FORBIDDEN_AGENT_CAPABILITIES: &[&str] = &[
    "raw_pdk",
    "org_recovery_key",
    "node_private_key",
    "wallet_private_key",
    "full_decrypted_ledger",
    "held_out_cases",
];

/// Keeps the unwrapped Project Data Key strictly inside VWL process memory.
///
/// Intentionally does not implement `Serialize`, `Deserialize`, or key-export accessors.
pub struct PdkSession {
    pdk: Option<ProjectDataKey>,
    project_id: String,
    epoch: u64,
    revoked: bool,
    expires_at: Option<u64>,
}

impl fmt::Debug for PdkSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PdkSession")
            .field("project_id", &self.project_id)
            .field("epoch", &self.epoch)
            .field("active", &self.is_active())
            .field("revoked", &self.revoked)
            .field("expires_at", &self.expires_at)
            .field("key", &"[REDACTED]")
            .finish()
    }
}

impl Drop for PdkSession {
    fn drop(&mut self) {
        self.invalidate();
    }
}

impl PdkSession {
    /// Wraps an unwrapped `ProjectDataKey` in a process-local bounded session.
    pub fn from_pdk(pdk: ProjectDataKey, expires_at: Option<u64>) -> Self {
        let project_id = pdk.project_id().to_string();
        let epoch = pdk.epoch();
        Self {
            pdk: Some(pdk),
            project_id,
            epoch,
            revoked: false,
            expires_at,
        }
    }

    /// Unwraps a signed/addressed `KeyEnvelope` using the authorized recipient `EncryptionKeypair`.
    pub fn unwrap_from_envelope(
        envelope: &KeyEnvelope,
        recipient_kp: &EncryptionKeypair,
        min_epoch: u64,
        expires_at: Option<u64>,
    ) -> Result<Self> {
        if envelope.epoch < min_epoch {
            return Err(VwlError::CryptoError(format!(
                "KeyEnvelope epoch {} is below required minimum epoch {}",
                envelope.epoch, min_epoch
            )));
        }
        let pdk = envelope.unwrap_pdk(recipient_kp)?;
        Ok(Self::from_pdk(pdk, expires_at))
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn is_active(&self) -> bool {
        !self.revoked && self.pdk.is_some()
    }

    pub fn invalidate(&mut self) {
        self.pdk = None;
        self.revoked = true;
    }

    /// Drops cached key material immediately on revocation boundary.
    pub fn on_revocation(&mut self) {
        self.invalidate();
    }

    /// Drops cached key material when project PDK epoch advances past this session.
    pub fn on_epoch_advance(&mut self, new_epoch: u64) {
        if new_epoch > self.epoch {
            self.invalidate();
        }
    }

    fn check_usable(&self, now_ts: Option<u64>) -> Result<&ProjectDataKey> {
        if self.revoked {
            return Err(VwlError::CryptoError(
                "PDK session has been revoked/invalidated".to_string(),
            ));
        }
        if let (Some(exp), Some(now)) = (self.expires_at, now_ts) {
            if now >= exp {
                return Err(VwlError::CryptoError(format!(
                    "PDK session expired at {} (current {})",
                    exp, now
                )));
            }
        }
        self.pdk.as_ref().ok_or_else(|| {
            VwlError::CryptoError("PDK key material unavailable in session".to_string())
        })
    }

    /// Encrypts state using the in-memory PDK without exposing raw key bytes.
    pub fn encrypt_state(
        &self,
        aad: &[u8],
        plaintext: &[u8],
        now_ts: Option<u64>,
    ) -> Result<EncryptedPayload> {
        self.check_usable(now_ts)?.encrypt_bytes(aad, plaintext)
    }

    /// Decrypts state inside the VWL runtime boundary without exposing raw key bytes.
    pub fn decrypt_state(
        &self,
        aad: &[u8],
        payload: &EncryptedPayload,
        now_ts: Option<u64>,
    ) -> Result<Vec<u8>> {
        self.check_usable(now_ts)?.decrypt_bytes(aad, payload)
    }
}

/// Held-out verification check kept hidden from Developer and blind Challenger roles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldOutTestCase {
    pub case_id: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

/// Bounded summary entry from decrypted runtime/ledger history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerSliceSummary {
    pub seq: u64,
    pub event_kind: String,
    pub summary: String,
}

/// Decrypted VWL-internal input supplied to `ContextBuilder` before projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionInput {
    pub task_id: String,
    pub objective: String,
    pub acceptance: Vec<String>,
    pub worktree_path: String,
    pub allowed_doc_paths: Vec<String>,
    pub relevant_files: Vec<String>,
    pub ledger_entries: Vec<LedgerSliceSummary>,
    pub held_out_cases: Vec<HeldOutTestCase>,
    pub implementer_chat_log: Option<String>,
    pub candidate_sha: Option<String>,
    pub receipt_digests: Vec<String>,
    pub org_recovery_key_ref: Option<String>,
    pub other_node_key_refs: Vec<String>,
}

/// Policy controlling projection bounds and hidden test visibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextVisibilityPolicy {
    pub max_ledger_entries: usize,
    pub allow_held_out_for_validator: bool,
    pub allow_held_out_for_challenger: bool,
}

impl Default for ContextVisibilityPolicy {
    fn default() -> Self {
        Self {
            max_ledger_entries: 16,
            allow_held_out_for_validator: true,
            allow_held_out_for_challenger: false,
        }
    }
}

/// Strictly bounded, role-scoped state sent to an agent harness.
///
/// Omits raw PDK, Org recovery keys, other nodes' keys, full ledger history, and implementer chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedContextProjection {
    pub execution_id: String,
    pub node_id: String,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validator_role: Option<ValidatorRole>,
    pub task_id: String,
    pub objective: String,
    pub acceptance: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    pub allowed_files: Vec<String>,
    pub ledger_slice: Vec<LedgerSliceSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_out_cases: Vec<HeldOutTestCase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receipt_digests: Vec<String>,
}

impl BoundedContextProjection {
    /// Computes deterministic SHA-256 hex digest of this projection.
    pub fn projection_digest(&self) -> String {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        hex::encode(Sha256::digest(&bytes))
    }

    /// Renders bounded markdown suitable for harness `TASK.md` / validator prompts.
    pub fn render_markdown(&self) -> String {
        let acceptance = if self.acceptance.is_empty() {
            "- The pre-commit gates pass (run by `git commit`)".to_string()
        } else {
            self.acceptance
                .iter()
                .map(|a| format!("- {}", a))
                .collect::<Vec<_>>()
                .join("\n")
        };

        let files = if self.allowed_files.is_empty() {
            "- (none specified)".to_string()
        } else {
            self.allowed_files
                .iter()
                .map(|f| format!("- `{}`", f))
                .collect::<Vec<_>>()
                .join("\n")
        };

        let mut out = format!(
            "# Task: {}\n\n- Execution ID: `{}`\n- Mode: `{:?}`\n\n## Objective\n{}\n\n## Acceptance Criteria\n{}\n\n## Allowed Paths\n{}\n",
            self.task_id, self.execution_id, self.mode, self.objective, acceptance, files
        );

        if let Some(ref candidate) = self.candidate_sha {
            out.push_str(&format!("\n## Candidate\n- `{}`\n", candidate));
        }

        if !self.held_out_cases.is_empty() {
            out.push_str("\n## Held-Out Validator Checks\n");
            for case in &self.held_out_cases {
                out.push_str(&format!("- `{}`: {}\n", case.case_id, case.summary));
                if let Some(ref cmd) = case.command {
                    out.push_str(&format!("  - Command: `{}`\n", cmd));
                }
            }
        }

        out
    }
}

fn normalize_relative_path(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(VwlError::VerificationFailed(
            "Empty or null path rejected by agent surface policy".to_string(),
        ));
    }

    let unified = trimmed.replace('\\', "/");
    let mut stack: Vec<&str> = Vec::new();
    for seg in unified.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if stack.pop().is_none() {
                    return Err(VwlError::VerificationFailed(format!(
                        "Path traversal blocked by agent surface policy: '{}'",
                        raw
                    )));
                }
            }
            s => stack.push(s),
        }
    }
    Ok(stack.join("/"))
}

fn matches_prefix(norm: &str, prefix: &str) -> bool {
    norm == prefix || norm.starts_with(&format!("{}/", prefix))
}

/// Validates that none of the requested paths expose VWL key/envelope/runtime-ledger internals.
pub fn validate_agent_surface_policy(paths: &[&str]) -> Result<()> {
    for raw in paths {
        let norm = normalize_relative_path(raw)?;
        for prefix in FORBIDDEN_AGENT_PATH_PREFIXES {
            if matches_prefix(&norm, prefix) {
                return Err(VwlError::VerificationFailed(format!(
                    "Agent surface policy blocked protected path '{}'",
                    raw
                )));
            }
        }
        if matches_prefix(&norm, ".vwl/nodes")
            && (norm.ends_with("/signing.key")
                || norm.ends_with("/encryption.key")
                || norm.ends_with(".key"))
        {
            return Err(VwlError::VerificationFailed(format!(
                "Agent surface policy blocked node private key path '{}'",
                raw
            )));
        }
    }
    Ok(())
}

/// Validates requested paths against both global and role-specific visibility boundaries.
pub fn validate_agent_surface_policy_for_role(
    paths: &[&str],
    mode: Mode,
    validator_role: Option<ValidatorRole>,
) -> Result<()> {
    validate_agent_surface_policy(paths)?;

    let can_access_held_out =
        mode == Mode::Validator && validator_role != Some(ValidatorRole::Challenger);
    if !can_access_held_out {
        for raw in paths {
            let norm = normalize_relative_path(raw)?;
            if matches_prefix(&norm, ".vwl/held_out")
                || matches_prefix(&norm, "held_out")
                || norm.contains("/held_out/")
            {
                return Err(VwlError::VerificationFailed(format!(
                    "Role {:?} is prohibited from accessing held-out test path '{}'",
                    mode, raw
                )));
            }
        }
    }
    Ok(())
}

/// Rejects disallowed agent capability requests (raw PDK, recovery keys, full ledger, etc.).
pub fn validate_capability_request(capability: &str) -> Result<()> {
    let norm = capability.trim().to_ascii_lowercase();
    if FORBIDDEN_AGENT_CAPABILITIES.contains(&norm.as_str()) {
        return Err(VwlError::VerificationFailed(format!(
            "Forbidden agent capability request '{}'",
            capability
        )));
    }
    Ok(())
}

/// Projects decrypted/governed runtime state into a bounded role-specific view.
pub struct ContextBuilder;

impl ContextBuilder {
    /// Builds a bounded projection for `identity` after validating PDK session and path boundaries.
    pub fn build_projection(
        session: Option<&PdkSession>,
        identity: &ExecutionIdentity,
        input: &ProjectionInput,
        policy: &ContextVisibilityPolicy,
    ) -> Result<BoundedContextProjection> {
        if let Some(sess) = session {
            if !sess.is_active() {
                return Err(VwlError::CryptoError(
                    "Cannot build context projection from inactive/revoked PDK session".to_string(),
                ));
            }
            if let Some(ref pid) = identity.project_id {
                if sess.project_id() != pid {
                    return Err(VwlError::CryptoError(format!(
                        "PDK session project '{}' mismatches execution project '{}'",
                        sess.project_id(),
                        pid
                    )));
                }
            }
        }

        let all_path_refs: Vec<&str> = input
            .allowed_doc_paths
            .iter()
            .chain(input.relevant_files.iter())
            .map(String::as_str)
            .collect();
        validate_agent_surface_policy_for_role(
            &all_path_refs,
            identity.mode,
            identity.validator_role,
        )?;

        let mut allowed_files = Vec::new();
        for p in all_path_refs {
            let owned = p.to_string();
            if !allowed_files.contains(&owned) {
                allowed_files.push(owned);
            }
        }

        let ledger_slice = if policy.max_ledger_entries == 0 {
            Vec::new()
        } else if input.ledger_entries.len() > policy.max_ledger_entries {
            let start = input.ledger_entries.len() - policy.max_ledger_entries;
            input.ledger_entries[start..].to_vec()
        } else {
            input.ledger_entries.clone()
        };

        let (worktree_path, held_out_cases, candidate_sha, receipt_digests) = match identity.mode {
            Mode::SpecWriter => (None, Vec::new(), None, Vec::new()),
            Mode::Developer => (
                Some(input.worktree_path.clone()),
                Vec::new(),
                None,
                Vec::new(),
            ),
            Mode::Validator => {
                let include_held_out = if identity.validator_role == Some(ValidatorRole::Challenger)
                {
                    policy.allow_held_out_for_challenger
                } else {
                    policy.allow_held_out_for_validator
                };
                (
                    Some(input.worktree_path.clone()),
                    if include_held_out {
                        input.held_out_cases.clone()
                    } else {
                        Vec::new()
                    },
                    input.candidate_sha.clone(),
                    input.receipt_digests.clone(),
                )
            }
        };

        Ok(BoundedContextProjection {
            execution_id: identity.execution_id.clone(),
            node_id: identity.node_id.clone(),
            mode: identity.mode,
            validator_role: identity.validator_role,
            task_id: input.task_id.clone(),
            objective: input.objective.clone(),
            acceptance: input.acceptance.clone(),
            worktree_path,
            allowed_files,
            ledger_slice,
            held_out_cases,
            candidate_sha,
            receipt_digests,
        })
    }
}
