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
use std::collections::{BTreeMap, BTreeSet};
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

/// Store key material with the selected credential store (secure store when available, else the
/// dev-only key-home file). Returns the file path only for the file fallback.
pub fn mirror_to_key_home(repo_root: &Path, rel: &str, contents: &[u8]) -> Result<Option<PathBuf>> {
    let store = crate::credential_store::select_store(repo_root);
    if store.is_secure() {
        store.put(rel, contents)?;
        return Ok(None);
    }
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

/// True when private keys go to an OS secure store (no plaintext key files are written in the repo).
pub fn secure_store_active(repo_root: &Path) -> bool {
    crate::credential_store::select_store(repo_root).is_secure()
}

/// Read key material: secure store first, then the file chain (key home, repo, main checkout).
pub fn read_key_bytes(repo_root: &Path, rel: &str) -> Option<Vec<u8>> {
    let store = crate::credential_store::select_store(repo_root);
    if store.is_secure() {
        if let Ok(Some(bytes)) = store.get(rel) {
            return Some(bytes);
        }
    }
    find_key(repo_root, rel).and_then(|p| fs::read(p).ok())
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

fn candidate_rels(repo_root: &Path) -> Vec<String> {
    let mut rels = vec![
        "identity/node.key".to_string(),
        "org/recovery_encryption.key".to_string(),
    ];
    let mut dirs = vec![repo_root.join(".vwl").join("nodes")];
    if let Ok(main) = GitInspector::main_checkout_root(repo_root) {
        dirs.push(main.join(".vwl").join("nodes"));
    }
    if let Some(home) = project_keys_dir(repo_root) {
        dirs.push(home.join("nodes"));
    }
    let mut ids = BTreeSet::new();
    for d in dirs {
        if let Ok(rd) = fs::read_dir(d) {
            for e in rd.flatten() {
                ids.insert(e.file_name().to_string_lossy().to_string());
            }
        }
    }
    for id in ids {
        rels.push(format!("nodes/{id}/signing.key"));
        rels.push(format!("nodes/{id}/encryption.key"));
    }
    rels
}

/// One key and where it was found.
pub struct FoundKey {
    pub bytes: Vec<u8>,
    /// `secure-store`, `key-home` or `repo-only`.
    pub location: &'static str,
}

/// Every key reachable from this checkout: secure store first, then files.
pub fn collect_keys(repo_root: &Path) -> BTreeMap<String, FoundKey> {
    let store = crate::credential_store::select_store(repo_root);
    let mut out = BTreeMap::new();
    for rel in candidate_rels(repo_root) {
        if store.is_secure() {
            if let Ok(Some(bytes)) = store.get(&rel) {
                out.insert(
                    rel,
                    FoundKey {
                        bytes,
                        location: "secure-store",
                    },
                );
                continue;
            }
        }
        if let Some(p) = find_key(repo_root, &rel) {
            if let Ok(bytes) = fs::read(&p) {
                let in_home = project_keys_dir(repo_root).is_some_and(|d| p.starts_with(d));
                out.insert(
                    rel,
                    FoundKey {
                        bytes,
                        location: if in_home { "key-home" } else { "repo-only" },
                    },
                );
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeyStatusEntry {
    pub rel_path: String,
    /// In the active credential store (secure store or the key-home file fallback).
    pub in_key_home: bool,
    pub in_repo_only: bool,
    pub location: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyStatusReport {
    pub key_home: Option<String>,
    pub project_id: String,
    pub backend: String,
    pub entries: Vec<KeyStatusEntry>,
    pub warnings: Vec<String>,
}

pub fn key_status(repo_root: &Path) -> KeyStatusReport {
    let store = crate::credential_store::select_store(repo_root);
    let secure = store.is_secure();
    let home = project_keys_dir(repo_root);
    let entries: Vec<KeyStatusEntry> = collect_keys(repo_root)
        .into_iter()
        .map(|(rel, k)| KeyStatusEntry {
            rel_path: rel,
            in_key_home: k.location != "repo-only" && (secure == (k.location == "secure-store")),
            in_repo_only: k.location == "repo-only" || (secure && k.location == "key-home"),
            location: k.location.to_string(),
        })
        .collect();
    let mut warnings = Vec::new();
    if !secure {
        warnings.push(
            "Private keys are kept in files (dev-only fallback). Use an OS secure store: macOS Keychain or Linux Secret Service (VWL_CREDENTIAL_STORE=keychain|secret-service), then run 'vwl node keys migrate'"
                .to_string(),
        );
        if home.is_none() {
            warnings.push(
                "Key home disabled (VWL_HOME=off): keys exist only inside the repository"
                    .to_string(),
            );
        }
    }
    let loose: Vec<_> = entries
        .iter()
        .filter(|e| e.location != "secure-store" && !e.rel_path.starts_with("org/"))
        .collect();
    if secure && !loose.is_empty() {
        warnings.push(format!(
            "{} key file(s) are not in the secure store yet; run 'vwl node keys migrate --purge'",
            loose.len()
        ));
    }
    if !secure && home.is_some() && entries.iter().any(|e| e.in_repo_only) {
        warnings.push(format!(
            "{} key file(s) exist only in the repository checkout; run 'vwl node keys migrate'",
            entries.iter().filter(|e| e.in_repo_only).count()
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
        backend: if secure {
            format!("secure-store ({})", store.label())
        } else {
            "file (dev-only fallback)".to_string()
        },
        entries,
        warnings,
    }
}

/// Copy all repo-local key files into the permanent key home (file fallback only).
pub fn migrate_to_key_home(repo_root: &Path) -> Result<Vec<String>> {
    let Some(dir) = project_keys_dir(repo_root) else {
        return Err(VwlError::InvalidTask(
            "Key home is disabled (VWL_HOME=off)".to_string(),
        ));
    };
    let mut migrated = Vec::new();
    for (rel, key) in collect_keys(repo_root) {
        let dest = dir.join(&rel);
        if dest.is_file() || key.location == "secure-store" {
            continue;
        }
        write_secret_file(&dest, &key.bytes)?;
        migrated.push(rel);
    }
    Ok(migrated)
}

/// Move key material into the OS secure store; with `purge`, delete the plaintext copies
/// (repo-local, main checkout, key home). The Org recovery key stays a file (doctor custody warning).
pub fn migrate_to_secure_store(repo_root: &Path, purge: bool) -> Result<Vec<String>> {
    let store = crate::credential_store::select_store(repo_root);
    if !store.is_secure() {
        return Err(VwlError::InvalidTask(
            "No secure store selected: set VWL_CREDENTIAL_STORE=keychain|secret-service (or install one) first"
                .to_string(),
        ));
    }
    let mut moved = Vec::new();
    for (rel, key) in collect_keys(repo_root) {
        if rel.starts_with("org/") {
            continue;
        }
        if key.location != "secure-store" {
            store.put(&rel, &key.bytes)?;
            if store.get(&rel)?.as_deref() != Some(key.bytes.as_slice()) {
                return Err(VwlError::InvalidTask(format!(
                    "Secure store did not return '{rel}' after writing it; plaintext copy kept"
                )));
            }
            moved.push(rel.clone());
        }
        if purge {
            let _ = fs::remove_file(local_path(repo_root, &rel));
            if let Ok(main) = GitInspector::main_checkout_root(repo_root) {
                let _ = fs::remove_file(local_path(&main, &rel));
            }
            if let Some(dir) = project_keys_dir(repo_root) {
                let _ = fs::remove_file(dir.join(&rel));
            }
        }
    }
    Ok(moved)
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
    let files = collect_keys(repo_root);
    if files.is_empty() {
        return Err(VwlError::InvalidTask(
            "No node keys found to back up".to_string(),
        ));
    }
    let mut plain: BTreeMap<String, String> = BTreeMap::new();
    for (rel, key) in &files {
        plain.insert(
            rel.clone(),
            String::from_utf8(key.bytes.clone())
                .map_err(|_| VwlError::InvalidTask(format!("Key '{rel}' is not text")))?,
        );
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
    let store = crate::credential_store::select_store(repo_root);
    if !store.is_secure() && project_keys_dir(repo_root).is_none() {
        return Err(VwlError::InvalidTask(
            "Key home is disabled (VWL_HOME=off) and no secure store is selected".to_string(),
        ));
    }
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
        if store.get(&rel)?.is_some() {
            continue;
        }
        store.put(&rel, contents.as_bytes())?;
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
    ".vwl/active_node",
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
