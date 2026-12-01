use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

pub const CURRENT_EPOCH: u64 = 1;
pub const CURRENT_LEDGER_SCHEMA: u64 = 1;
pub const CURRENT_RECEIPT_SCHEMA: u64 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ActivationState {
    Inactive,
    Active,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CryptoSuiteVersion {
    pub aead: String,
    pub key_wrap: String,
    pub compression: String,
    pub hash: String,
    pub signature: String,
}

impl Default for CryptoSuiteVersion {
    fn default() -> Self {
        Self {
            aead: "chacha20poly1305".to_string(),
            key_wrap: "x25519-hkdf-sha256-chacha20poly1305".to_string(),
            compression: "deflate-zlib".to_string(),
            hash: "sha256".to_string(),
            signature: "ed25519".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolicyPackageRef {
    pub id: String,
    pub version: String,
    pub digest: String,
}

impl Default for PolicyPackageRef {
    fn default() -> Self {
        Self {
            id: "vwl.base/bootstrap".to_string(),
            version: "1.0.0".to_string(),
            digest: "bootstrap-base-v1".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProtocolProfile {
    pub protocol_epoch: u64,
    pub core_protocol_min: u64,
    pub core_protocol_max: u64,
    pub base_policy_package: PolicyPackageRef,
    pub ledger_schema_version: u64,
    pub receipt_schema_version: u64,
    pub crypto_suite: CryptoSuiteVersion,
    pub roleplan_composition_version: u64,
    pub decision_policy_version: u64,
    pub license_policy: ActivationState,
    pub economic_policy: ActivationState,
    pub migration_state: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeProtocolCapabilities {
    pub supported_epoch_min: u64,
    pub supported_epoch_max: u64,
    pub supported_ledger_schema_max: u64,
    pub supported_receipt_schema_max: u64,
    pub supported_crypto_suites: Vec<String>,
}

impl NodeProtocolCapabilities {
    pub fn current_binary() -> Self {
        Self {
            supported_epoch_min: 1,
            supported_epoch_max: CURRENT_EPOCH,
            supported_ledger_schema_max: CURRENT_LEDGER_SCHEMA,
            supported_receipt_schema_max: CURRENT_RECEIPT_SCHEMA,
            supported_crypto_suites: vec!["chacha20poly1305".to_string()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatibilityVerdict {
    Compatible,
    ReadOnlyCompatible { reason: String },
    UpgradeRequired { reason: String },
    ProfileUnsupported { reason: String },
}

impl CompatibilityVerdict {
    pub fn can_claim(&self) -> bool {
        matches!(self, CompatibilityVerdict::Compatible)
    }

    pub fn label(&self) -> &'static str {
        match self {
            CompatibilityVerdict::Compatible => "Compatible",
            CompatibilityVerdict::ReadOnlyCompatible { .. } => "ReadOnlyCompatible",
            CompatibilityVerdict::UpgradeRequired { .. } => "UpgradeRequired",
            CompatibilityVerdict::ProfileUnsupported { .. } => "ProfileUnsupported",
        }
    }
}

impl ProtocolProfile {
    pub fn bootstrap_default() -> Self {
        Self {
            protocol_epoch: CURRENT_EPOCH,
            core_protocol_min: 1,
            core_protocol_max: CURRENT_EPOCH,
            base_policy_package: PolicyPackageRef::default(),
            ledger_schema_version: CURRENT_LEDGER_SCHEMA,
            receipt_schema_version: CURRENT_RECEIPT_SCHEMA,
            crypto_suite: CryptoSuiteVersion::default(),
            roleplan_composition_version: 1,
            decision_policy_version: 1,
            license_policy: ActivationState::Inactive,
            economic_policy: ActivationState::Inactive,
            migration_state: "none".to_string(),
        }
    }

    pub fn compute_digest(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.protocol_epoch.to_be_bytes());
        hasher.update(self.core_protocol_min.to_be_bytes());
        hasher.update(self.core_protocol_max.to_be_bytes());
        hasher.update(self.base_policy_package.id.as_bytes());
        hasher.update(b"|");
        hasher.update(self.base_policy_package.version.as_bytes());
        hasher.update(b"|");
        hasher.update(self.base_policy_package.digest.as_bytes());
        hasher.update(self.ledger_schema_version.to_be_bytes());
        hasher.update(self.receipt_schema_version.to_be_bytes());
        hasher.update(self.crypto_suite.aead.as_bytes());
        hasher.update(b"|");
        hasher.update(self.crypto_suite.key_wrap.as_bytes());
        hasher.update(b"|");
        hasher.update(self.crypto_suite.compression.as_bytes());
        hasher.update(b"|");
        hasher.update(self.crypto_suite.hash.as_bytes());
        hasher.update(b"|");
        hasher.update(self.crypto_suite.signature.as_bytes());
        hasher.update(self.roleplan_composition_version.to_be_bytes());
        hasher.update(self.decision_policy_version.to_be_bytes());
        let lic = match self.license_policy {
            ActivationState::Inactive => b"inactive" as &[u8],
            ActivationState::Active => b"active" as &[u8],
        };
        let econ = match self.economic_policy {
            ActivationState::Inactive => b"inactive" as &[u8],
            ActivationState::Active => b"active" as &[u8],
        };
        hasher.update(lic);
        hasher.update(econ);
        hasher.update(self.migration_state.as_bytes());
        hex::encode(hasher.finalize())
    }

    pub fn check_compatibility(&self, caps: &NodeProtocolCapabilities) -> CompatibilityVerdict {
        if !caps
            .supported_crypto_suites
            .iter()
            .any(|s| s == &self.crypto_suite.aead)
        {
            return CompatibilityVerdict::ProfileUnsupported {
                reason: format!("Unsupported AEAD crypto suite '{}'", self.crypto_suite.aead),
            };
        }

        if self.ledger_schema_version > caps.supported_ledger_schema_max
            || self.receipt_schema_version > caps.supported_receipt_schema_max
        {
            return CompatibilityVerdict::ProfileUnsupported {
                reason: format!(
                    "Schema version (ledger={}, receipt={}) exceeds node support (ledger<={}, receipt<={})",
                    self.ledger_schema_version,
                    self.receipt_schema_version,
                    caps.supported_ledger_schema_max,
                    caps.supported_receipt_schema_max
                ),
            };
        }

        if self.protocol_epoch > caps.supported_epoch_max {
            return CompatibilityVerdict::UpgradeRequired {
                reason: format!(
                    "Project protocol epoch {} requires newer vwl binary (max supported {})",
                    self.protocol_epoch, caps.supported_epoch_max
                ),
            };
        }

        if self.protocol_epoch < caps.supported_epoch_min
            || self.core_protocol_max < caps.supported_epoch_min
        {
            return CompatibilityVerdict::ReadOnlyCompatible {
                reason: format!(
                    "Historical epoch {} predates active claim epoch minimum {}; read/replay only",
                    self.protocol_epoch, caps.supported_epoch_min
                ),
            };
        }

        CompatibilityVerdict::Compatible
    }

    pub fn load(repo_root: &Path) -> Result<Self> {
        let path = repo_root.join(".vwl").join("protocol_profile.yaml");
        let content = fs::read_to_string(path)?;
        serde_yaml::from_str(&content).map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn save(&self, repo_root: &Path) -> Result<()> {
        let vwl_dir = repo_root.join(".vwl");
        fs::create_dir_all(&vwl_dir)?;
        let path = vwl_dir.join("protocol_profile.yaml");
        let yaml =
            serde_yaml::to_string(self).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn load_or_create(repo_root: &Path) -> Result<Self> {
        let path = repo_root.join(".vwl").join("protocol_profile.yaml");
        if path.exists() {
            Self::load(repo_root)
        } else {
            let p = Self::bootstrap_default();
            p.save(repo_root)?;
            Ok(p)
        }
    }
}
