//! Permanent per-user custody of Node private keys (spec v6.6 §210–211).
//!
//! Private keys never belong in the repository. They live in a per-user key home
//! (`$VWL_HOME/keys/<project-id>/` or `~/.vwl/keys/<project-id>/`) that every worktree and clone
//! of the same project on this machine shares. Lookup order is key home, then the local
//! (gitignored) `.vwl/` copy, then the main checkout when running inside a linked worktree.

use crate::error::{Result, VwlError};
use crate::git::GitInspector;
use argon2::Argon2;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BACKUP_FORMAT: &str = "vwl.key-backup/v1";

/// `$VWL_HOME` or `~/.vwl`; `VWL_HOME=off` disables the key home (legacy repo-local keys only).
pub fn key_home_dir() -> Option<PathBuf> {
    match std::env::var("VWL_HOME") {
        Ok(v) if v.eq_ignore_ascii_case("off") => return None,
        Ok(v) if !v.trim().is_empty() => return Some(PathBuf::from(v)),
        _ => {}
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .map(|h| PathBuf::from(h).join(".vwl"))
}

/// Stable project identity shared by every clone/worktree: first root commit, else main checkout path.
pub fn project_key_id(repo_root: &Path) -> String {
    let main =
        GitInspector::main_checkout_root(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let root_commit = Command::new("git")
        .args(["rev-list", "--max-parents=0", "HEAD"])
        .current_dir(&main)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .map(|l| l.trim().to_string())
        })
        .filter(|s| !s.is_empty());
    let seed = root_commit.unwrap_or_else(|| {
        main.canonicalize()
            .unwrap_or(main)
            .to_string_lossy()
            .to_string()
    });
    hex::encode(Sha256::digest(seed.as_bytes()))[..16].to_string()
}

pub fn project_keys_dir(repo_root: &Path) -> Option<PathBuf> {
    key_home_dir().map(|h| h.join("keys").join(project_key_id(repo_root)))
}

/// Create the file with owner-only permissions (0600; parent 0700) on unix.
pub fn write_secret_file(path: &Path, contents: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    fs::write(path, contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Relative key-file paths understood by custody, e.g. `nodes/<id>/signing.key`.
fn local_path(root: &Path, rel: &str) -> PathBuf {
    root.join(".vwl").join(rel)
}

/// Locate a key file: key home, then local `.vwl/`, then the main checkout (linked worktrees).
pub fn find_key(repo_root: &Path, rel: &str) -> Option<PathBuf> {
    if let Some(dir) = project_keys_dir(repo_root) {
        let p = dir.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    let local = local_path(repo_root, rel);
    if local.is_file() {
        return Some(local);
    }
    let main = GitInspector::main_checkout_root(repo_root).ok()?;
    let shared = local_path(&main, rel);
    (shared.is_file()).then_some(shared)
}

/// Copy a key file into the key home (no-op when disabled or already identical).
pub fn mirror_to_key_home(repo_root: &Path, rel: &str, contents: &[u8]) -> Result<Option<PathBuf>> {
    let Some(dir) = project_keys_dir(repo_root) else {
        return Ok(None);
    };
    let dest = dir.join(rel);
    if dest.is_file() && fs::read(&dest).map(|c| c == contents).unwrap_or(false) {
        return Ok(Some(dest));
    }
    write_secret_file(&dest, contents)?;
    Ok(Some(dest))
}

fn is_key_rel(rel: &str) -> bool {
    rel == "identity/node.key"
        || rel == "org/recovery_encryption.key"
        || (rel.starts_with("nodes/")
            && (rel.ends_with("/signing.key") || rel.ends_with("/encryption.key")))
}

fn scan_keys(base: &Path, out: &mut BTreeMap<String, PathBuf>) {
    let mut candidates = vec![
        "identity/node.key".to_string(),
        "org/recovery_encryption.key".to_string(),
    ];
    if let Ok(entries) = fs::read_dir(base.join("nodes")) {
        for e in entries.flatten() {
            let id = e.file_name().to_string_lossy().to_string();
            candidates.push(format!("nodes/{id}/signing.key"));
            candidates.push(format!("nodes/{id}/encryption.key"));
        }
    }
    for rel in candidates {
        let p = base.join(&rel);
        if p.is_file() {
            out.entry(rel).or_insert(p);
        }
    }
}

/// Every key file reachable from this checkout (key home wins over local copies).
pub fn collect_key_files(repo_root: &Path) -> BTreeMap<String, PathBuf> {
    let mut out = BTreeMap::new();
    if let Some(dir) = project_keys_dir(repo_root) {
        scan_keys(&dir, &mut out);
    }
    scan_keys(&repo_root.join(".vwl"), &mut out);
    if let Ok(main) = GitInspector::main_checkout_root(repo_root) {
        scan_keys(&main.join(".vwl"), &mut out);
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeyStatusEntry {
    pub rel_path: String,
    pub in_key_home: bool,
    pub in_repo_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyStatusReport {
    pub key_home: Option<String>,
    pub project_id: String,
    pub entries: Vec<KeyStatusEntry>,
    pub warnings: Vec<String>,
}

pub fn key_status(repo_root: &Path) -> KeyStatusReport {
    let home = project_keys_dir(repo_root);
    let mut entries = Vec::new();
    for rel in collect_key_files(repo_root).keys() {
        let in_key_home = home.as_ref().is_some_and(|d| d.join(rel).is_file());
        entries.push(KeyStatusEntry {
            rel_path: rel.clone(),
            in_key_home,
            in_repo_only: !in_key_home,
        });
    }
    let mut warnings = Vec::new();
    if home.is_none() {
        warnings.push(
            "Key home disabled (VWL_HOME=off): keys exist only inside the repository".to_string(),
        );
    }
    let repo_only: Vec<_> = entries.iter().filter(|e| e.in_repo_only).collect();
    if home.is_some() && !repo_only.is_empty() {
        warnings.push(format!(
            "{} key file(s) exist only in the repository checkout; run 'vwl node keys migrate'",
            repo_only.len()
        ));
    }
    if entries.is_empty() {
        warnings.push("No node keys found; run 'vwl node init'".to_string());
    } else {
        warnings.push(
            "Back up keys with 'vwl node keys backup --out <file>'; lost keys cannot be recovered by VWL"
                .to_string(),
        );
    }
    KeyStatusReport {
        key_home: home.map(|d| d.display().to_string()),
        project_id: project_key_id(repo_root),
        entries,
        warnings,
    }
}

/// Copy all repo-local key files into the permanent key home. Returns migrated relative paths.
pub fn migrate_to_key_home(repo_root: &Path) -> Result<Vec<String>> {
    let Some(dir) = project_keys_dir(repo_root) else {
        return Err(VwlError::InvalidTask(
            "Key home is disabled (VWL_HOME=off)".to_string(),
        ));
    };
    let mut migrated = Vec::new();
    for (rel, src) in collect_key_files(repo_root) {
        let dest = dir.join(&rel);
        if dest.is_file() {
            continue;
        }
        write_secret_file(&dest, &fs::read(&src)?)?;
        migrated.push(rel);
    }
    Ok(migrated)
}

#[derive(Serialize, Deserialize)]
struct BackupBundle {
    format: String,
    project_id: String,
    salt_hex: String,
    nonce_hex: String,
    ciphertext_hex: String,
}

fn derive_key(passphrase: &str, salt: &[u8]) -> Result<[u8; 32]> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|e| VwlError::InvalidTask(format!("Key derivation failed: {e}")))?;
    Ok(key)
}

/// Write a passphrase-encrypted (Argon2id + ChaCha20-Poly1305) bundle of every reachable key file.
pub fn backup_keys(repo_root: &Path, passphrase: &str, out: &Path) -> Result<usize> {
    if passphrase.len() < 8 {
        return Err(VwlError::InvalidTask(
            "Backup passphrase must be at least 8 characters".to_string(),
        ));
    }
    let files = collect_key_files(repo_root);
    if files.is_empty() {
        return Err(VwlError::InvalidTask(
            "No node keys found to back up".to_string(),
        ));
    }
    let mut plain: BTreeMap<String, String> = BTreeMap::new();
    for (rel, path) in &files {
        plain.insert(rel.clone(), fs::read_to_string(path)?);
    }
    let plaintext =
        serde_json::to_vec(&plain).map_err(|e| VwlError::SerializationError(e.to_string()))?;
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let key = derive_key(passphrase, &salt)?;
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), plaintext.as_ref())
        .map_err(|_| VwlError::InvalidTask("Backup encryption failed".to_string()))?;
    let bundle = BackupBundle {
        format: BACKUP_FORMAT.to_string(),
        project_id: project_key_id(repo_root),
        salt_hex: hex::encode(salt),
        nonce_hex: hex::encode(nonce),
        ciphertext_hex: hex::encode(ciphertext),
    };
    let json = serde_json::to_vec_pretty(&bundle)
        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
    write_secret_file(out, &json)?;
    Ok(files.len())
}

/// Decrypt a backup bundle into the key home. Existing key files are never overwritten.
pub fn restore_keys(repo_root: &Path, passphrase: &str, bundle_path: &Path) -> Result<Vec<String>> {
    let Some(dir) = project_keys_dir(repo_root) else {
        return Err(VwlError::InvalidTask(
            "Key home is disabled (VWL_HOME=off)".to_string(),
        ));
    };
    let bundle: BackupBundle = serde_json::from_slice(&fs::read(bundle_path)?)
        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
    if bundle.format != BACKUP_FORMAT {
        return Err(VwlError::InvalidTask(format!(
            "Unsupported key backup format '{}'",
            bundle.format
        )));
    }
    let bad = |m: &str| VwlError::InvalidTask(m.to_string());
    let salt = hex::decode(&bundle.salt_hex).map_err(|_| bad("Corrupt backup salt"))?;
    let nonce = hex::decode(&bundle.nonce_hex).map_err(|_| bad("Corrupt backup nonce"))?;
    let ct = hex::decode(&bundle.ciphertext_hex).map_err(|_| bad("Corrupt backup ciphertext"))?;
    if nonce.len() != 12 {
        return Err(bad("Corrupt backup nonce"));
    }
    let key = derive_key(passphrase, &salt)?;
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&key));
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&nonce), ct.as_ref())
        .map_err(|_| bad("Wrong passphrase or corrupted key backup"))?;
    let plain: BTreeMap<String, String> = serde_json::from_slice(&plaintext)
        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
    let mut restored = Vec::new();
    for (rel, contents) in plain {
        if !is_key_rel(&rel) || rel.contains("..") {
            return Err(VwlError::InvalidTask(format!(
                "Refusing to restore unexpected path '{rel}'"
            )));
        }
        let dest = dir.join(&rel);
        if dest.is_file() {
            continue;
        }
        write_secret_file(&dest, contents.as_bytes())?;
        restored.push(rel);
    }
    Ok(restored)
}

const GITIGNORE_START: &str = "# VWL:PRIVATE:START (managed; do not edit)";
const GITIGNORE_END: &str = "# VWL:PRIVATE:END";
const GITIGNORE_RULES: &[&str] = &[
    "*.key",
    ".vwl/identity/node.key",
    ".vwl/nodes/*/signing.key",
    ".vwl/nodes/*/encryption.key",
    ".vwl/org/",
    ".vwl/worktrees/",
    ".vwl/spawn/",
];

/// Make sure private key material and transient worktrees can never be committed by accident
/// (`git add -A` on a fresh project). Adds a fenced block; user rules are preserved. Returns whether
/// the file changed. `.gitignore` is a convenience guard, not the security boundary (§349).
pub fn ensure_private_material_ignored(repo_root: &Path) -> Result<bool> {
    let path = repo_root.join(".gitignore");
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let block = format!(
        "{}\n{}\n{}\n",
        GITIGNORE_START,
        GITIGNORE_RULES.join("\n"),
        GITIGNORE_END
    );
    let updated = match (existing.find(GITIGNORE_START), existing.find(GITIGNORE_END)) {
        (Some(s), Some(e)) if e > s => {
            let end = e + GITIGNORE_END.len();
            let tail = existing[end..]
                .strip_prefix('\n')
                .unwrap_or(&existing[end..]);
            format!("{}{}{}", &existing[..s], block, tail)
        }
        _ => {
            let mut base = existing.clone();
            if !base.is_empty() && !base.ends_with('\n') {
                base.push('\n');
            }
            format!("{base}{block}")
        }
    };
    if updated == existing {
        return Ok(false);
    }
    fs::write(&path, updated)?;
    Ok(true)
}

/// Private key files that are currently tracked by git (`CRITICAL_SECRET_EXPOSURE` candidates).
pub fn tracked_private_material(repo_root: &Path) -> Vec<String> {
    let out = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(repo_root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .output();
    let Ok(out) = out else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|p| p.ends_with(".key") || p.ends_with(".pem"))
        .map(str::to_string)
        .collect()
}
