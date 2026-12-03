//! `/report` core (spec v6.9 §354, §356, §358, §377): a `vwl.report/v1` ReportEnvelope assembled only
//! from authoritative local state, sanitized, digest-bound and exportable. Nothing here uploads
//! anything; submission to the trusted tracker is a separate, user-approved step (#327).

use crate::error::{Result, VwlError};
use crate::readiness::DoctorEngine;
use crate::sanitizer::{Finding, Sanitizer, SecretKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const REPORT_SCHEMA: &str = "vwl.report/v1";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ReportCategory {
    Bug,
    Crash,
    IncorrectBehavior,
    Installation,
    Performance,
    Compatibility,
    Documentation,
    FeatureRequest,
    Security,
    Other,
}

impl ReportCategory {
    pub fn parse(raw: &str) -> Result<Self> {
        Ok(match raw.trim().to_ascii_lowercase().as_str() {
            "bug" => Self::Bug,
            "crash" => Self::Crash,
            "incorrect-behavior" => Self::IncorrectBehavior,
            "installation" => Self::Installation,
            "performance" => Self::Performance,
            "compatibility" => Self::Compatibility,
            "documentation" => Self::Documentation,
            "feature-request" => Self::FeatureRequest,
            "security" => Self::Security,
            "other" => Self::Other,
            other => {
                return Err(VwlError::InvalidTask(format!(
                    "Unknown report category '{other}' (bug, crash, incorrect-behavior, installation, performance, compatibility, documentation, feature-request, security, other)"
                )))
            }
        })
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::Crash => "crash",
            Self::IncorrectBehavior => "incorrect-behavior",
            Self::Installation => "installation",
            Self::Performance => "performance",
            Self::Compatibility => "compatibility",
            Self::Documentation => "documentation",
            Self::FeatureRequest => "feature-request",
            Self::Security => "security",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReportInput {
    pub category: String,
    pub command: String,
    pub error_code: Option<String>,
    pub harness: Option<String>,
    pub role: Option<String>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductInfo {
    pub version: String,
    pub protocol_profile: String,
    pub distribution_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvironmentInfo {
    pub os: String,
    pub arch: String,
    pub harness: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationInfo {
    pub command: String,
    pub error_code: Option<String>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionInfo {
    pub role: Option<String>,
    pub role_plan_digest: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorFinding {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticsInfo {
    pub doctor_available: bool,
    pub doctor: Vec<DoctorFinding>,
    pub warnings: Vec<String>,
}

/// Skill/MCP/tool names are excluded by default projection policy (proprietary names may leak).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CapabilitiesInfo {
    pub skills: Vec<String>,
    pub mcps: Vec<String>,
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisclosureInfo {
    pub source_code: bool,
    pub raw_ledger: bool,
    pub secrets: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedactionInfo {
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DestinationInfo {
    /// `local-export` until a trusted tracker target is verified and the user approves submission.
    pub trusted_target: String,
    /// Support repository this report would be submitted to (wiki v7.6 §537): resolved from the VWL
    /// distribution or trusted user config, never from the customer Project. Nothing is sent by `prepare`.
    #[serde(default)]
    pub support_repo: String,
    /// Security reports never become public issues.
    pub public_issue_allowed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportEnvelope {
    pub schema: String,
    pub report_id: String,
    pub category: ReportCategory,
    pub product: ProductInfo,
    pub environment: EnvironmentInfo,
    pub operation: OperationInfo,
    pub execution: ExecutionInfo,
    pub diagnostics: DiagnosticsInfo,
    pub capabilities: CapabilitiesInfo,
    pub disclosure: DisclosureInfo,
    pub redaction: RedactionInfo,
    pub destination: DestinationInfo,
    pub digest: String,
}

#[derive(Debug, Clone)]
pub struct ExportPaths {
    pub json: PathBuf,
    pub markdown: PathBuf,
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn canonical_json(env: &ReportEnvelope) -> String {
    // serde_json::Value objects are BTreeMap-backed, so keys serialize in sorted order.
    serde_json::to_string(&serde_json::to_value(env).expect("envelope serializes"))
        .expect("value serializes")
}

fn strip_volatile(detail: &str) -> String {
    let mut out = String::new();
    let mut rest = detail;
    while let Some(pos) = rest.find("checked_at=") {
        out.push_str(&rest[..pos]);
        out.push_str("checked_at=<t>");
        let tail = &rest[pos + "checked_at=".len()..];
        let digits = tail.chars().take_while(|c| c.is_ascii_digit()).count();
        rest = &tail[digits..];
    }
    out.push_str(rest);
    out
}

fn sanitize_value(v: &mut Value, s: &Sanitizer, counts: &mut BTreeMap<SecretKind, usize>) {
    match v {
        Value::String(text) => {
            let out = s.sanitize(text);
            for f in out.findings {
                *counts.entry(f.kind).or_default() += f.count;
            }
            *text = out.text;
        }
        Value::Array(items) => items.iter_mut().for_each(|i| sanitize_value(i, s, counts)),
        Value::Object(map) => map.values_mut().for_each(|i| sanitize_value(i, s, counts)),
        _ => {}
    }
}

pub struct ReportBuilder;

impl ReportBuilder {
    pub fn build(repo_root: &Path, input: &ReportInput) -> Result<ReportEnvelope> {
        let category = ReportCategory::parse(&input.category)?;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let (doctor_available, doctor, warnings) = match DoctorEngine::check(repo_root, now) {
            Ok(rep) => (
                true,
                rep.predicates
                    .iter()
                    .map(|p| DoctorFinding {
                        name: p.name.clone(),
                        passed: p.passed,
                        detail: strip_volatile(&p.detail),
                    })
                    .collect(),
                rep.warnings.iter().map(|w| strip_volatile(w)).collect(),
            ),
            Err(e) => (false, Vec::new(), vec![format!("doctor unavailable: {e}")]),
        };

        let profile_digest = fs::read(repo_root.join(".vwl").join("protocol_profile.yaml"))
            .map(|b| format!("sha256:{}", sha256_hex(&b)))
            .unwrap_or_else(|_| "none".to_string());
        let distribution_digest = std::env::current_exe()
            .ok()
            .and_then(|p| fs::read(p).ok())
            .map(|b| format!("sha256:{}", sha256_hex(&b)))
            .unwrap_or_else(|| "unknown".to_string());

        let mut env = ReportEnvelope {
            schema: REPORT_SCHEMA.to_string(),
            report_id: String::new(),
            category,
            product: ProductInfo {
                version: env!("CARGO_PKG_VERSION").to_string(),
                protocol_profile: profile_digest,
                distribution_digest,
            },
            environment: EnvironmentInfo {
                os: std::env::consts::OS.to_string(),
                arch: std::env::consts::ARCH.to_string(),
                harness: input.harness.clone(),
            },
            operation: OperationInfo {
                command: input.command.clone(),
                error_code: input.error_code.clone(),
                summary: input.summary.clone(),
            },
            execution: ExecutionInfo {
                role: input.role.clone(),
                role_plan_digest: None,
            },
            diagnostics: DiagnosticsInfo {
                doctor_available,
                doctor,
                warnings,
            },
            capabilities: CapabilitiesInfo::default(),
            disclosure: DisclosureInfo {
                source_code: false,
                raw_ledger: false,
                secrets: false,
            },
            redaction: RedactionInfo {
                findings: Vec::new(),
            },
            destination: DestinationInfo {
                trusted_target: "local-export".to_string(),
                support_repo: crate::key_custody::key_home_dir()
                    .and_then(|home| {
                        crate::support_target::SupportTarget::resolve(repo_root, &home).ok()
                    })
                    .map(|t| t.repo)
                    .unwrap_or_else(|| {
                        crate::support_target::DISTRIBUTION_SUPPORT_REPO.to_string()
                    }),
                public_issue_allowed: category != ReportCategory::Security,
            },
            digest: String::new(),
        };

        // Sanitize every string field, then bind identity and digest to the sanitized content.
        let sanitizer = Sanitizer::new();
        let mut value =
            serde_json::to_value(&env).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let mut counts = BTreeMap::new();
        sanitize_value(&mut value, &sanitizer, &mut counts);
        env = serde_json::from_value(value)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        env.redaction.findings = counts
            .into_iter()
            .map(|(kind, count)| Finding { kind, count })
            .collect();

        env.report_id = String::new();
        env.digest = String::new();
        let id_hash = sha256_hex(canonical_json(&env).as_bytes());
        env.report_id = format!("RPT-{}", &id_hash[..12]);
        env.digest = format!("sha256:{}", sha256_hex(canonical_json(&env).as_bytes()));
        Ok(env)
    }

    /// Write sanitized JSON + Markdown under `.vwl/reports/`. Refuses if credential material survives.
    pub fn export(repo_root: &Path, env: &ReportEnvelope) -> Result<ExportPaths> {
        env.verify_digest()?;
        let json = serde_json::to_string_pretty(env)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let markdown = env.to_markdown();
        let sanitizer = Sanitizer::new();
        sanitizer.assert_clean(&json)?;
        sanitizer.assert_clean(&markdown)?;
        let dir = repo_root.join(".vwl").join("reports");
        fs::create_dir_all(&dir)?;
        let json_path = dir.join(format!("{}.json", env.report_id));
        let md_path = dir.join(format!("{}.md", env.report_id));
        fs::write(&json_path, json)?;
        fs::write(&md_path, markdown)?;
        Ok(ExportPaths {
            json: json_path,
            markdown: md_path,
        })
    }
}

impl ReportEnvelope {
    pub fn verify_digest(&self) -> Result<()> {
        let mut copy = self.clone();
        copy.digest = String::new();
        let expected = format!("sha256:{}", sha256_hex(canonical_json(&copy).as_bytes()));
        if expected != self.digest {
            return Err(VwlError::InvalidTask(
                "REPORT_DIGEST_MISMATCH: report changed after preview; a new preview is required"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// Human projection used for preview, export and (later) the GitHub issue body.
    pub fn to_markdown(&self) -> String {
        let mut md = String::new();
        if self.category == ReportCategory::Security {
            md.push_str("> **PRIVATE SECURITY REPORT** - do not post publicly. Send only through the trusted private security route, or keep this local export.\n\n");
        }
        md.push_str(&format!(
            "# VWL report {} ({})\n\n",
            self.report_id,
            self.category.as_str()
        ));
        md.push_str(&format!(
            "- Product: vwl {} (profile {}, distribution {})\n- Environment: {} / {} / harness {}\n- Command: `{}`\n- Error code: {}\n",
            self.product.version,
            self.product.protocol_profile,
            self.product.distribution_digest,
            self.environment.os,
            self.environment.arch,
            self.environment.harness.as_deref().unwrap_or("unknown"),
            self.operation.command,
            self.operation.error_code.as_deref().unwrap_or("none"),
        ));
        if let Some(s) = &self.operation.summary {
            md.push_str(&format!("\n## Summary\n{s}\n"));
        }
        md.push_str("\n## Doctor\n");
        if self.diagnostics.doctor_available {
            for d in &self.diagnostics.doctor {
                md.push_str(&format!(
                    "- {} {} ({})\n",
                    if d.passed { "PASS" } else { "FAIL" },
                    d.name,
                    d.detail
                ));
            }
        } else {
            md.push_str("- unavailable\n");
        }
        for w in &self.diagnostics.warnings {
            md.push_str(&format!("- warning: {w}\n"));
        }
        md.push_str(&format!(
            "\n## Disclosure\n- source code: {}\n- raw ledger: {}\n- secrets: {}\n- redactions applied: {}\n",
            self.disclosure.source_code,
            self.disclosure.raw_ledger,
            self.disclosure.secrets,
            self.redaction.findings.iter().map(|f| f.count).sum::<usize>()
        ));
        md.push_str(&format!(
            "\n## Destination\n{} (public issue allowed: {})\nSupport target if you submit: {} (not sent automatically)\n\nDigest: {}\n",
            self.destination.trusted_target,
            self.destination.public_issue_allowed,
            self.destination.support_repo,
            self.digest
        ));
        md
    }
}
