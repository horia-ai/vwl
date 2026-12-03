use crate::error::{Result, VwlError};
use crate::host_provenance::HostProvenance;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum IndependencePolicy {
    #[default]
    Node,
    #[serde(rename = "account")]
    OsAccount,
    #[serde(rename = "domain")]
    TrustDomain,
}

impl IndependencePolicy {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw
            .trim()
            .to_ascii_lowercase()
            .replace(['-', '_', ' '], "")
            .as_str()
        {
            "node" => Ok(Self::Node),
            "account" | "osaccount" => Ok(Self::OsAccount),
            "domain" | "trustdomain" => Ok(Self::TrustDomain),
            _ => Err(VwlError::InvalidTask(format!(
                "Unknown independence policy '{}'. Expected node, account, or domain.",
                raw
            ))),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Node => "node",
            Self::OsAccount => "account",
            Self::TrustDomain => "domain",
        }
    }

    pub fn check(
        &self,
        developer: &NodeHostInfo,
        validator: &NodeHostInfo,
    ) -> std::result::Result<(), String> {
        if developer.node_id == validator.node_id {
            return Err(independence_error(format!(
                "developer node '{}' and validator node '{}' are the same node",
                developer.node_id, validator.node_id
            )));
        }

        match self {
            Self::Node => Ok(()),
            Self::OsAccount => {
                let (developer_host, validator_host) = require_hosts(*self, developer, validator)?;
                if developer_host.host_id == validator_host.host_id
                    && developer_host.os_account == validator_host.os_account
                {
                    return Err(independence_error(format!(
                        "developer node '{}' and validator node '{}' share host/account pair '{}/{}'",
                        developer.node_id,
                        validator.node_id,
                        developer_host.host_id,
                        developer_host.os_account
                    )));
                }
                Ok(())
            }
            Self::TrustDomain => {
                let (developer_host, validator_host) = require_hosts(*self, developer, validator)?;
                if developer_host.trust_domain == validator_host.trust_domain {
                    return Err(independence_error(format!(
                        "developer node '{}' and validator node '{}' share trust domain '{}'",
                        developer.node_id, validator.node_id, developer_host.trust_domain
                    )));
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NodeHostInfo {
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostProvenance>,
}

fn require_hosts<'a>(
    policy: IndependencePolicy,
    developer: &'a NodeHostInfo,
    validator: &'a NodeHostInfo,
) -> std::result::Result<(&'a HostProvenance, &'a HostProvenance), String> {
    match (&developer.host, &validator.host) {
        (Some(developer_host), Some(validator_host)) => Ok((developer_host, validator_host)),
        _ => Err(independence_error(format!(
            "developer node '{}' and validator node '{}' are missing host provenance required for {} policy",
            developer.node_id,
            validator.node_id,
            policy.as_str()
        ))),
    }
}

fn independence_error(detail: String) -> String {
    format!("INDEPENDENCE_UNAVAILABLE: {detail}")
}
