use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostProvenance {
    pub host_id: String,
    pub os_account: String,
    pub trust_domain: String,
}

impl HostProvenance {
    pub fn detect() -> Self {
        let raw_host = detect_stable_machine_identifier();
        Self::from_machine_identifier(raw_host)
    }

    pub fn from_parts(
        host_id: impl Into<String>,
        os_account: impl Into<String>,
        trust_domain: impl Into<String>,
    ) -> Self {
        Self {
            host_id: host_id.into(),
            os_account: os_account.into(),
            trust_domain: trust_domain.into(),
        }
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml =
            serde_yaml::to_string(self).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)?;
        serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn short_host_id(&self) -> String {
        self.host_id.chars().take(12).collect()
    }

    pub(crate) fn detect_for_host_id(host_id: impl Into<String>) -> Self {
        let host_id = host_id.into();
        let os_account = detect_os_account();
        let trust_domain =
            trust_domain_override().unwrap_or_else(|| format!("{}/{}", host_id, os_account));
        Self::from_parts(host_id, os_account, trust_domain)
    }

    fn from_machine_identifier(machine_identifier: String) -> Self {
        let host_id = format!("host-{}", sha256_hex(machine_identifier.trim()));
        let os_account = detect_os_account();
        let trust_domain =
            trust_domain_override().unwrap_or_else(|| format!("{}/{}", host_id, os_account));
        Self::from_parts(host_id, os_account, trust_domain)
    }
}

fn detect_stable_machine_identifier() -> String {
    #[cfg(target_os = "macos")]
    if let Some(uuid) = detect_ioplatform_uuid() {
        return uuid;
    }

    #[cfg(target_os = "linux")]
    if let Some(machine_id) = read_trimmed_file("/etc/machine-id") {
        return machine_id;
    }

    detect_hostname()
}

fn detect_os_account() -> String {
    first_nonempty_env(&["USER", "USERNAME"])
        .or_else(|| command_trimmed_output("id", &["-un"]))
        .unwrap_or_else(|| "unknown-user".to_string())
}

fn detect_hostname() -> String {
    first_nonempty_env(&["HOSTNAME", "COMPUTERNAME"])
        .or_else(|| command_trimmed_output("hostname", &[]))
        .unwrap_or_else(|| "unknown-host".to_string())
}

fn trust_domain_override() -> Option<String> {
    first_nonempty_env(&["VWL_TRUST_DOMAIN"])
}

fn first_nonempty_env(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

fn command_trimmed_output(command: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(command).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

#[cfg(target_os = "macos")]
fn detect_ioplatform_uuid() -> Option<String> {
    let output = Command::new("ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|line| line.contains("IOPlatformUUID"))
        .and_then(|line| line.split('"').nth(3))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

#[cfg(target_os = "linux")]
fn read_trimmed_file(path: &str) -> Option<String> {
    let value = fs::read_to_string(path).ok()?;
    let value = value.trim().to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn sha256_hex(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    hex::encode(hasher.finalize())
}
