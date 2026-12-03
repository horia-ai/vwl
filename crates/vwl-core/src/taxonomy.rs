use crate::error::{Result, VwlError};
use crate::host_provenance::HostProvenance;
use crate::identity::{verify_signature, NodeCredential, NodeKeypair};
use crate::independence::NodeHostInfo;
use crate::runtime_crypto::{EncryptionKeypair, KeyDomain};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Canonical VWL Node operating modes (Section 185).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    SpecWriter,
    Developer,
    Validator,
}

impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::SpecWriter => "spec_writer",
            Mode::Developer => "developer",
            Mode::Validator => "validator",
        }
    }

    pub fn from_str_flexible(raw: &str) -> Result<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        match normalized.as_str() {
            "spec" | "specwriter" | "spec_writer" => Ok(Mode::SpecWriter),
            "dev" | "developer" | "worker" => Ok(Mode::Developer),
            "validator" | "verifier" | "triage" => Ok(Mode::Validator),
            _ => Err(VwlError::InvalidTask(format!(
                "Unknown VWL Mode '{}'. Expected spec_writer, developer, or validator.",
                raw
            ))),
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Validator specialization roles inside `Mode::Validator` (Section 185).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ValidatorRole {
    Triage,
    Regression,
    Integration,
    SpecDrift,
    Security,
    Challenger,
}

impl ValidatorRole {
    pub fn all() -> Vec<ValidatorRole> {
        vec![
            ValidatorRole::Triage,
            ValidatorRole::Regression,
            ValidatorRole::Integration,
            ValidatorRole::SpecDrift,
            ValidatorRole::Security,
            ValidatorRole::Challenger,
        ]
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ValidatorRole::Triage => "triage",
            ValidatorRole::Regression => "regression",
            ValidatorRole::Integration => "integration",
            ValidatorRole::SpecDrift => "spec_drift",
            ValidatorRole::Security => "security",
            ValidatorRole::Challenger => "challenger",
        }
    }

    pub fn from_str_flexible(raw: &str) -> Result<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        match normalized.as_str() {
            "triage" => Ok(ValidatorRole::Triage),
            "regression" => Ok(ValidatorRole::Regression),
            "integration" => Ok(ValidatorRole::Integration),
            "spec_drift" | "specdrift" => Ok(ValidatorRole::SpecDrift),
            "security" => Ok(ValidatorRole::Security),
            "challenger" => Ok(ValidatorRole::Challenger),
            _ => Err(VwlError::InvalidTask(format!(
                "Unknown ValidatorRole '{}'. Expected triage, regression, integration, spec_drift, security, or challenger.",
                raw
            ))),
        }
    }
}

impl fmt::Display for ValidatorRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Hierarchical scope tying Org -> Repo -> Project IDs together cleanly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScopeHierarchy {
    pub org_id: String,
    pub repo_id: String,
    pub project_id: String,
}

impl ScopeHierarchy {
    pub fn new(
        org_id: impl Into<String>,
        repo_id: impl Into<String>,
        project_id: impl Into<String>,
    ) -> Result<Self> {
        let org_id = org_id.into();
        let repo_id = repo_id.into();
        let project_id = project_id.into();

        if org_id.trim().is_empty() || repo_id.trim().is_empty() || project_id.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "Org, Repo, and Project IDs must all be non-empty".to_string(),
            ));
        }

        Ok(Self {
            org_id,
            repo_id,
            project_id,
        })
    }

    pub fn canonical_key(&self) -> String {
        format!("{}/{}/{}", self.org_id, self.repo_id, self.project_id)
    }
}

/// Persistent cryptographic Node identity profile supporting distinct signing & encryption keys.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NodeProfile {
    pub node_id: String,
    pub alias: String,
    pub mode: Mode,
    #[serde(default)]
    pub allowed_roles: Vec<ValidatorRole>,
    pub display_name: String,
    pub signing_public_key: String,
    pub encryption_public_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    pub created_at: u64,
    pub signature: String,
}

impl NodeProfile {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        signing_keypair: &NodeKeypair,
        encryption_public_key: impl Into<String>,
        alias: impl Into<String>,
        mode: Mode,
        allowed_roles: Vec<ValidatorRole>,
        display_name: impl Into<String>,
        host_id: Option<String>,
        created_at: u64,
    ) -> Result<Self> {
        let alias = alias.into();
        if alias.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "Node alias cannot be empty".to_string(),
            ));
        }

        let display_name = display_name.into();
        if display_name.trim().is_empty() {
            return Err(VwlError::InvalidTask(
                "Node display_name cannot be empty".to_string(),
            ));
        }

        if mode != Mode::Validator && !allowed_roles.is_empty() {
            return Err(VwlError::InvalidTask(format!(
                "Mode '{}' cannot declare ValidatorRole specializations",
                mode
            )));
        }

        let normalized_roles = if mode == Mode::Validator && allowed_roles.is_empty() {
            ValidatorRole::all()
        } else {
            allowed_roles
        };

        let signing_public_key = signing_keypair.public_key_hex();
        let node_id = format!("node-ed25519-{}", &signing_public_key[..12]);
        let encryption_public_key = encryption_public_key.into();

        let mut profile = Self {
            node_id,
            alias,
            mode,
            allowed_roles: normalized_roles,
            display_name,
            signing_public_key,
            encryption_public_key,
            host_id,
            created_at,
            signature: String::new(),
        };
        profile.signature = signing_keypair.sign_message(profile.signing_payload().as_bytes());
        Ok(profile)
    }

    fn signing_payload(&self) -> String {
        let roles: Vec<&str> = self.allowed_roles.iter().map(|r| r.as_str()).collect();
        format!(
            "node_id:{}|alias:{}|mode:{}|roles:{}|name:{}|sig_pub:{}|enc_pub:{}|host:{}|ts:{}",
            self.node_id,
            self.alias,
            self.mode.as_str(),
            roles.join(","),
            self.display_name,
            self.signing_public_key,
            self.encryption_public_key,
            self.host_id.as_deref().unwrap_or(""),
            self.created_at
        )
    }

    pub fn verify(&self) -> Result<bool> {
        verify_signature(
            &self.signing_public_key,
            self.signing_payload().as_bytes(),
            &self.signature,
        )
    }

    pub fn supports(&self, mode: Mode, validator_role: Option<ValidatorRole>) -> bool {
        if self.mode != mode {
            return false;
        }
        match validator_role {
            Some(role) => self.mode == Mode::Validator && self.allowed_roles.contains(&role),
            None => true,
        }
    }
}

/// Per-run signed execution identity bound to a specific Node, Mode, and optional ValidatorRole.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExecutionIdentity {
    pub execution_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_execution_id: Option<String>,
    pub node_id: String,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validator_role: Option<ValidatorRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub started_at: u64,
    pub signature: String,
}

impl ExecutionIdentity {
    pub fn mint(
        node: &NodeProfile,
        keypair: &NodeKeypair,
        validator_role: Option<ValidatorRole>,
        parent_execution_id: Option<String>,
        project_id: Option<String>,
        started_at: u64,
    ) -> Result<Self> {
        if keypair.public_key_hex() != node.signing_public_key {
            return Err(VwlError::InvalidTask(format!(
                "Keypair mismatch for node '{}'",
                node.node_id
            )));
        }

        if node.mode == Mode::Validator && validator_role.is_none() {
            return Err(VwlError::InvalidTask(
                "Validator ExecutionIdentity requires an explicit ValidatorRole".to_string(),
            ));
        }
        if node.mode != Mode::Validator && validator_role.is_some() {
            return Err(VwlError::InvalidTask(format!(
                "Mode '{}' cannot mint ExecutionIdentity with a ValidatorRole",
                node.mode
            )));
        }
        if let Some(role) = validator_role {
            if !node.supports(Mode::Validator, Some(role)) {
                return Err(VwlError::InvalidTask(format!(
                    "Node '{}' does not support ValidatorRole '{}'",
                    node.alias, role
                )));
            }
        }

        let mut entropy = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut entropy);
        let mut hasher = Sha256::new();
        hasher.update(node.node_id.as_bytes());
        hasher.update(node.mode.as_str().as_bytes());
        hasher.update(started_at.to_be_bytes());
        hasher.update(entropy);
        let digest = hex::encode(hasher.finalize());
        let execution_id = format!("EX-{}", &digest[..16]);

        let mut exec = Self {
            execution_id,
            parent_execution_id,
            node_id: node.node_id.clone(),
            mode: node.mode,
            validator_role,
            project_id,
            started_at,
            signature: String::new(),
        };
        exec.signature = keypair.sign_message(exec.signing_payload().as_bytes());
        Ok(exec)
    }

    fn signing_payload(&self) -> String {
        format!(
            "ex:{}|parent:{}|node:{}|mode:{}|role:{}|proj:{}|ts:{}",
            self.execution_id,
            self.parent_execution_id.as_deref().unwrap_or(""),
            self.node_id,
            self.mode.as_str(),
            self.validator_role.map(|r| r.as_str()).unwrap_or(""),
            self.project_id.as_deref().unwrap_or(""),
            self.started_at
        )
    }

    pub fn verify(&self, signing_public_key: &str) -> Result<bool> {
        verify_signature(
            signing_public_key,
            self.signing_payload().as_bytes(),
            &self.signature,
        )
    }
}

/// Request parameters for deterministic Node resolution without silent guessing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeResolutionRequest {
    pub requested_node: Option<String>,
    pub mode: Mode,
    pub validator_role: Option<ValidatorRole>,
}

impl NodeResolutionRequest {
    pub fn new(
        requested_node: Option<String>,
        mode: Mode,
        validator_role: Option<ValidatorRole>,
    ) -> Self {
        Self {
            requested_node,
            mode,
            validator_role,
        }
    }
}

/// Persistent multi-Node registry and ExecutionIdentity store under `.vwl/nodes/` and `.vwl/ledger/executions/`.
pub struct NodeRegistryStore {
    nodes_dir: PathBuf,
    executions_dir: PathBuf,
    legacy_identity_dir: PathBuf,
    repo_root: PathBuf,
}

impl NodeRegistryStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            repo_root: repo_root.to_path_buf(),
            nodes_dir: repo_root.join(".vwl").join("nodes"),
            executions_dir: repo_root.join(".vwl").join("ledger").join("executions"),
            legacy_identity_dir: repo_root.join(".vwl").join("identity"),
        }
    }

    pub fn register_node(
        &self,
        alias: &str,
        mode: Mode,
        allowed_roles: Vec<ValidatorRole>,
        display_name: &str,
        host_id: Option<String>,
        created_at: u64,
    ) -> Result<NodeProfile> {
        let existing = self.list_nodes()?;
        if existing
            .iter()
            .any(|n| n.alias == alias || n.node_id == alias)
        {
            return Err(VwlError::InvalidTask(format!(
                "Node alias or ID '{}' already exists in registry",
                alias
            )));
        }

        let signing_kp = NodeKeypair::generate();
        let enc_kp = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
        let host = host_id
            .filter(|value| !value.trim().is_empty())
            .map(HostProvenance::detect_for_host_id)
            .unwrap_or_else(HostProvenance::detect);
        let profile = NodeProfile::new(
            &signing_kp,
            enc_kp.public_key_hex(),
            alias,
            mode,
            allowed_roles,
            display_name,
            Some(host.host_id.clone()),
            created_at,
        )?;

        let node_dir = self.nodes_dir.join(&profile.node_id);
        fs::create_dir_all(&node_dir)?;
        let signing_bytes = signing_kp.to_hex().into_bytes();
        let encryption_bytes = enc_kp.to_storage_bytes()?;
        // With an OS secure store no private key file is written under .vwl/ at all; the plaintext
        // repo-local copy exists only for the dev-only file fallback.
        if !crate::key_custody::secure_store_active(&self.repo_root) {
            fs::write(node_dir.join("signing.key"), &signing_bytes)?;
            fs::write(node_dir.join("encryption.key"), &encryption_bytes)?;
        }
        // Permanent per-user custody so every worktree/clone on this machine can reuse the identity.
        for (file, contents) in [
            ("signing.key", &signing_bytes),
            ("encryption.key", &encryption_bytes),
        ] {
            let rel = format!("nodes/{}/{}", profile.node_id, file);
            crate::key_custody::mirror_to_key_home(&self.repo_root, &rel, contents).map_err(
                |e| {
                    VwlError::InvalidTask(format!(
                        "Cannot store {file} for {}: {e}",
                        profile.node_id
                    ))
                },
            )?;
        }
        let profile_yaml = serde_yaml::to_string(&profile)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(node_dir.join("profile.yaml"), profile_yaml)?;
        host.save_to_path(&node_dir.join("host.yaml"))?;

        Ok(profile)
    }

    pub fn list_nodes(&self) -> Result<Vec<NodeProfile>> {
        let mut nodes = Vec::new();
        if self.nodes_dir.exists() {
            for entry in fs::read_dir(&self.nodes_dir)? {
                let path = entry?.path();
                if path.is_dir() {
                    let profile_path = path.join("profile.yaml");
                    if profile_path.exists() {
                        let content = fs::read_to_string(&profile_path)?;
                        let profile: NodeProfile = serde_yaml::from_str(&content)
                            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                        nodes.push(profile);
                    }
                }
            }
        }
        nodes.sort_by(|a, b| a.alias.cmp(&b.alias).then(a.node_id.cmp(&b.node_id)));
        Ok(nodes)
    }

    pub fn find_node(&self, target: &str) -> Result<NodeProfile> {
        self.node_candidates()?
            .into_iter()
            .find(|node| node.node_id == target || node.alias == target)
            .ok_or_else(|| {
                VwlError::InvalidTask(format!(
                    "Requested node '{}' was not found in registry",
                    target
                ))
            })
    }

    pub fn load_host_provenance(&self, node_id: &str) -> Result<Option<HostProvenance>> {
        let path = self.nodes_dir.join(node_id).join("host.yaml");
        if !path.exists() {
            return Ok(None);
        }
        HostProvenance::load_from_path(&path).map(Some)
    }

    pub fn node_host_info(&self, target: &str) -> Result<NodeHostInfo> {
        let node = self.find_node(target)?;
        Ok(NodeHostInfo {
            node_id: node.alias.clone(),
            host: self.load_host_provenance(&node.node_id)?,
        })
    }

    pub fn node_host_info_for_actor(&self, actor: &str) -> Result<NodeHostInfo> {
        if let Some(node) = self
            .node_candidates()?
            .into_iter()
            .find(|node| node.node_id == actor || node.alias == actor)
        {
            return Ok(NodeHostInfo {
                node_id: node.alias.clone(),
                host: self.load_host_provenance(&node.node_id)?,
            });
        }

        Ok(NodeHostInfo {
            node_id: actor.to_string(),
            host: None,
        })
    }

    pub fn load_keypair(&self, node_id: &str) -> Result<NodeKeypair> {
        let rel = format!("nodes/{}/signing.key", node_id);
        if let Some(bytes) = crate::key_custody::read_key_bytes(&self.repo_root, &rel) {
            return NodeKeypair::from_hex(String::from_utf8_lossy(&bytes).trim());
        }
        let legacy_cred = self.legacy_identity_dir.join("credential.yaml");
        if legacy_cred.exists() {
            if let Some(bytes) =
                crate::key_custody::read_key_bytes(&self.repo_root, "identity/node.key")
            {
                let cred: NodeCredential = serde_yaml::from_str(&fs::read_to_string(&legacy_cred)?)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                if cred.node_id == node_id {
                    return NodeKeypair::from_hex(String::from_utf8_lossy(&bytes).trim());
                }
            }
        }
        Err(VwlError::InvalidTask(format!(
            "Signing key not found for node '{}'",
            node_id
        )))
    }

    /// Resolve a Node strictly: explicit `--node` or exact unique match for Mode/Role; fails on ambiguity.
    pub fn resolve_node(&self, req: &NodeResolutionRequest) -> Result<NodeProfile> {
        let candidates = self.node_candidates()?;

        if let Some(ref target) = req.requested_node {
            let matched = candidates
                .into_iter()
                .find(|n| n.node_id == *target || n.alias == *target)
                .ok_or_else(|| {
                    VwlError::InvalidTask(format!(
                        "Requested node '{}' was not found in registry",
                        target
                    ))
                })?;

            if !matched.supports(req.mode, req.validator_role) {
                return Err(VwlError::InvalidTask(format!(
                    "Node '{}' (mode={}) does not support mode={}{}",
                    matched.alias,
                    matched.mode,
                    req.mode,
                    req.validator_role
                        .map(|r| format!(":{}", r))
                        .unwrap_or_default()
                )));
            }
            return Ok(matched);
        }

        let eligible: Vec<NodeProfile> = candidates
            .into_iter()
            .filter(|n| n.supports(req.mode, req.validator_role))
            .collect();

        match eligible.len() {
            0 => Err(VwlError::InvalidTask(format!(
                "No registered Node supports mode={}{}. Run 'vwl node init' first.",
                req.mode,
                req.validator_role
                    .map(|r| format!(":{}", r))
                    .unwrap_or_default()
            ))),
            1 => Ok(eligible.into_iter().next().unwrap()),
            _ => {
                let labels: Vec<String> = eligible
                    .iter()
                    .map(|n| format!("{} ({})", n.alias, n.node_id))
                    .collect();
                Err(VwlError::InvalidTask(format!(
                    "Ambiguous node resolution for mode={}: multiple eligible Nodes [{}]. Specify --node explicitly.",
                    req.mode,
                    labels.join(", ")
                )))
            }
        }
    }

    pub fn mint_execution(
        &self,
        req: &NodeResolutionRequest,
        parent_execution_id: Option<String>,
        project_id: Option<String>,
        started_at: u64,
    ) -> Result<ExecutionIdentity> {
        let node = self.resolve_node(req)?;
        let keypair = self.load_keypair(&node.node_id)?;
        let exec = ExecutionIdentity::mint(
            &node,
            &keypair,
            req.validator_role,
            parent_execution_id,
            project_id,
            started_at,
        )?;
        self.save_execution(&exec)?;
        Ok(exec)
    }

    pub fn save_execution(&self, exec: &ExecutionIdentity) -> Result<()> {
        fs::create_dir_all(&self.executions_dir)?;
        let path = self
            .executions_dir
            .join(format!("{}.yaml", exec.execution_id));
        let yaml =
            serde_yaml::to_string(exec).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn get_execution(&self, execution_id: &str) -> Result<ExecutionIdentity> {
        let path = self.executions_dir.join(format!("{}.yaml", execution_id));
        if !path.exists() {
            return Err(VwlError::InvalidTask(format!(
                "ExecutionIdentity '{}' not found",
                execution_id
            )));
        }
        let content = fs::read_to_string(&path)?;
        serde_yaml::from_str(&content).map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn list_executions(&self) -> Result<Vec<ExecutionIdentity>> {
        let mut execs = Vec::new();
        if self.executions_dir.exists() {
            for entry in fs::read_dir(&self.executions_dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let content = fs::read_to_string(&path)?;
                    let exec: ExecutionIdentity = serde_yaml::from_str(&content)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    execs.push(exec);
                }
            }
        }
        execs.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .then(a.execution_id.cmp(&b.execution_id))
        });
        Ok(execs)
    }

    fn node_candidates(&self) -> Result<Vec<NodeProfile>> {
        let mut candidates = self.list_nodes()?;
        if candidates.is_empty() {
            if let Some(legacy) = self.load_legacy_node_profile()? {
                candidates.push(legacy);
            }
        }
        Ok(candidates)
    }

    fn load_legacy_node_profile(&self) -> Result<Option<NodeProfile>> {
        let cred_path = self.legacy_identity_dir.join("credential.yaml");
        let key_path = self.legacy_identity_dir.join("node.key");
        if !cred_path.exists() || !key_path.exists() {
            return Ok(None);
        }
        let cred: NodeCredential = serde_yaml::from_str(&fs::read_to_string(&cred_path)?)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let kp = NodeKeypair::from_hex(fs::read_to_string(&key_path)?.trim())?;
        let mode = Mode::from_str_flexible(&cred.role).unwrap_or(Mode::Developer);
        let roles = if mode == Mode::Validator {
            ValidatorRole::all()
        } else {
            vec![]
        };
        let profile = NodeProfile::new(
            &kp,
            "legacy-no-x25519",
            cred.node_id.clone(),
            mode,
            roles,
            cred.display_name,
            None,
            cred.created_at,
        )?;
        Ok(Some(profile))
    }
}
