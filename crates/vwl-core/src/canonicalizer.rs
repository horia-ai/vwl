use crate::claim_lease::ClaimLeaseStore;
use crate::composition::CompositionVerdict;
use crate::decision::DecisionOutcome;
use crate::error::{Result, VwlError};
use crate::taxonomy::Mode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Git publication workflow profile (Wiki Sections 230–243).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PublicationProfile {
    VwlNative,
    GithubPrCompat,
}

/// Mode controlling canonical line promotion onto `promotion_target` (`main`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PromotionMode {
    Human,
    Auto,
}

/// Repository Git publication policy stored at `.vwl/git_policy.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitPublicationPolicy {
    pub base_line: String,
    pub canonical_line: String,
    pub publication_profile: PublicationProfile,
    pub promotion_target: String,
    pub promotion_mode: PromotionMode,
}

impl Default for GitPublicationPolicy {
    fn default() -> Self {
        Self {
            base_line: "main".to_string(),
            canonical_line: "agent-main".to_string(),
            publication_profile: PublicationProfile::VwlNative,
            promotion_target: "main".to_string(),
            promotion_mode: PromotionMode::Human,
        }
    }
}

impl GitPublicationPolicy {
    pub fn policy_path(repo_root: &Path) -> PathBuf {
        repo_root.join(".vwl").join("git_policy.yaml")
    }

    pub fn load_or_default(repo_root: &Path) -> Result<Self> {
        let p = Self::policy_path(repo_root);
        if !p.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(p)?;
        serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))
    }

    pub fn save(&self, repo_root: &Path) -> Result<()> {
        let p = Self::policy_path(repo_root);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let yaml =
            serde_yaml::to_string(self).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(p, yaml)?;
        Ok(())
    }
}

/// Outcome of an atomic expected-parent canonical line CAS advancement attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CanonicalAdvanceOutcome {
    Advanced,
    StaleParent,
}

/// Recorded linear causal link in `.vwl/ledger/canonical_links/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CausalLink {
    pub link_id: String,
    pub canonical_line: String,
    pub parent_commit: String,
    pub canonical_commit: String,
    pub work_unit_ids: Vec<String>,
    pub composition_proof_id: String,
    pub published_at: u64,
}

/// Auditable record emitted by `/promote` (`vwl promote`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromotionEvent {
    pub promotion_id: String,
    pub source_branch: String,
    pub target_branch: String,
    pub from_commit: String,
    pub to_commit: String,
    pub approved_by: String,
    pub causal_link_count: usize,
    pub promoted_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalAdvanceResult {
    pub outcome: CanonicalAdvanceOutcome,
    pub canonical_commit: String,
    pub current_canonical_head: String,
    pub causal_link: Option<CausalLink>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchStatusReport {
    pub base_line: String,
    pub canonical_line: String,
    pub publication_profile: PublicationProfile,
    pub promotion_target: String,
    pub promotion_mode: PromotionMode,
    pub canonical_head: Option<String>,
    pub active_claim_count: usize,
}

/// Persistent store for `CausalLink`s and `PromotionEvent`s under `.vwl/ledger/`.
pub struct CanonicalizerStore {
    links_dir: PathBuf,
    promotions_dir: PathBuf,
}

impl CanonicalizerStore {
    pub fn new(repo_root: &Path) -> Self {
        let ledger = repo_root.join(".vwl").join("ledger");
        Self {
            links_dir: ledger.join("canonical_links"),
            promotions_dir: ledger.join("promotions"),
        }
    }

    pub fn save_causal_link(&self, link: &CausalLink) -> Result<()> {
        fs::create_dir_all(&self.links_dir)?;
        let path = self.links_dir.join(format!("{}.yaml", link.link_id));
        let yaml =
            serde_yaml::to_string(link).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn list_causal_links(&self) -> Result<Vec<CausalLink>> {
        let mut items = Vec::new();
        if self.links_dir.exists() {
            for entry in fs::read_dir(&self.links_dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let l: CausalLink = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    items.push(l);
                }
            }
        }
        items.sort_by(|a, b| {
            a.published_at
                .cmp(&b.published_at)
                .then(a.link_id.cmp(&b.link_id))
        });
        Ok(items)
    }

    pub fn save_promotion(&self, ev: &PromotionEvent) -> Result<()> {
        fs::create_dir_all(&self.promotions_dir)?;
        let path = self
            .promotions_dir
            .join(format!("{}.yaml", ev.promotion_id));
        let yaml =
            serde_yaml::to_string(ev).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(path, yaml)?;
        Ok(())
    }

    pub fn list_promotions(&self) -> Result<Vec<PromotionEvent>> {
        let mut items = Vec::new();
        if self.promotions_dir.exists() {
            for entry in fs::read_dir(&self.promotions_dir)? {
                let path = entry?.path();
                if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(&path)?;
                    let p: PromotionEvent = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    items.push(p);
                }
            }
        }
        items.sort_by(|a, b| {
            a.promoted_at
                .cmp(&b.promoted_at)
                .then(a.promotion_id.cmp(&b.promotion_id))
        });
        Ok(items)
    }
}

/// Narrow Git canonical line publication, strict linear expected-parent CAS, `/promote`, and `/branch` controller.
pub struct Canonicalizer;

impl Canonicalizer {
    fn git_rev_parse(repo_root: &Path, ref_name: &str) -> Result<String> {
        let out = Command::new("git")
            .args(["rev-parse", "--verify", ref_name])
            .current_dir(repo_root)
            .output()?;
        if !out.status.success() {
            return Err(VwlError::GitCommandFailed(format!(
                "Cannot resolve ref '{}': {}",
                ref_name,
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn git_is_ancestor(repo_root: &Path, ancestor: &str, descendant: &str) -> Result<bool> {
        let out = Command::new("git")
            .args(["merge-base", "--is-ancestor", ancestor, descendant])
            .current_dir(repo_root)
            .output()?;
        Ok(out.status.success())
    }

    fn git_parent_count(repo_root: &Path, commit: &str) -> Result<usize> {
        let out = Command::new("git")
            .args(["rev-list", "--parents", "-n", "1", commit])
            .current_dir(repo_root)
            .output()?;
        if !out.status.success() {
            return Err(VwlError::GitCommandFailed(format!(
                "Cannot inspect commit parents for '{}'",
                commit
            )));
        }
        let tokens: Vec<&str> = std::str::from_utf8(&out.stdout)
            .unwrap_or("")
            .split_whitespace()
            .collect();
        Ok(tokens.len().saturating_sub(1))
    }

    /// Enforces Developer/Validator Node PR & canonical publication prohibitions under `VWL_NATIVE`.
    pub fn check_pr_creation_allowed(policy: &GitPublicationPolicy, mode: Mode) -> Result<()> {
        if policy.publication_profile == PublicationProfile::VwlNative
            && matches!(mode, Mode::Developer | Mode::Validator | Mode::SpecWriter)
        {
            return Err(VwlError::VerificationFailed(
                "PR_CREATION_NOT_PERMITTED: VWL_NATIVE policy restricts canonical publication strictly to Canonicalizer"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// Atomically advances `policy.canonical_line` (`agent-main`) strictly via expected-parent CAS.
    /// Rejects non-confirmed Decisions, non-passed Compositions, and merge commits (`parents > 1`).
    /// When `expected_parent != current_canonical_head`, returns `STALE_PARENT` without rebasing or force-pushing.
    #[allow(clippy::too_many_arguments)]
    pub fn advance_canonical_line(
        repo_root: &Path,
        store: &CanonicalizerStore,
        policy: &GitPublicationPolicy,
        expected_parent: &str,
        candidate_commit: &str,
        work_unit_ids: Vec<String>,
        composition_proof_id: &str,
        decision: DecisionOutcome,
        composition: CompositionVerdict,
        now: u64,
    ) -> Result<CanonicalAdvanceResult> {
        if decision != DecisionOutcome::Confirmed {
            return Err(VwlError::VerificationFailed(format!(
                "Canonicalizer cannot publish unconfirmed candidate '{}' ({:?})",
                candidate_commit, decision
            )));
        }
        if composition != CompositionVerdict::Passed {
            return Err(VwlError::VerificationFailed(format!(
                "Canonicalizer requires CompositionVerdict::Passed, got {:?}",
                composition
            )));
        }

        if Self::git_parent_count(repo_root, candidate_commit)? > 1 {
            return Err(VwlError::VerificationFailed(format!(
                "LINEAR_HISTORY_VIOLATION: Candidate '{}' is a merge commit (>1 parent)",
                candidate_commit
            )));
        }

        let canonical_ref = format!("refs/heads/{}", policy.canonical_line);
        let current_head = match Self::git_rev_parse(repo_root, &canonical_ref) {
            Ok(sha) => sha,
            Err(_) => {
                // Bootstrap canonical ref at expected_parent if nonexistent yet.
                let init = Command::new("git")
                    .args(["update-ref", &canonical_ref, expected_parent])
                    .current_dir(repo_root)
                    .output()?;
                if !init.status.success() {
                    return Err(VwlError::GitCommandFailed(format!(
                        "Failed to initialize canonical ref '{}'",
                        canonical_ref
                    )));
                }
                expected_parent.to_string()
            }
        };

        if current_head != expected_parent {
            return Ok(CanonicalAdvanceResult {
                outcome: CanonicalAdvanceOutcome::StaleParent,
                canonical_commit: candidate_commit.to_string(),
                current_canonical_head: current_head.clone(),
                causal_link: None,
                reason: format!(
                    "STALE_PARENT: expected parent '{}' != current '{}' on '{}'; RE_EXECUTE WorkUnit without rebase",
                    expected_parent, current_head, policy.canonical_line
                ),
            });
        }

        if !Self::git_is_ancestor(repo_root, &current_head, candidate_commit)? {
            return Err(VwlError::VerificationFailed(format!(
                "LINEAR_HISTORY_VIOLATION: '{}' is not an ancestor of '{}' (force-push disallowed)",
                current_head, candidate_commit
            )));
        }

        let cas = Command::new("git")
            .args([
                "update-ref",
                &canonical_ref,
                candidate_commit,
                &current_head,
            ])
            .current_dir(repo_root)
            .output()?;
        if !cas.status.success() {
            return Err(VwlError::GitCommandFailed(format!(
                "Canonical ref CAS update failed: {}",
                String::from_utf8_lossy(&cas.stderr).trim()
            )));
        }

        let mut hasher = Sha256::new();
        for part in [
            policy.canonical_line.as_str(),
            &current_head,
            candidate_commit,
            composition_proof_id,
            &now.to_string(),
        ] {
            hasher.update(part.as_bytes());
            hasher.update(b"\x1f");
        }
        let digest = hex::encode(hasher.finalize());
        let link = CausalLink {
            link_id: format!("LINK-{}", &digest[..14]),
            canonical_line: policy.canonical_line.clone(),
            parent_commit: current_head,
            canonical_commit: candidate_commit.to_string(),
            work_unit_ids,
            composition_proof_id: composition_proof_id.to_string(),
            published_at: now,
        };
        store.save_causal_link(&link)?;

        Ok(CanonicalAdvanceResult {
            outcome: CanonicalAdvanceOutcome::Advanced,
            canonical_commit: candidate_commit.to_string(),
            current_canonical_head: candidate_commit.to_string(),
            causal_link: Some(link),
            reason: format!(
                "Advanced '{}' atomically via linear CAS",
                policy.canonical_line
            ),
        })
    }

    /// Executes `/promote`: advances `promotion_target` (`main`) from `canonical_line` (`agent-main`).
    pub fn promote(
        repo_root: &Path,
        store: &CanonicalizerStore,
        policy: &GitPublicationPolicy,
        human_approved: bool,
        approved_by: &str,
        unresolved_challenges: usize,
        now: u64,
    ) -> Result<PromotionEvent> {
        if policy.promotion_mode == PromotionMode::Human
            && (!human_approved || approved_by.trim().is_empty())
        {
            return Err(VwlError::VerificationFailed(
                "PROMOTION_DENIED: PromotionMode::Human requires explicit human approval and actor"
                    .to_string(),
            ));
        }
        if unresolved_challenges > 0 {
            return Err(VwlError::VerificationFailed(format!(
                "PROMOTION_BLOCKED: {} unresolved challenge(s) prevent promotion",
                unresolved_challenges
            )));
        }

        let src_ref = format!("refs/heads/{}", policy.canonical_line);
        let dst_ref = format!("refs/heads/{}", policy.promotion_target);
        let src_sha = Self::git_rev_parse(repo_root, &src_ref)?;
        let dst_sha = Self::git_rev_parse(repo_root, &dst_ref)?;

        if !Self::git_is_ancestor(repo_root, &dst_sha, &src_sha)? {
            return Err(VwlError::VerificationFailed(format!(
                "PROMOTION_DIVERGED: target '{}' ({}) is not an ancestor of '{}' ({})",
                policy.promotion_target, dst_sha, policy.canonical_line, src_sha
            )));
        }

        let cas = Command::new("git")
            .args(["update-ref", &dst_ref, &src_sha, &dst_sha])
            .current_dir(repo_root)
            .output()?;
        if !cas.status.success() {
            return Err(VwlError::GitCommandFailed(format!(
                "Failed to advance promotion target '{}': {}",
                dst_ref,
                String::from_utf8_lossy(&cas.stderr).trim()
            )));
        }

        let links = store.list_causal_links()?;
        let ev = PromotionEvent {
            promotion_id: format!("PROMO-{}-{}", &src_sha[..8.min(src_sha.len())], now),
            source_branch: policy.canonical_line.clone(),
            target_branch: policy.promotion_target.clone(),
            from_commit: dst_sha,
            to_commit: src_sha,
            approved_by: approved_by.to_string(),
            causal_link_count: links.len(),
            promoted_at: now,
        };
        store.save_promotion(&ev)?;
        Ok(ev)
    }

    pub fn branch_status(
        repo_root: &Path,
        leases: &ClaimLeaseStore,
        policy: &GitPublicationPolicy,
        now: u64,
    ) -> Result<BranchStatusReport> {
        let active_claims = leases
            .list_leases()?
            .into_iter()
            .filter(|l| l.is_active(now))
            .count();
        let canonical_ref = format!("refs/heads/{}", policy.canonical_line);
        let canonical_head = Self::git_rev_parse(repo_root, &canonical_ref).ok();

        Ok(BranchStatusReport {
            base_line: policy.base_line.clone(),
            canonical_line: policy.canonical_line.clone(),
            publication_profile: policy.publication_profile,
            promotion_target: policy.promotion_target.clone(),
            promotion_mode: policy.promotion_mode,
            canonical_head,
            active_claim_count: active_claims,
        })
    }

    /// Safely updates `canonical_line` (`/branch set <name>`), blocking switches if active claims exist or targeting `base_line`.
    pub fn set_canonical_branch(
        repo_root: &Path,
        leases: &ClaimLeaseStore,
        policy: &GitPublicationPolicy,
        new_canonical_line: &str,
        now: u64,
    ) -> Result<GitPublicationPolicy> {
        let trimmed = new_canonical_line.trim();
        if trimmed.is_empty() {
            return Err(VwlError::InvalidTask(
                "Canonical branch name cannot be empty".to_string(),
            ));
        }
        if trimmed == policy.base_line {
            return Err(VwlError::VerificationFailed(format!(
                "BRANCH_CHANGE_BLOCKED: Cannot point canonical_line directly at protected base_line '{}'",
                policy.base_line
            )));
        }

        let active_claims = leases
            .list_leases()?
            .into_iter()
            .filter(|l| l.is_active(now))
            .count();
        if active_claims > 0 {
            return Err(VwlError::LedgerError(format!(
                "BRANCH_CHANGE_BLOCKED: {} active ClaimLease(s) exist; drain active work first",
                active_claims
            )));
        }

        let mut next = policy.clone();
        next.canonical_line = trimmed.to_string();
        next.save(repo_root)?;
        Ok(next)
    }
}
