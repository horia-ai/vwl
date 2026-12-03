//! Platform-neutral `CredentialStore` for Node private key material (spec v6.7 §341, v6.9 §364/§374).
//!
//! Secrets live in the OS secure store where one exists (macOS Keychain, Linux Secret Service);
//! the plain-file key home is an explicit, reported, dev-only fallback. Namespacing is
//! `service = vwl/<project-id>`, `account = nodes/<node-id>/signing.key` (etc.), so Nodes never share
//! slots. Selection: `VWL_CREDENTIAL_STORE=auto|keychain|secret-service|file|dir:<path>`.

use crate::error::{Result, VwlError};
use crate::key_custody::{key_home_dir, project_key_id, write_secret_file};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreKind {
    File,
    Dir,
    MacKeychain,
    SecretService,
}

pub trait CredentialStore {
    fn kind(&self) -> StoreKind;
    fn label(&self) -> String;
    /// `false` for the plain-file dev-only fallback.
    fn is_secure(&self) -> bool;
    fn put(&self, account: &str, secret: &[u8]) -> Result<()>;
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>>;
    fn delete(&self, account: &str) -> Result<()>;
}

fn reject_bad_account(account: &str) -> Result<()> {
    if account.is_empty() || account.contains("..") || account.starts_with('/') {
        return Err(VwlError::InvalidTask(format!(
            "Invalid credential account '{account}'"
        )));
    }
    Ok(())
}

/// Dev-only fallback: files under the per-user key home (0600).
pub struct FileStore {
    root: Option<PathBuf>,
}

impl CredentialStore for FileStore {
    fn kind(&self) -> StoreKind {
        StoreKind::File
    }
    fn label(&self) -> String {
        "file".to_string()
    }
    fn is_secure(&self) -> bool {
        false
    }
    fn put(&self, account: &str, secret: &[u8]) -> Result<()> {
        reject_bad_account(account)?;
        match &self.root {
            Some(root) => write_secret_file(&root.join(account), secret),
            None => Ok(()),
        }
    }
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>> {
        reject_bad_account(account)?;
        Ok(self
            .root
            .as_ref()
            .map(|r| r.join(account))
            .filter(|p| p.is_file())
            .and_then(|p| fs::read(p).ok()))
    }
    fn delete(&self, account: &str) -> Result<()> {
        reject_bad_account(account)?;
        if let Some(r) = &self.root {
            let _ = fs::remove_file(r.join(account));
        }
        Ok(())
    }
}

/// Directory-backed store treated as a secure store (tests, headless/enterprise mounts).
pub struct DirStore {
    root: PathBuf,
    project: String,
}

impl DirStore {
    fn path(&self, account: &str) -> PathBuf {
        self.root.join(&self.project).join(account)
    }
}

impl CredentialStore for DirStore {
    fn kind(&self) -> StoreKind {
        StoreKind::Dir
    }
    fn label(&self) -> String {
        format!("dir:{}", self.root.display())
    }
    fn is_secure(&self) -> bool {
        true
    }
    fn put(&self, account: &str, secret: &[u8]) -> Result<()> {
        reject_bad_account(account)?;
        write_secret_file(&self.path(account), secret)
    }
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>> {
        reject_bad_account(account)?;
        let p = self.path(account);
        Ok(p.is_file().then(|| fs::read(p).ok()).flatten())
    }
    fn delete(&self, account: &str) -> Result<()> {
        reject_bad_account(account)?;
        let _ = fs::remove_file(self.path(account));
        Ok(())
    }
}

/// macOS Keychain through `/usr/bin/security -i` (commands on stdin keep the secret off argv).
pub struct MacKeychain {
    service: String,
}

impl MacKeychain {
    fn run_interactive(&self, command: &str) -> Result<()> {
        let mut child = Command::new("security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| VwlError::InvalidTask(format!("macOS keychain unavailable: {e}")))?;
        child
            .stdin
            .take()
            .ok_or_else(|| VwlError::InvalidTask("security stdin unavailable".to_string()))?
            .write_all(format!("{command}\n").as_bytes())?;
        let out = child.wait_with_output()?;
        let err = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() || err.contains("returned") || err.contains("SecKeychain") {
            return Err(VwlError::InvalidTask(format!(
                "keychain operation failed: {}",
                err.trim()
            )));
        }
        Ok(())
    }
}

impl CredentialStore for MacKeychain {
    fn kind(&self) -> StoreKind {
        StoreKind::MacKeychain
    }
    fn label(&self) -> String {
        "macOS Keychain".to_string()
    }
    fn is_secure(&self) -> bool {
        true
    }
    fn put(&self, account: &str, secret: &[u8]) -> Result<()> {
        reject_bad_account(account)?;
        self.run_interactive(&format!(
            "add-generic-password -U -s \"{}\" -a \"{}\" -w \"{}\"",
            self.service,
            account,
            hex::encode(secret)
        ))
    }
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>> {
        reject_bad_account(account)?;
        let out = Command::new("security")
            .args([
                "find-generic-password",
                "-s",
                &self.service,
                "-a",
                account,
                "-w",
            ])
            .output()
            .map_err(|e| VwlError::InvalidTask(format!("macOS keychain unavailable: {e}")))?;
        if !out.status.success() {
            return Ok(None);
        }
        let hexed = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(hex::decode(hexed).ok())
    }
    fn delete(&self, account: &str) -> Result<()> {
        reject_bad_account(account)?;
        let _ = Command::new("security")
            .args([
                "delete-generic-password",
                "-s",
                &self.service,
                "-a",
                account,
            ])
            .output();
        Ok(())
    }
}

/// Linux Secret Service through `secret-tool` (secret on stdin).
pub struct SecretService {
    service: String,
}

impl CredentialStore for SecretService {
    fn kind(&self) -> StoreKind {
        StoreKind::SecretService
    }
    fn label(&self) -> String {
        "Secret Service".to_string()
    }
    fn is_secure(&self) -> bool {
        true
    }
    fn put(&self, account: &str, secret: &[u8]) -> Result<()> {
        reject_bad_account(account)?;
        let mut child = Command::new("secret-tool")
            .args([
                "store",
                "--label",
                "VWL node key",
                "service",
                &self.service,
                "account",
                account,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| VwlError::InvalidTask(format!("secret-tool unavailable: {e}")))?;
        child
            .stdin
            .take()
            .ok_or_else(|| VwlError::InvalidTask("secret-tool stdin unavailable".to_string()))?
            .write_all(hex::encode(secret).as_bytes())?;
        let out = child.wait_with_output()?;
        if !out.status.success() {
            return Err(VwlError::InvalidTask(format!(
                "secret-tool store failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(())
    }
    fn get(&self, account: &str) -> Result<Option<Vec<u8>>> {
        reject_bad_account(account)?;
        let out = Command::new("secret-tool")
            .args(["lookup", "service", &self.service, "account", account])
            .output()
            .map_err(|e| VwlError::InvalidTask(format!("secret-tool unavailable: {e}")))?;
        if !out.status.success() {
            return Ok(None);
        }
        Ok(hex::decode(String::from_utf8_lossy(&out.stdout).trim()).ok())
    }
    fn delete(&self, account: &str) -> Result<()> {
        reject_bad_account(account)?;
        let _ = Command::new("secret-tool")
            .args(["clear", "service", &self.service, "account", account])
            .output();
        Ok(())
    }
}

fn binary_available(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Choose the store for this project. An unknown explicit value fails safe to the file fallback.
pub fn select_store(repo_root: &Path) -> Box<dyn CredentialStore> {
    let project = project_key_id(repo_root);
    let service = format!("vwl/{project}");
    let choice = std::env::var("VWL_CREDENTIAL_STORE").unwrap_or_else(|_| "auto".to_string());
    let file = || -> Box<dyn CredentialStore> {
        Box::new(FileStore {
            root: key_home_dir().map(|h| h.join("keys").join(&project)),
        })
    };
    if let Some(path) = choice.strip_prefix("dir:") {
        return Box::new(DirStore {
            root: PathBuf::from(path),
            project,
        });
    }
    match choice.as_str() {
        "file" => file(),
        "keychain" if cfg!(target_os = "macos") => Box::new(MacKeychain { service }),
        "secret-service" => Box::new(SecretService { service }),
        "auto" => {
            if cfg!(target_os = "macos") && binary_available("security") {
                Box::new(MacKeychain { service })
            } else if cfg!(target_os = "linux") && binary_available("secret-tool") {
                Box::new(SecretService { service })
            } else {
                file()
            }
        }
        _ => file(),
    }
}
