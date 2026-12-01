use crate::error::{Result, VwlError};
use crate::identity::{verify_signature, NodeKeypair};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    ChaCha20Poly1305, Nonce,
};
use hkdf::Hkdf;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::path::Path;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KeyDomain {
    NodeSigning,
    NodeEncryption,
    ProjectData,
    OrgRecovery,
    EconomicWallet,
    ReleaseSigning,
}

impl KeyDomain {
    pub fn as_str(&self) -> &'static str {
        match self {
            KeyDomain::NodeSigning => "node_signing",
            KeyDomain::NodeEncryption => "node_encryption",
            KeyDomain::ProjectData => "project_data",
            KeyDomain::OrgRecovery => "org_recovery",
            KeyDomain::EconomicWallet => "economic_wallet",
            KeyDomain::ReleaseSigning => "release_signing",
        }
    }
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct EncryptionKeypair {
    #[zeroize(skip)]
    domain: KeyDomain,
    secret: [u8; 32],
    #[zeroize(skip)]
    public_bytes: [u8; 32],
}

impl fmt::Debug for EncryptionKeypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptionKeypair")
            .field("domain", &self.domain)
            .field("public_key", &self.public_key_hex())
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Serialize, Deserialize)]
struct StoredEncryptionKey {
    domain: KeyDomain,
    secret_hex: String,
    public_hex: String,
}

impl EncryptionKeypair {
    pub fn generate(domain: KeyDomain) -> Self {
        let mut raw = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut raw);
        let static_sec = StaticSecret::from(raw);
        let public = PublicKey::from(&static_sec);
        let secret_bytes = static_sec.to_bytes();
        raw.zeroize();
        Self {
            domain,
            secret: secret_bytes,
            public_bytes: public.to_bytes(),
        }
    }

    pub fn domain(&self) -> KeyDomain {
        self.domain
    }

    pub fn public_key_hex(&self) -> String {
        hex::encode(self.public_bytes)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let stored = StoredEncryptionKey {
            domain: self.domain,
            secret_hex: hex::encode(self.secret),
            public_hex: self.public_key_hex(),
        };
        let yaml = serde_yaml::to_string(&stored)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        let yaml = fs::read_to_string(path)?;
        let stored: StoredEncryptionKey =
            serde_yaml::from_str(&yaml).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let sec_vec = hex::decode(&stored.secret_hex)
            .map_err(|e| VwlError::CryptoError(format!("Invalid encryption secret hex: {}", e)))?;
        if sec_vec.len() != 32 {
            return Err(VwlError::CryptoError(
                "Invalid encryption secret length".to_string(),
            ));
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&sec_vec);
        let static_sec = StaticSecret::from(arr);
        let public = PublicKey::from(&static_sec);
        arr.zeroize();
        Ok(Self {
            domain: stored.domain,
            secret: static_sec.to_bytes(),
            public_bytes: public.to_bytes(),
        })
    }
}

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct ProjectDataKey {
    #[zeroize(skip)]
    project_id: String,
    #[zeroize(skip)]
    epoch: u64,
    key: [u8; 32],
}

impl fmt::Debug for ProjectDataKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectDataKey")
            .field("project_id", &self.project_id)
            .field("epoch", &self.epoch)
            .field("key", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EncryptedPayload {
    pub nonce_hex: String,
    pub ciphertext_hex: String,
}

impl ProjectDataKey {
    pub fn generate(project_id: impl Into<String>, epoch: u64) -> Self {
        let mut key = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut key);
        Self {
            project_id: project_id.into(),
            epoch,
            key,
        }
    }

    pub fn from_raw(project_id: impl Into<String>, epoch: u64, key: [u8; 32]) -> Self {
        Self {
            project_id: project_id.into(),
            epoch,
            key,
        }
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn encrypt_bytes(&self, aad: &[u8], plaintext: &[u8]) -> Result<EncryptedPayload> {
        let cipher = ChaCha20Poly1305::new((&self.key).into());
        let mut nonce_bytes = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ct = cipher
            .encrypt(
                nonce,
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|e| VwlError::CryptoError(format!("AEAD encryption failed: {}", e)))?;

        Ok(EncryptedPayload {
            nonce_hex: hex::encode(nonce_bytes),
            ciphertext_hex: hex::encode(ct),
        })
    }

    pub fn decrypt_bytes(&self, aad: &[u8], payload: &EncryptedPayload) -> Result<Vec<u8>> {
        let nonce_vec = hex::decode(&payload.nonce_hex)
            .map_err(|e| VwlError::CryptoError(format!("Invalid nonce hex: {}", e)))?;
        if nonce_vec.len() != 12 {
            return Err(VwlError::CryptoError(
                "Invalid AEAD nonce length (expected 12 bytes)".to_string(),
            ));
        }
        let ct_vec = hex::decode(&payload.ciphertext_hex)
            .map_err(|e| VwlError::CryptoError(format!("Invalid ciphertext hex: {}", e)))?;

        let cipher = ChaCha20Poly1305::new((&self.key).into());
        let nonce = Nonce::from_slice(&nonce_vec);
        cipher
            .decrypt(nonce, Payload { msg: &ct_vec, aad })
            .map_err(|_| {
                VwlError::CryptoError(
                    "INTEGRITY_FAILURE: AEAD authentication/decryption failed".to_string(),
                )
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeyEnvelope {
    pub project_id: String,
    pub epoch: u64,
    pub recipient_id: String,
    pub recipient_domain: KeyDomain,
    pub recipient_pubkey_hex: String,
    pub ephemeral_pubkey_hex: String,
    pub nonce_hex: String,
    pub ciphertext_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_signature: Option<String>,
}

fn derive_wrap_key(
    shared_secret: &[u8; 32],
    project_id: &str,
    epoch: u64,
    recipient_domain: KeyDomain,
) -> Result<[u8; 32]> {
    let salt = format!("vwl-pdk-wrap|{}|{}", project_id, epoch);
    let hk = Hkdf::<Sha256>::new(Some(salt.as_bytes()), shared_secret);
    let mut okm = [0u8; 32];
    let info = format!("domain={}", recipient_domain.as_str());
    hk.expand(info.as_bytes(), &mut okm)
        .map_err(|e| VwlError::CryptoError(format!("HKDF expand failed: {}", e)))?;
    Ok(okm)
}

impl KeyEnvelope {
    fn aad_bytes(
        project_id: &str,
        epoch: u64,
        recipient_id: &str,
        recipient_domain: KeyDomain,
    ) -> Vec<u8> {
        format!(
            "vwl-pdk-envelope|{}|{}|{}|{}",
            project_id,
            epoch,
            recipient_id,
            recipient_domain.as_str()
        )
        .into_bytes()
    }

    pub fn wrap_pdk(
        pdk: &ProjectDataKey,
        recipient_id: impl Into<String>,
        recipient_domain: KeyDomain,
        recipient_pubkey_hex: &str,
    ) -> Result<Self> {
        let recipient_id = recipient_id.into();
        let rec_bytes = hex::decode(recipient_pubkey_hex).map_err(|e| {
            VwlError::CryptoError(format!("Invalid recipient encryption pubkey: {}", e))
        })?;
        if rec_bytes.len() != 32 {
            return Err(VwlError::CryptoError(
                "Invalid recipient encryption pubkey length".to_string(),
            ));
        }
        let mut rec_arr = [0u8; 32];
        rec_arr.copy_from_slice(&rec_bytes);
        let rec_pub = PublicKey::from(rec_arr);

        let mut eph_raw = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut eph_raw);
        let eph_sec = StaticSecret::from(eph_raw);
        let eph_pub = PublicKey::from(&eph_sec);
        let shared = eph_sec.diffie_hellman(&rec_pub);
        eph_raw.zeroize();

        let mut wrap_key = derive_wrap_key(
            shared.as_bytes(),
            pdk.project_id(),
            pdk.epoch(),
            recipient_domain,
        )?;
        let cipher = ChaCha20Poly1305::new((&wrap_key).into());
        wrap_key.zeroize();

        let mut nonce_bytes = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
        let aad = Self::aad_bytes(
            pdk.project_id(),
            pdk.epoch(),
            &recipient_id,
            recipient_domain,
        );
        let ct = cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &pdk.key,
                    aad: &aad,
                },
            )
            .map_err(|e| VwlError::CryptoError(format!("PDK wrap failed: {}", e)))?;

        Ok(Self {
            project_id: pdk.project_id().to_string(),
            epoch: pdk.epoch(),
            recipient_id,
            recipient_domain,
            recipient_pubkey_hex: recipient_pubkey_hex.to_string(),
            ephemeral_pubkey_hex: hex::encode(eph_pub.to_bytes()),
            nonce_hex: hex::encode(nonce_bytes),
            ciphertext_hex: hex::encode(ct),
            issuer_signature: None,
        })
    }

    pub fn unwrap_pdk(&self, kp: &EncryptionKeypair) -> Result<ProjectDataKey> {
        if kp.domain() != self.recipient_domain {
            return Err(VwlError::CryptoError(format!(
                "Key domain mismatch: envelope requires {:?}, key is {:?}",
                self.recipient_domain,
                kp.domain()
            )));
        }

        let eph_bytes = hex::decode(&self.ephemeral_pubkey_hex)
            .map_err(|e| VwlError::CryptoError(format!("Invalid ephemeral pubkey hex: {}", e)))?;
        if eph_bytes.len() != 32 {
            return Err(VwlError::CryptoError(
                "Invalid ephemeral pubkey length".to_string(),
            ));
        }
        let mut eph_arr = [0u8; 32];
        eph_arr.copy_from_slice(&eph_bytes);
        let eph_pub = PublicKey::from(eph_arr);

        let sec = StaticSecret::from(kp.secret);
        let shared = sec.diffie_hellman(&eph_pub);
        let mut wrap_key = derive_wrap_key(
            shared.as_bytes(),
            &self.project_id,
            self.epoch,
            self.recipient_domain,
        )?;
        let cipher = ChaCha20Poly1305::new((&wrap_key).into());
        wrap_key.zeroize();

        let nonce_vec = hex::decode(&self.nonce_hex)
            .map_err(|e| VwlError::CryptoError(format!("Invalid envelope nonce: {}", e)))?;
        if nonce_vec.len() != 12 {
            return Err(VwlError::CryptoError(
                "Invalid envelope nonce length".to_string(),
            ));
        }
        let ct_vec = hex::decode(&self.ciphertext_hex)
            .map_err(|e| VwlError::CryptoError(format!("Invalid envelope ciphertext: {}", e)))?;
        let aad = Self::aad_bytes(
            &self.project_id,
            self.epoch,
            &self.recipient_id,
            self.recipient_domain,
        );
        let raw_pdk = cipher
            .decrypt(
                Nonce::from_slice(&nonce_vec),
                Payload {
                    msg: &ct_vec,
                    aad: &aad,
                },
            )
            .map_err(|_| {
                VwlError::CryptoError(
                    "Failed to unwrap PDK: unauthorized key or tampered envelope".to_string(),
                )
            })?;

        if raw_pdk.len() != 32 {
            return Err(VwlError::CryptoError(
                "Unwrapped PDK has invalid length".to_string(),
            ));
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&raw_pdk);
        Ok(ProjectDataKey::from_raw(&self.project_id, self.epoch, arr))
    }

    pub fn canonical_digest(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.project_id.as_bytes());
        hasher.update(self.epoch.to_be_bytes());
        hasher.update(self.recipient_id.as_bytes());
        hasher.update(self.recipient_domain.as_str().as_bytes());
        hasher.update(self.recipient_pubkey_hex.as_bytes());
        hasher.update(self.ephemeral_pubkey_hex.as_bytes());
        hasher.update(self.nonce_hex.as_bytes());
        hasher.update(self.ciphertext_hex.as_bytes());
        hex::encode(hasher.finalize())
    }

    pub fn sign_with(&mut self, signing_kp: &NodeKeypair) -> Result<()> {
        let msg = self.canonical_digest();
        self.issuer_signature = Some(signing_kp.sign_message(msg.as_bytes()));
        Ok(())
    }

    pub fn verify_signature(&self, issuer_pubkey_hex: &str) -> Result<bool> {
        let sig = self.issuer_signature.as_deref().ok_or_else(|| {
            VwlError::CryptoError("Envelope missing issuer signature".to_string())
        })?;
        let msg = self.canonical_digest();
        verify_signature(issuer_pubkey_hex, msg.as_bytes(), sig)
    }

    pub fn save_to_ledger(&self, repo_root: &Path) -> Result<()> {
        let env_dir = repo_root.join(".vwl").join("ledger").join("envelopes");
        fs::create_dir_all(&env_dir)?;
        let safe_proj = self.project_id.replace(['/', '\\', ':'], "_");
        let safe_rec = self.recipient_id.replace(['/', '\\', ':'], "_");
        let path = env_dir.join(format!("{}_e{}_{}.yaml", safe_proj, self.epoch, safe_rec));
        let yaml =
            serde_yaml::to_string(self).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn load_for_project(repo_root: &Path, project_id: &str) -> Result<Vec<Self>> {
        let env_dir = repo_root.join(".vwl").join("ledger").join("envelopes");
        let mut results = Vec::new();
        if !env_dir.exists() {
            return Ok(results);
        }
        for entry in fs::read_dir(env_dir)? {
            let entry = entry?;
            if entry.path().extension().is_some_and(|e| e == "yaml") {
                let content = fs::read_to_string(entry.path())?;
                let env: Self = serde_yaml::from_str(&content)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                if env.project_id == project_id {
                    results.push(env);
                }
            }
        }
        results.sort_by(|a, b| {
            a.epoch
                .cmp(&b.epoch)
                .then(a.recipient_id.cmp(&b.recipient_id))
        });
        Ok(results)
    }
}
