use crate::canonicalizer::CausalLink;
use crate::error::{Result, VwlError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use std::sync::atomic::{AtomicU64, Ordering};

pub const SEARCH_STRATEGY_VERSION: &str = "causal-tree-v1";
static SANDBOX_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Deterministic reproducible test descriptor used to probe regression subtrees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegressionTest {
    pub test_id: String,
    pub command: String,
    pub stability_runs: u32,
    pub test_digest: String,
}

impl RegressionTest {
    pub fn new(
        test_id: impl Into<String>,
        command: impl Into<String>,
        stability_runs: u32,
    ) -> Self {
        let test_id = test_id.into();
        let command = command.into();
        let stability_runs = stability_runs.max(1);
        let mut hasher = Sha256::new();
        hasher.update(test_id.as_bytes());
        hasher.update(b"\n");
        hasher.update(command.as_bytes());
        let test_digest = format!("sha256:{}", hex::encode(hasher.finalize()));
        Self {
            test_id,
            command,
            stability_runs,
            test_digest,
        }
    }
}

/// Hierarchical causal/composition node stored in or reconstructed from the VWL ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CausalNode {
    pub node_id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_unit_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub touched_files: Vec<String>,
    #[serde(default)]
    pub children: Vec<CausalNode>,
}

impl CausalNode {
    pub fn leaf(
        wu_id: impl Into<String>,
        commit_sha: impl Into<String>,
        dependencies: Vec<String>,
        touched_files: Vec<String>,
    ) -> Self {
        let wu = wu_id.into();
        Self {
            node_id: wu.clone(),
            label: wu.clone(),
            work_unit_id: Some(wu),
            commit_sha: Some(commit_sha.into()),
            dependencies,
            touched_files,
            children: Vec::new(),
        }
    }

    pub fn collect_leaf_work_units(&self) -> Vec<String> {
        if self.children.is_empty() {
            return vec![self
                .work_unit_id
                .clone()
                .unwrap_or_else(|| self.node_id.clone())];
        }
        let mut out = Vec::new();
        for child in &self.children {
            for wu in child.collect_leaf_work_units() {
                if !out.contains(&wu) {
                    out.push(wu);
                }
            }
        }
        out
    }

    pub fn collect_commits(&self) -> Vec<String> {
        if self.children.is_empty() {
            return self.commit_sha.iter().cloned().collect();
        }
        let mut out = Vec::new();
        for child in &self.children {
            for sha in child.collect_commits() {
                if !out.contains(&sha) {
                    out.push(sha);
                }
            }
        }
        out
    }

    pub fn from_causal_links(links: &[CausalLink], group_label: &str) -> Self {
        let children = links
            .iter()
            .map(|l| CausalNode {
                node_id: l.link_id.clone(),
                label: l.link_id.clone(),
                work_unit_id: l.work_unit_ids.first().cloned(),
                commit_sha: Some(l.canonical_commit.clone()),
                dependencies: vec![l.parent_commit.clone()],
                touched_files: Vec::new(),
                children: if l.work_unit_ids.len() > 1 {
                    l.work_unit_ids
                        .iter()
                        .map(|wu| {
                            CausalNode::leaf(
                                wu.clone(),
                                l.canonical_commit.clone(),
                                Vec::new(),
                                Vec::new(),
                            )
                        })
                        .collect()
                } else {
                    Vec::new()
                },
            })
            .collect();
        CausalNode {
            node_id: "ROOT".to_string(),
            label: group_label.to_string(),
            work_unit_id: None,
            commit_sha: None,
            dependencies: Vec::new(),
            touched_files: Vec::new(),
            children,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProbeResult {
    Pass,
    Fail,
    Flaky,
    ProbeInvalid,
    DependencyInvalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProbeAction {
    PruneIsolatedSearch,
    Descend,
    AttributeCandidate,
    DoNotPruneUnknown,
    InteractionProbe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegressionProbe {
    pub probe_id: String,
    pub hypothesis: String,
    pub target_node_ids: Vec<String>,
    pub target_work_units: Vec<String>,
    pub replay_root: String,
    pub result: ProbeResult,
    pub receipt_digest: String,
    pub dependencies_valid: bool,
    pub deterministic: bool,
    pub action: ProbeAction,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RegressionAttributionClass {
    Introduced,
    Contributed,
    CompositionInteraction,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegressionAttribution {
    pub class: RegressionAttributionClass,
    pub work_units: Vec<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegressionReproduction {
    pub test_id: String,
    pub test_digest: String,
    pub command: String,
    pub stability_runs: u32,
    pub is_stable: bool,
    pub good_receipt: String,
    pub bad_receipt: String,
}

/// Tamper-evident RegressionAttributionProof persisted under `.vwl/ledger/regressions/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegressionAttributionProof {
    pub regression_id: String,
    pub reproduction: RegressionReproduction,
    pub known_good_canonical: String,
    pub known_bad_canonical: String,
    pub probes: Vec<RegressionProbe>,
    pub interaction_probes: Vec<RegressionProbe>,
    pub attribution: RegressionAttribution,
    pub search_strategy_version: String,
    pub canonical_git_mutated: bool,
    pub proof_digest: String,
    pub created_at: u64,
}

impl RegressionAttributionProof {
    pub fn compute_digest(&self) -> Result<String> {
        let payload = serde_json::json!({
            "regression_id": &self.regression_id,
            "reproduction": &self.reproduction,
            "known_good_canonical": &self.known_good_canonical,
            "known_bad_canonical": &self.known_bad_canonical,
            "probes": &self.probes,
            "interaction_probes": &self.interaction_probes,
            "attribution": &self.attribution,
            "search_strategy_version": &self.search_strategy_version,
            "canonical_git_mutated": self.canonical_git_mutated,
            "created_at": self.created_at,
        });
        let raw = serde_json::to_string(&payload)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        Ok(format!(
            "sha256:{}",
            hex::encode(Sha256::digest(raw.as_bytes()))
        ))
    }

    pub fn verify_integrity(&self) -> Result<()> {
        if self.canonical_git_mutated {
            return Err(VwlError::VerificationFailed(
                "REGRESSION_SANDBOX_VIOLATION: regression forensic replay mutated canonical Git"
                    .to_string(),
            ));
        }
        let expected = self.compute_digest()?;
        if self.proof_digest != expected {
            return Err(VwlError::VerificationFailed(format!(
                "REGRESSION_PROOF_DIGEST_MISMATCH: expected {}, got {}",
                expected, self.proof_digest
            )));
        }
        for p in self.probes.iter().chain(self.interaction_probes.iter()) {
            if p.receipt_digest.trim().is_empty() {
                return Err(VwlError::VerificationFailed(format!(
                    "PROBE_MISSING_RECEIPT: probe '{}' lacks execution receipt",
                    p.probe_id
                )));
            }
            if p.action == ProbeAction::PruneIsolatedSearch
                && (p.result != ProbeResult::Pass
                    || !p.deterministic
                    || !p.dependencies_valid
                    || p.replay_root.trim().is_empty())
            {
                return Err(VwlError::VerificationFailed(format!(
                    "INVALID_PRUNE_PRECONDITION: probe '{}' pruned without reliable valid PASS",
                    p.probe_id
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ProbeOutcome {
    pub result: ProbeResult,
    pub replay_root: String,
    pub receipt_digest: String,
    pub deterministic: bool,
    pub detail: String,
}

/// Evaluates candidate replay states strictly inside isolated Validator sandboxes.
pub trait ProbeEvaluator {
    fn evaluate_baseline(
        &self,
        commit: &str,
        test: &RegressionTest,
        runs: u32,
    ) -> Result<ProbeOutcome>;

    fn evaluate_subset(
        &self,
        known_good: &str,
        nodes: &[&CausalNode],
        test: &RegressionTest,
        runs: u32,
    ) -> Result<ProbeOutcome>;
}

fn clean_git_cmd(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir);
    for var in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

struct WorktreeGuard {
    repo_root: PathBuf,
    worktree_dir: PathBuf,
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        let _ = clean_git_cmd(&self.repo_root)
            .args([
                "worktree",
                "remove",
                "--force",
                &self.worktree_dir.to_string_lossy(),
            ])
            .output();
        let _ = fs::remove_dir_all(&self.worktree_dir);
    }
}

/// Executes real detached temporary git worktree sandboxes against `known_good` + cherry-picked node commits.
pub struct GitWorktreeProbeEvaluator {
    repo_root: PathBuf,
}

impl GitWorktreeProbeEvaluator {
    pub fn new(repo_root: impl AsRef<Path>) -> Self {
        Self {
            repo_root: repo_root.as_ref().to_path_buf(),
        }
    }

    fn run_test_in_dir(
        dir: &Path,
        replay_root: &str,
        test: &RegressionTest,
        runs: u32,
    ) -> Result<ProbeOutcome> {
        let mut outcomes = Vec::new();
        let mut outputs = Vec::new();
        for _ in 0..runs.max(1) {
            let mut probe = Command::new("sh");
            probe.args(["-c", &test.command]).current_dir(dir);
            crate::git_env::scrub_git_env(&mut probe);
            let out = probe.output()?;
            outcomes.push(out.status.success());
            outputs.push(format!(
                "code={};out={};err={}",
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ));
        }

        let first = outcomes[0];
        let deterministic = outcomes.iter().all(|&b| b == first);
        let result = if !deterministic {
            ProbeResult::Flaky
        } else if first {
            ProbeResult::Pass
        } else {
            ProbeResult::Fail
        };

        let mut hasher = Sha256::new();
        hasher.update(replay_root.as_bytes());
        hasher.update(test.test_digest.as_bytes());
        hasher.update(outputs.join("|").as_bytes());
        let receipt_digest = format!("sha256:{}", hex::encode(hasher.finalize()));

        Ok(ProbeOutcome {
            result,
            replay_root: replay_root.to_string(),
            receipt_digest,
            deterministic,
            detail: outputs.first().cloned().unwrap_or_default(),
        })
    }

    fn sandbox_eval(
        &self,
        base_commit: &str,
        cherry_picks: &[String],
        test: &RegressionTest,
        runs: u32,
    ) -> Result<ProbeOutcome> {
        let seq = SANDBOX_COUNTER.fetch_add(1, Ordering::Relaxed);
        let wt_dir =
            std::env::temp_dir().join(format!("vwl-reg-sandbox-{}-{}", std::process::id(), seq));
        if wt_dir.exists() {
            let _ = fs::remove_dir_all(&wt_dir);
        }
        let add = clean_git_cmd(&self.repo_root)
            .args([
                "worktree",
                "add",
                "--detach",
                &wt_dir.to_string_lossy(),
                base_commit,
            ])
            .output()?;
        if !add.status.success() {
            return Ok(ProbeOutcome {
                result: ProbeResult::ProbeInvalid,
                replay_root: String::new(),
                receipt_digest: format!(
                    "sha256:{}",
                    hex::encode(Sha256::digest(base_commit.as_bytes()))
                ),
                deterministic: false,
                detail: format!(
                    "worktree setup failed: {}",
                    String::from_utf8_lossy(&add.stderr).trim()
                ),
            });
        }
        let _guard = WorktreeGuard {
            repo_root: self.repo_root.clone(),
            worktree_dir: wt_dir.clone(),
        };

        for sha in cherry_picks {
            let cp = clean_git_cmd(&wt_dir)
                .args(["cherry-pick", "--no-commit", sha])
                .output()?;
            if !cp.status.success() {
                return Ok(ProbeOutcome {
                    result: ProbeResult::DependencyInvalid,
                    replay_root: String::new(),
                    receipt_digest: format!(
                        "sha256:{}",
                        hex::encode(Sha256::digest(sha.as_bytes()))
                    ),
                    deterministic: false,
                    detail: format!(
                        "cherry-pick conflict/missing dependency for '{}': {}",
                        sha,
                        String::from_utf8_lossy(&cp.stderr).trim()
                    ),
                });
            }
        }

        let tree_out = clean_git_cmd(&wt_dir).args(["write-tree"]).output()?;
        let replay_root = String::from_utf8_lossy(&tree_out.stdout).trim().to_string();
        Self::run_test_in_dir(&wt_dir, &replay_root, test, runs)
    }
}

impl ProbeEvaluator for GitWorktreeProbeEvaluator {
    fn evaluate_baseline(
        &self,
        commit: &str,
        test: &RegressionTest,
        runs: u32,
    ) -> Result<ProbeOutcome> {
        self.sandbox_eval(commit, &[], test, runs)
    }

    fn evaluate_subset(
        &self,
        known_good: &str,
        nodes: &[&CausalNode],
        test: &RegressionTest,
        runs: u32,
    ) -> Result<ProbeOutcome> {
        let mut commits = Vec::new();
        for node in nodes {
            for sha in node.collect_commits() {
                if !commits.contains(&sha) {
                    commits.push(sha);
                }
            }
        }
        if commits.is_empty() {
            return Ok(ProbeOutcome {
                result: ProbeResult::ProbeInvalid,
                replay_root: String::new(),
                receipt_digest: format!(
                    "sha256:{}",
                    hex::encode(Sha256::digest(known_good.as_bytes()))
                ),
                deterministic: false,
                detail: "no commit SHAs associated with subtree".to_string(),
            });
        }
        self.sandbox_eval(known_good, &commits, test, runs)
    }
}

#[derive(Debug, Clone)]
pub struct RegressionSearchConfig {
    pub max_interaction_probes: usize,
    pub stability_runs: u32,
    pub now: u64,
}

impl Default for RegressionSearchConfig {
    fn default() -> Self {
        Self {
            max_interaction_probes: 16,
            stability_runs: 2,
            now: 0,
        }
    }
}

/// Persistent `.vwl/ledger/regressions/` store.
pub struct RegressionStore {
    dir: PathBuf,
}

impl RegressionStore {
    pub fn new(repo_root: &Path) -> Self {
        Self {
            dir: repo_root.join(".vwl").join("ledger").join("regressions"),
        }
    }

    pub fn save(&self, proof: &RegressionAttributionProof) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        let yaml = serde_yaml::to_string(proof)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        fs::write(self.dir.join(format!("{}.yaml", proof.regression_id)), yaml)?;
        Ok(())
    }

    pub fn load(&self, regression_id: &str) -> Result<Option<RegressionAttributionProof>> {
        let p = self.dir.join(format!("{}.yaml", regression_id));
        if !p.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(p)?;
        let proof: RegressionAttributionProof =
            serde_yaml::from_str(&raw).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        Ok(Some(proof))
    }

    pub fn list(&self) -> Result<Vec<RegressionAttributionProof>> {
        let mut items = Vec::new();
        if self.dir.exists() {
            for entry in fs::read_dir(&self.dir)? {
                let p = entry?.path();
                if p.extension().and_then(|e| e.to_str()) == Some("yaml") {
                    let raw = fs::read_to_string(p)?;
                    let proof: RegressionAttributionProof = serde_yaml::from_str(&raw)
                        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                    items.push(proof);
                }
            }
        }
        items.sort_by(|a, b| a.regression_id.cmp(&b.regression_id));
        Ok(items)
    }
}

pub struct RegressionValidator;

impl RegressionValidator {
    #[allow(clippy::too_many_arguments)]
    pub fn analyze(
        repo_root: &Path,
        regression_id: impl Into<String>,
        known_good: impl Into<String>,
        known_bad: impl Into<String>,
        tree: &CausalNode,
        test: &RegressionTest,
        evaluator: &dyn ProbeEvaluator,
        config: &RegressionSearchConfig,
    ) -> Result<RegressionAttributionProof> {
        let regression_id = regression_id.into();
        let known_good = known_good.into();
        let known_bad = known_bad.into();
        let runs = config.stability_runs.max(test.stability_runs).max(1);

        let good_out = evaluator.evaluate_baseline(&known_good, test, runs)?;
        let bad_out = evaluator.evaluate_baseline(&known_bad, test, runs)?;
        let is_stable = good_out.result == ProbeResult::Pass
            && good_out.deterministic
            && bad_out.result == ProbeResult::Fail
            && bad_out.deterministic;

        let reproduction = RegressionReproduction {
            test_id: test.test_id.clone(),
            test_digest: test.test_digest.clone(),
            command: test.command.clone(),
            stability_runs: runs,
            is_stable,
            good_receipt: good_out.receipt_digest,
            bad_receipt: bad_out.receipt_digest,
        };

        let mut probes = Vec::new();
        let mut interaction_probes = Vec::new();
        let mut attributed_leaves: Vec<String> = Vec::new();
        let mut passed_top_subtrees: Vec<&CausalNode> = Vec::new();
        let mut saw_unreliable_probe = false;

        if is_stable {
            Self::search_node(
                &known_good,
                tree,
                test,
                evaluator,
                runs,
                true,
                &mut probes,
                &mut attributed_leaves,
                &mut passed_top_subtrees,
                &mut saw_unreliable_probe,
            )?;
        }

        let attribution = if !is_stable {
            RegressionAttribution {
                class: RegressionAttributionClass::Unknown,
                work_units: Vec::new(),
                detail: "RegressionTest baseline (known_good PASS / known_bad FAIL) failed stability preconditions"
                    .to_string(),
            }
        } else if !attributed_leaves.is_empty() {
            let class = if attributed_leaves.len() == 1 {
                RegressionAttributionClass::Introduced
            } else {
                RegressionAttributionClass::Contributed
            };
            RegressionAttribution {
                class,
                work_units: attributed_leaves,
                detail: "Isolated causal-tree descent localized failing leaf WorkUnit(s)"
                    .to_string(),
            }
        } else if saw_unreliable_probe {
            RegressionAttribution {
                class: RegressionAttributionClass::Unknown,
                work_units: Vec::new(),
                detail:
                    "PROBE_INVALID/FLAKY/DEPENDENCY_INVALID blocked pruning; attribution unresolved"
                        .to_string(),
            }
        } else if passed_top_subtrees.len() >= 2 {
            // Section 248: all isolated subtrees passed -> dependency-prioritized bounded interaction search
            Self::search_interactions(
                &known_good,
                &passed_top_subtrees,
                test,
                evaluator,
                runs,
                config.max_interaction_probes,
                &mut interaction_probes,
            )?
        } else {
            RegressionAttribution {
                class: RegressionAttributionClass::Unknown,
                work_units: Vec::new(),
                detail: "No causal subtree isolated within regression window".to_string(),
            }
        };

        let mut proof = RegressionAttributionProof {
            regression_id,
            reproduction,
            known_good_canonical: known_good,
            known_bad_canonical: known_bad,
            probes,
            interaction_probes,
            attribution,
            search_strategy_version: SEARCH_STRATEGY_VERSION.to_string(),
            canonical_git_mutated: false,
            proof_digest: String::new(),
            created_at: config.now,
        };
        proof.proof_digest = proof.compute_digest()?;
        proof.verify_integrity()?;
        RegressionStore::new(repo_root).save(&proof)?;
        Ok(proof)
    }

    #[allow(clippy::too_many_arguments)]
    fn search_node<'a>(
        known_good: &str,
        parent: &'a CausalNode,
        test: &RegressionTest,
        evaluator: &dyn ProbeEvaluator,
        runs: u32,
        is_top_level: bool,
        probes: &mut Vec<RegressionProbe>,
        attributed_leaves: &mut Vec<String>,
        passed_top_subtrees: &mut Vec<&'a CausalNode>,
        saw_unreliable_probe: &mut bool,
    ) -> Result<()> {
        for child in &parent.children {
            let outcome = evaluator.evaluate_subset(known_good, &[child], test, runs)?;
            let deps_valid = outcome.result != ProbeResult::DependencyInvalid;
            let prune_preconditions = outcome.result == ProbeResult::Pass
                && outcome.deterministic
                && deps_valid
                && !outcome.replay_root.trim().is_empty();

            let action = if prune_preconditions {
                ProbeAction::PruneIsolatedSearch
            } else if outcome.result == ProbeResult::Fail && outcome.deterministic {
                if child.children.is_empty() {
                    ProbeAction::AttributeCandidate
                } else {
                    ProbeAction::Descend
                }
            } else {
                ProbeAction::DoNotPruneUnknown
            };

            let wus = child.collect_leaf_work_units();
            probes.push(RegressionProbe {
                probe_id: format!("P-{}", probes.len() + 1),
                hypothesis: child.label.clone(),
                target_node_ids: vec![child.node_id.clone()],
                target_work_units: wus.clone(),
                replay_root: outcome.replay_root,
                result: outcome.result,
                receipt_digest: outcome.receipt_digest,
                dependencies_valid: deps_valid,
                deterministic: outcome.deterministic,
                action,
                detail: outcome.detail,
            });

            match action {
                ProbeAction::PruneIsolatedSearch => {
                    if is_top_level {
                        passed_top_subtrees.push(child);
                    }
                }
                ProbeAction::AttributeCandidate => {
                    for wu in wus {
                        if !attributed_leaves.contains(&wu) {
                            attributed_leaves.push(wu);
                        }
                    }
                }
                ProbeAction::Descend => {
                    Self::search_node(
                        known_good,
                        child,
                        test,
                        evaluator,
                        runs,
                        false,
                        probes,
                        attributed_leaves,
                        passed_top_subtrees,
                        saw_unreliable_probe,
                    )?;
                }
                ProbeAction::DoNotPruneUnknown | ProbeAction::InteractionProbe => {
                    *saw_unreliable_probe = true;
                }
            }
        }
        Ok(())
    }

    fn interaction_priority_score(a: &CausalNode, b: &CausalNode) -> usize {
        let mut score = 0usize;
        let a_ids: HashSet<String> = a
            .collect_leaf_work_units()
            .into_iter()
            .chain(std::iter::once(a.node_id.clone()))
            .collect();
        let b_ids: HashSet<String> = b
            .collect_leaf_work_units()
            .into_iter()
            .chain(std::iter::once(b.node_id.clone()))
            .collect();
        if a.dependencies.iter().any(|d| b_ids.contains(d))
            || b.dependencies.iter().any(|d| a_ids.contains(d))
        {
            score += 10;
        }
        let a_files: BTreeSet<&str> = a.touched_files.iter().map(String::as_str).collect();
        let b_files: BTreeSet<&str> = b.touched_files.iter().map(String::as_str).collect();
        score += a_files.intersection(&b_files).count() * 5;
        score
    }

    fn search_interactions(
        known_good: &str,
        passed: &[&CausalNode],
        test: &RegressionTest,
        evaluator: &dyn ProbeEvaluator,
        runs: u32,
        max_probes: usize,
        interaction_probes: &mut Vec<RegressionProbe>,
    ) -> Result<RegressionAttribution> {
        let mut pairs: Vec<(usize, usize, usize)> = Vec::new();
        for i in 0..passed.len() {
            for j in (i + 1)..passed.len() {
                let score = Self::interaction_priority_score(passed[i], passed[j]);
                pairs.push((score, i, j));
            }
        }
        // Higher evidence priority first, stable index order tiebreak
        pairs.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));

        for (_, i, j) in pairs.into_iter().take(max_probes) {
            let a = passed[i];
            let b = passed[j];
            let outcome = evaluator.evaluate_subset(known_good, &[a, b], test, runs)?;
            let mut wus = a.collect_leaf_work_units();
            for wu in b.collect_leaf_work_units() {
                if !wus.contains(&wu) {
                    wus.push(wu);
                }
            }
            interaction_probes.push(RegressionProbe {
                probe_id: format!("IP-{}", interaction_probes.len() + 1),
                hypothesis: format!("{}+{}", a.label, b.label),
                target_node_ids: vec![a.node_id.clone(), b.node_id.clone()],
                target_work_units: wus.clone(),
                replay_root: outcome.replay_root,
                result: outcome.result,
                receipt_digest: outcome.receipt_digest,
                dependencies_valid: outcome.result != ProbeResult::DependencyInvalid,
                deterministic: outcome.deterministic,
                action: ProbeAction::InteractionProbe,
                detail: outcome.detail,
            });
            if outcome.result == ProbeResult::Fail && outcome.deterministic {
                return Ok(RegressionAttribution {
                    class: RegressionAttributionClass::CompositionInteraction,
                    work_units: wus,
                    detail: format!(
                        "Isolated subtrees passed individually; interaction '{}+{}' failed",
                        a.label, b.label
                    ),
                });
            }
        }

        Ok(RegressionAttribution {
            class: RegressionAttributionClass::Unknown,
            work_units: Vec::new(),
            detail: "COMPOSITION_INTERACTION_UNRESOLVED within search budget".to_string(),
        })
    }
}
