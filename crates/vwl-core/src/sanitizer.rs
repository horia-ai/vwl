//! Runtime secret sanitization (spec v6.9 §376). Defense in depth, not a guarantee: exact-value
//! redaction of secrets VWL resolved/injected (kept in memory only), credential-format and
//! key=value detection, PEM/seed-phrase detection and home-path pseudonymization. Preview, least
//! privilege and non-exposure remain the primary defenses.

use crate::error::{Result, VwlError};
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum SecretKind {
    RegisteredSecret,
    PrivateKeyBlock,
    AuthorizationHeader,
    GithubToken,
    AwsAccessKey,
    ProviderApiKey,
    KeyValueSecret,
    SeedPhrase,
    HomePath,
}

impl SecretKind {
    fn label(self) -> &'static str {
        match self {
            Self::RegisteredSecret => "registered-secret",
            Self::PrivateKeyBlock => "private-key",
            Self::AuthorizationHeader => "authorization",
            Self::GithubToken => "github-token",
            Self::AwsAccessKey => "aws-access-key",
            Self::ProviderApiKey => "provider-api-key",
            Self::KeyValueSecret => "secret-value",
            Self::SeedPhrase => "seed-phrase",
            Self::HomePath => "home-path",
        }
    }

    /// Home paths are customer-identifying but not credentials; they do not block disclosure checks.
    fn is_secret(self) -> bool {
        self != Self::HomePath
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Finding {
    pub kind: SecretKind,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Sanitized {
    pub text: String,
    pub findings: Vec<Finding>,
}

struct Rule {
    kind: SecretKind,
    re: Regex,
    /// Group whose content is replaced; text before it (e.g. `token=`) is preserved.
    keep_prefix: bool,
}

pub struct Sanitizer {
    rules: Vec<Rule>,
    registered: Vec<String>,
}

impl Default for Sanitizer {
    fn default() -> Self {
        Self::new()
    }
}

fn rule(kind: SecretKind, pattern: &str, keep_prefix: bool) -> Rule {
    Rule {
        kind,
        re: Regex::new(pattern).expect("static sanitizer pattern"),
        keep_prefix,
    }
}

impl Sanitizer {
    pub fn new() -> Self {
        let rules = vec![
            rule(
                SecretKind::PrivateKeyBlock,
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
                false,
            ),
            rule(
                SecretKind::AuthorizationHeader,
                r"(?i)(authorization\s*[:=]\s*(?:bearer\s+|basic\s+|token\s+)?)([A-Za-z0-9._~+/=-]{8,})",
                true,
            ),
            rule(
                SecretKind::AuthorizationHeader,
                r"(?i)(\bbearer\s+)([A-Za-z0-9._~+/=-]{16,})",
                true,
            ),
            rule(
                SecretKind::GithubToken,
                r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,})\b",
                false,
            ),
            rule(
                SecretKind::AwsAccessKey,
                r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
                false,
            ),
            rule(
                SecretKind::ProviderApiKey,
                r"\b(?:(?:sk|rk|pk)_(?:live|test)_[A-Za-z0-9]{16,}|sk-[A-Za-z0-9_-]{20,}|xox[abprs]-[A-Za-z0-9-]{10,}|eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,})\b",
                false,
            ),
            rule(
                SecretKind::SeedPhrase,
                r"(?i)((?:seed|mnemonic|recovery)\s*(?:phrase|words)?\s*[:=]\s*)((?:[a-z]{3,8}\s+){11,23}[a-z]{3,8})",
                true,
            ),
            rule(
                SecretKind::KeyValueSecret,
                r#"(?i)((?:secret|private[_-]?key|signing[_-]?key|encryption[_-]?key|seed|password|passwd|passphrase|api[_-]?key|access[_-]?token|auth[_-]?token|token)\s*[:=]\s*["']?)([A-Za-z0-9+/=_-]{16,})"#,
                true,
            ),
            rule(
                SecretKind::HomePath,
                r"(?:/Users/[^/\s]+|/home/[^/\s]+|[A-Za-z]:\\Users\\[^\\\s]+)",
                false,
            ),
        ];
        Self {
            rules,
            registered: Vec::new(),
        }
    }

    /// Register a resolved/injected secret for exact redaction. Memory only; never persisted.
    pub fn register_secret(&mut self, value: &str) {
        if value.len() >= 8 && !self.registered.iter().any(|v| v == value) {
            self.registered.push(value.to_string());
            self.registered.sort_by_key(|v| std::cmp::Reverse(v.len()));
        }
    }

    fn run(&self, input: &str, pseudonymize_paths: bool) -> Sanitized {
        let mut text = input.to_string();
        let mut counts: BTreeMap<SecretKind, usize> = BTreeMap::new();

        for secret in &self.registered {
            let n = text.matches(secret.as_str()).count();
            if n > 0 {
                text = text.replace(secret.as_str(), "[REDACTED:registered-secret]");
                *counts.entry(SecretKind::RegisteredSecret).or_default() += n;
            }
        }
        for r in &self.rules {
            if r.kind == SecretKind::HomePath && !pseudonymize_paths {
                continue;
            }
            let label = r.kind.label();
            let mut hits = 0usize;
            let replaced =
                r.re.replace_all(&text, |caps: &Captures| {
                    hits += 1;
                    if r.kind == SecretKind::HomePath {
                        "~".to_string()
                    } else if r.keep_prefix {
                        format!("{}[REDACTED:{}]", &caps[1], label)
                    } else {
                        format!("[REDACTED:{}]", label)
                    }
                })
                .to_string();
            if hits > 0 {
                text = replaced;
                *counts.entry(r.kind).or_default() += hits;
            }
        }
        Sanitized {
            text,
            findings: counts
                .into_iter()
                .map(|(kind, count)| Finding { kind, count })
                .collect(),
        }
    }

    pub fn sanitize(&self, input: &str) -> Sanitized {
        self.run(input, true)
    }

    /// Findings that would have to be redacted before disclosure (credentials only, not paths).
    pub fn scan(&self, input: &str) -> Vec<Finding> {
        self.run(input, false)
            .findings
            .into_iter()
            .filter(|f| f.kind.is_secret())
            .collect()
    }

    /// Refuse an external disclosure (export, issue, bundle) that still contains credential material.
    pub fn assert_clean(&self, text: &str) -> Result<()> {
        let findings = self.scan(text);
        if findings.is_empty() {
            return Ok(());
        }
        let kinds: Vec<&str> = findings.iter().map(|f| f.kind.label()).collect();
        Err(VwlError::InvalidTask(format!(
            "SECRET_DETECTED: refusing disclosure, found {}",
            kinds.join(", ")
        )))
    }

    /// Sanitizer health probe for `/doctor`: a known fake credential must not survive.
    pub fn self_test() -> Result<()> {
        let probe = format!("token={}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
        let out = Sanitizer::new().sanitize(&probe);
        if out.text.contains("A1b2C3d4E5f6") || out.findings.is_empty() {
            return Err(VwlError::InvalidTask(
                "SANITIZER_UNHEALTHY: self-test credential survived sanitization".to_string(),
            ));
        }
        Ok(())
    }
}
