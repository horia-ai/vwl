#[cfg(target_os = "linux")]
use std::fs;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use vwl_core::{HostProvenance, IndependencePolicy, NodeHostInfo};

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

struct EnvVarGuard {
    key: &'static str,
    value: Option<String>,
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        if let Some(value) = &self.value {
            std::env::set_var(self.key, value);
        } else {
            std::env::remove_var(self.key);
        }
    }
}

fn clear_env_var(key: &'static str) -> EnvVarGuard {
    let value = std::env::var(key).ok();
    std::env::remove_var(key);
    EnvVarGuard { key, value }
}

fn raw_identifier_candidates() -> Vec<String> {
    let mut ids = Vec::new();

    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = Command::new("ioreg")
            .args(["-rd1", "-c", "IOPlatformExpertDevice"])
            .output()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                if line.contains("IOPlatformUUID") {
                    if let Some(value) = line.split('"').nth(3) {
                        ids.push(value.trim().to_string());
                    }
                    break;
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(raw) = fs::read_to_string("/etc/machine-id") {
            let raw = raw.trim();
            if !raw.is_empty() {
                ids.push(raw.to_string());
            }
        }
    }

    for key in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim();
            if !value.is_empty() {
                ids.push(value.to_string());
            }
        }
    }

    if let Ok(output) = Command::new("hostname").output() {
        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !value.is_empty() {
            ids.push(value);
        }
    }

    ids.sort();
    ids.dedup();
    ids
}

fn host(host_id: &str, os_account: &str, trust_domain: &str) -> HostProvenance {
    HostProvenance::from_parts(host_id, os_account, trust_domain)
}

#[test]
fn test_host_provenance_detect_is_deterministic_and_never_exposes_raw_identifiers() {
    let _env_guard = env_lock().lock().unwrap();
    let _trust_domain = clear_env_var("VWL_TRUST_DOMAIN");

    let first = HostProvenance::detect();
    let second = HostProvenance::detect();

    assert_eq!(first, second);
    assert!(first.host_id.starts_with("host-"));
    assert_eq!(first.host_id.len(), 69);
    assert!(first.host_id[5..].chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!first.os_account.trim().is_empty());
    assert_eq!(
        first.trust_domain,
        format!("{}/{}", first.host_id, first.os_account)
    );

    for raw in raw_identifier_candidates() {
        assert!(
            !first.host_id.contains(&raw),
            "host_id leaked raw identifier '{raw}': {first:?}"
        );
        assert!(
            !first.trust_domain.contains(&raw),
            "trust_domain leaked raw identifier '{raw}': {first:?}"
        );
    }
}

#[test]
fn test_host_provenance_from_parts_preserves_public_values() {
    let provenance = HostProvenance::from_parts("host-abc", "alice", "domain-a");

    assert_eq!(provenance.host_id, "host-abc");
    assert_eq!(provenance.os_account, "alice");
    assert_eq!(provenance.trust_domain, "domain-a");
}

#[test]
fn test_independence_policy_node_rule() {
    let shared = host("host-aa", "alice", "domain-a");
    let developer = NodeHostInfo {
        node_id: "N101".to_string(),
        host: Some(shared.clone()),
    };
    let validator = NodeHostInfo {
        node_id: "N201".to_string(),
        host: Some(shared),
    };
    let same_node = NodeHostInfo {
        node_id: "N101".to_string(),
        host: None,
    };

    assert_eq!(IndependencePolicy::default(), IndependencePolicy::Node);
    assert_eq!(
        IndependencePolicy::parse("node").unwrap(),
        IndependencePolicy::Node
    );
    assert_eq!(
        IndependencePolicy::parse("account").unwrap(),
        IndependencePolicy::OsAccount
    );
    assert_eq!(
        IndependencePolicy::parse("domain").unwrap(),
        IndependencePolicy::TrustDomain
    );
    assert!(IndependencePolicy::parse("weird").is_err());

    assert!(IndependencePolicy::Node
        .check(&developer, &validator)
        .is_ok());

    let err = IndependencePolicy::Node
        .check(&developer, &same_node)
        .unwrap_err();
    assert!(err.starts_with("INDEPENDENCE_UNAVAILABLE:"));
    assert!(err.contains("N101"));
    assert!(err.contains("same node"));
}

#[test]
fn test_independence_policy_os_account_rule_and_unknown_host() {
    let developer = NodeHostInfo {
        node_id: "N101".to_string(),
        host: Some(host("host-aa", "alice", "domain-a")),
    };
    let same_account = NodeHostInfo {
        node_id: "N201".to_string(),
        host: Some(host("host-aa", "alice", "domain-b")),
    };
    let different_account = NodeHostInfo {
        node_id: "N202".to_string(),
        host: Some(host("host-aa", "bob", "domain-a")),
    };
    let unknown_host = NodeHostInfo {
        node_id: "N203".to_string(),
        host: None,
    };

    let err = IndependencePolicy::OsAccount
        .check(&developer, &same_account)
        .unwrap_err();
    assert!(err.starts_with("INDEPENDENCE_UNAVAILABLE:"));
    assert!(err.contains("host/account"));
    assert!(err.contains("host-aa"));
    assert!(err.contains("alice"));

    assert!(IndependencePolicy::OsAccount
        .check(&developer, &different_account)
        .is_ok());

    let err = IndependencePolicy::OsAccount
        .check(&developer, &unknown_host)
        .unwrap_err();
    assert!(err.starts_with("INDEPENDENCE_UNAVAILABLE:"));
    assert!(err.contains("missing host provenance"));
}

#[test]
fn test_independence_policy_trust_domain_rule_and_unknown_host() {
    let developer = NodeHostInfo {
        node_id: "N101".to_string(),
        host: Some(host("host-aa", "alice", "host-aa/alice")),
    };
    let same_domain = NodeHostInfo {
        node_id: "N201".to_string(),
        host: Some(host("host-aa", "alice", "host-aa/alice")),
    };
    let different_domain_same_host = NodeHostInfo {
        node_id: "N202".to_string(),
        host: Some(host("host-aa", "alice", "other")),
    };
    let unknown_host = NodeHostInfo {
        node_id: "N203".to_string(),
        host: None,
    };

    let err = IndependencePolicy::TrustDomain
        .check(&developer, &same_domain)
        .unwrap_err();
    assert!(err.starts_with("INDEPENDENCE_UNAVAILABLE:"));
    assert!(err.contains("trust domain"));
    assert!(err.contains("host-aa/alice"));

    assert!(IndependencePolicy::TrustDomain
        .check(&developer, &different_domain_same_host)
        .is_ok());

    let err = IndependencePolicy::TrustDomain
        .check(&developer, &unknown_host)
        .unwrap_err();
    assert!(err.starts_with("INDEPENDENCE_UNAVAILABLE:"));
    assert!(err.contains("missing host provenance"));
}
