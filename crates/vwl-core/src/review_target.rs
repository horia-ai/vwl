//! Immutable ReviewTarget for flexible validation entry points (wiki v7.5 §512-§515): a commit, PR or
//! branch is pinned to base SHA, head SHA and a diff digest. If the head moves, the old target is STALE and a
//! new target (new id) is required. A legacy change with no Spec gets a review-time contract that says so;
//! a historical Spec is never fabricated.

use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewKind {
    Commit,
    Pr,
    Branch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractProvenance {
    /// No Spec existed; the acceptance contract was derived when the review was requested.
    ReviewTimeDerived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewStatus {
    Current,
    Stale,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewContract {
    pub derived_at_review: bool,
    pub statement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewTarget {
    pub id: String,
    pub kind: ReviewKind,
    pub base_sha: String,
    pub head_sha: String,
    pub diff_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_number: Option<u64>,
    pub contract_provenance: ContractProvenance,
    pub acceptance_contract: ReviewContract,
    /// Always None for review-time targets: no historical Spec is invented.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_id: Option<String>,
}

fn git(repo_root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo_root)
        .output()
        .map_err(|e| VwlError::GitCommandFailed(e.to_string()))?;
    if !out.status.success() {
        return Err(VwlError::GitCommandFailed(format!(
            "REVIEW_TARGET_UNRESOLVED: git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(out.stdout)
}

fn rev(repo_root: &Path, spec: &str) -> Result<String> {
    let arg = format!("{spec}^{{commit}}");
    let out = git(repo_root, &["rev-parse", "--verify", "--quiet", &arg]).map_err(|_| {
        VwlError::GitCommandFailed(format!(
            "REVIEW_TARGET_UNRESOLVED: '{spec}' is not a commit"
        ))
    })?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

fn diff_digest(repo_root: &Path, base: &str, head: &str) -> Result<String> {
    let diff = git(
        repo_root,
        &["diff", "--no-ext-diff", "--binary", base, head],
    )?;
    Ok(hex::encode(Sha256::digest(&diff)))
}

impl ReviewTarget {
    fn build(
        repo_root: &Path,
        kind: ReviewKind,
        base: &str,
        head: &str,
        pr_number: Option<u64>,
    ) -> Result<Self> {
        let digest = diff_digest(repo_root, base, head)?;
        let id = format!("RT-{}-{}", &head[..12.min(head.len())], &digest[..8]);
        let statement = format!(
            "Acceptance contract derived at review time (no Spec existed): the change {}..{} must build, pass the project's existing gates and not break previously accepted behaviour.",
            &base[..12.min(base.len())],
            &head[..12.min(head.len())]
        );
        Ok(Self {
            id,
            kind,
            base_sha: base.to_string(),
            head_sha: head.to_string(),
            diff_digest: digest,
            pr_number,
            contract_provenance: ContractProvenance::ReviewTimeDerived,
            acceptance_contract: ReviewContract {
                derived_at_review: true,
                statement,
            },
            spec_id: None,
        })
    }

    pub fn from_commit(repo_root: &Path, sha: &str) -> Result<Self> {
        let head = rev(repo_root, sha)?;
        let base =
            rev(repo_root, &format!("{head}^")).unwrap_or_else(|_| EMPTY_TREE_SHA.to_string());
        Self::build(repo_root, ReviewKind::Commit, &base, &head, None)
    }

    pub fn from_pr(repo_root: &Path, pr: u64, base_sha: &str, head_sha: &str) -> Result<Self> {
        let base = rev(repo_root, base_sha)?;
        let head = rev(repo_root, head_sha)?;
        Self::build(repo_root, ReviewKind::Pr, &base, &head, Some(pr))
    }

    pub fn from_branch(repo_root: &Path, branch: &str, onto: &str) -> Result<Self> {
        let head = rev(repo_root, branch)?;
        let onto_sha = rev(repo_root, onto)?;
        let mb = git(repo_root, &["merge-base", &onto_sha, &head])?;
        let base = String::from_utf8_lossy(&mb).trim().to_string();
        Self::build(repo_root, ReviewKind::Branch, &base, &head, None)
    }

    pub fn status_for_head(&self, current_head: &str) -> ReviewStatus {
        if current_head == self.head_sha {
            ReviewStatus::Current
        } else {
            ReviewStatus::Stale
        }
    }
}

pub struct ReviewTargetStore {
    dir: PathBuf,
}

impl ReviewTargetStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root.join(".vwl").join("ledger").join("review_targets"),
        }
    }

    fn path(&self, id: &str) -> Result<PathBuf> {
        if id.is_empty() || id.contains('/') || id.contains("..") {
            return Err(VwlError::InvalidTask(format!(
                "Invalid review target id '{id}'"
            )));
        }
        Ok(self.dir.join(format!("{id}.yaml")))
    }

    /// Immutable: re-recording the same id is a no-op.
    pub fn record(&self, target: &ReviewTarget) -> Result<()> {
        let path = self.path(&target.id)?;
        if path.exists() {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)?;
        let yaml = serde_yaml::to_string(target)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let tmp = self.dir.join(format!(".{}.tmp", target.id));
        fs::write(&tmp, yaml)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<Option<ReviewTarget>> {
        let path = self.path(id)?;
        if !path.exists() {
            return Ok(None);
        }
        serde_yaml::from_str(&fs::read_to_string(path)?)
            .map(Some)
            .map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn list(&self) -> Result<Vec<ReviewTarget>> {
        let mut out = Vec::new();
        if !self.dir.exists() {
            return Ok(out);
        }
        for entry in fs::read_dir(&self.dir)? {
            let p = entry?.path();
            if p.extension().is_some_and(|e| e == "yaml") {
                out.push(
                    serde_yaml::from_str(&fs::read_to_string(&p)?)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?,
                );
            }
        }
        out.sort_by(|a: &ReviewTarget, b| a.id.cmp(&b.id));
        Ok(out)
    }
}
