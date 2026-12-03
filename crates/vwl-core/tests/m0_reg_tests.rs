use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::regression::{
    CausalNode, GitWorktreeProbeEvaluator, ProbeAction, ProbeEvaluator, ProbeOutcome, ProbeResult,
    RegressionAttributionClass, RegressionSearchConfig, RegressionStore, RegressionTest,
    RegressionValidator,
};

fn git_cmd(dir: &Path, args: &[&str]) -> String {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(dir);
    for var in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
    ] {
        cmd.env_remove(var);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit_file(dir: &Path, file: &str, content: &str, msg: &str) -> String {
    let path = dir.join(file);
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(path, content).unwrap();
    git_cmd(dir, &["add", "."]);
    git_cmd(dir, &["commit", "-m", msg]);
    git_cmd(dir, &["rev-parse", "HEAD"])
}

#[test]
fn test_hierarchical_pruning_leaf_attribution_and_sandbox_isolation_in_real_git() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    git_cmd(dir, &["init", "-b", "main"]);
    git_cmd(dir, &["config", "user.email", "reg@vwl.local"]);
    git_cmd(dir, &["config", "user.name", "VWL Reg"]);

    // Known-good baseline C100: both mod_a and mod_b return OK
    let _c100 = commit_file(
        dir,
        "check.sh",
        "#!/bin/sh\ngrep -q 'ok_a=1' a.txt && grep -q 'ok_b=1' b.txt\n",
        "c100 init test",
    );
    fs::write(dir.join("a.txt"), "ok_a=1\n").unwrap();
    let _c100_good = commit_file(dir, "b.txt", "ok_b=1\n", "c100 good baseline");
    let known_good = git_cmd(dir, &["rev-parse", "HEAD"]);
    git_cmd(dir, &["branch", "agent-main", &known_good]);

    // Build real linear commits: A1, A2 (unrelated good changes), B1 (good refactor), B2 (breaks b.txt!)
    let sha_a1 = commit_file(dir, "a1.txt", "feature_a1=1\n", "WU-A1");
    let sha_a2 = commit_file(dir, "a2.txt", "feature_a2=1\n", "WU-A2");
    let sha_b1 = commit_file(dir, "b1.txt", "helper_b1=1\n", "WU-B1");
    let sha_b2 = commit_file(dir, "b.txt", "ok_b=0\n", "WU-B2 regression");
    git_cmd(dir, &["branch", "-f", "agent-main", "HEAD"]);
    let known_bad = git_cmd(dir, &["rev-parse", "agent-main"]);

    let tree = CausalNode {
        node_id: "CP-101".to_string(),
        label: "Composition CP-101".to_string(),
        work_unit_id: None,
        commit_sha: None,
        dependencies: vec![],
        touched_files: vec![],
        children: vec![
            CausalNode {
                node_id: "SUB-A".to_string(),
                label: "subtree_A".to_string(),
                work_unit_id: None,
                commit_sha: None,
                dependencies: vec![],
                touched_files: vec!["a1.txt".into(), "a2.txt".into()],
                children: vec![
                    CausalNode::leaf("WU-A1", &sha_a1, vec![], vec!["a1.txt".into()]),
                    CausalNode::leaf("WU-A2", &sha_a2, vec![], vec!["a2.txt".into()]),
                ],
            },
            CausalNode {
                node_id: "SUB-B".to_string(),
                label: "subtree_B".to_string(),
                work_unit_id: None,
                commit_sha: None,
                dependencies: vec![],
                touched_files: vec!["b1.txt".into(), "b.txt".into()],
                children: vec![
                    CausalNode::leaf("WU-B1", &sha_b1, vec![], vec!["b1.txt".into()]),
                    CausalNode::leaf("WU-B2", &sha_b2, vec![], vec!["b.txt".into()]),
                ],
            },
        ],
    };

    let test = RegressionTest::new("REG-1", "sh check.sh", 2);
    let evaluator = GitWorktreeProbeEvaluator::new(dir);
    let proof = RegressionValidator::analyze(
        dir,
        "R-91",
        &known_good,
        &known_bad,
        &tree,
        &test,
        &evaluator,
        &RegressionSearchConfig {
            max_interaction_probes: 8,
            stability_runs: 2,
            now: 1_735_400_000,
        },
    )
    .unwrap();

    // Subtree A passed in isolation -> pruned cleanly (never probed A1 or A2!)
    assert!(proof
        .probes
        .iter()
        .any(|p| p.hypothesis == "subtree_A" && p.action == ProbeAction::PruneIsolatedSearch));
    assert!(!proof
        .probes
        .iter()
        .any(|p| p.hypothesis == "WU-A1" || p.hypothesis == "WU-A2"));

    // Subtree B failed -> descended to WU-B1 (PASS) and WU-B2 (FAIL -> attributed Introduced)
    assert!(proof
        .probes
        .iter()
        .any(|p| p.hypothesis == "subtree_B" && p.action == ProbeAction::Descend));
    assert_eq!(
        proof.attribution.class,
        RegressionAttributionClass::Introduced
    );
    assert_eq!(proof.attribution.work_units, vec!["WU-B2".to_string()]);
    assert!(!proof.canonical_git_mutated);
    assert_eq!(git_cmd(dir, &["rev-parse", "agent-main"]), known_bad);
    // Sandbox isolation invariant: zero temporary worktrees left registered after analyze
    let wt_list = git_cmd(dir, &["worktree", "list", "--porcelain"]);
    assert_eq!(
        wt_list
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count(),
        1
    );
    proof.verify_integrity().unwrap();

    // Persisted under .vwl/ledger/regressions/
    let store = RegressionStore::new(dir);
    let loaded = store.load("R-91").unwrap().unwrap();
    assert_eq!(loaded, proof);
}

struct ScriptedProbeEvaluator {
    failing_sets: Vec<HashSet<String>>,
    flaky_nodes: HashSet<String>,
    broken_dep_nodes: HashSet<String>,
    node_files: HashMap<String, Vec<String>>,
}

impl ProbeEvaluator for ScriptedProbeEvaluator {
    fn evaluate_baseline(
        &self,
        commit: &str,
        test: &RegressionTest,
        _runs: u32,
    ) -> vwl_core::Result<ProbeOutcome> {
        let is_bad = commit.contains("BAD");
        Ok(ProbeOutcome {
            result: if is_bad {
                ProbeResult::Fail
            } else {
                ProbeResult::Pass
            },
            replay_root: format!("tree:{}:{}", commit, test.test_id),
            receipt_digest: format!("rcpt:{}:{}", commit, is_bad),
            deterministic: true,
            detail: "baseline".to_string(),
        })
    }

    fn evaluate_subset(
        &self,
        known_good: &str,
        nodes: &[&CausalNode],
        _test: &RegressionTest,
        _runs: u32,
    ) -> vwl_core::Result<ProbeOutcome> {
        let ids: HashSet<String> = nodes
            .iter()
            .flat_map(|n| n.collect_leaf_work_units())
            .collect();
        for id in &ids {
            if self.flaky_nodes.contains(id) {
                return Ok(ProbeOutcome {
                    result: ProbeResult::Flaky,
                    replay_root: format!("tree:{}:{:?}", known_good, ids),
                    receipt_digest: format!("rcpt-flaky-{}", id),
                    deterministic: false,
                    detail: "non-deterministic test across runs".to_string(),
                });
            }
            if self.broken_dep_nodes.contains(id) {
                return Ok(ProbeOutcome {
                    result: ProbeResult::DependencyInvalid,
                    replay_root: String::new(),
                    receipt_digest: format!("rcpt-dep-{}", id),
                    deterministic: false,
                    detail: "missing upstream schema dependency".to_string(),
                });
            }
        }
        let fails = self.failing_sets.iter().any(|fs| fs.is_subset(&ids));
        Ok(ProbeOutcome {
            result: if fails {
                ProbeResult::Fail
            } else {
                ProbeResult::Pass
            },
            replay_root: format!("tree:{}:{:?}", known_good, ids),
            receipt_digest: format!("rcpt-{:?}-{}", ids, fails),
            deterministic: true,
            detail: if fails {
                "interaction failure".to_string()
            } else {
                format!(
                    "passed ({} files)",
                    nodes
                        .iter()
                        .map(|n| self
                            .node_files
                            .get(&n.node_id)
                            .map(|v| v.len())
                            .unwrap_or(0))
                        .sum::<usize>()
                )
            },
        })
    }
}

#[test]
fn test_composition_interaction_detection_and_flaky_never_pruned() {
    let temp = tempdir().unwrap();
    let dir = temp.path();

    // Case 1: Z1 and Z2 come FIRST in tree order, yet A+B (last!) have dep edge + shared files -> priority finds A+B in probe #1!
    let tree_prioritized = CausalNode {
        node_id: "ROOT".to_string(),
        label: "CP-INTERACT".to_string(),
        work_unit_id: None,
        commit_sha: None,
        dependencies: vec![],
        touched_files: vec![],
        children: vec![
            CausalNode::leaf("WU-Z1", "sha-z1", vec![], vec!["docs1.md".into()]),
            CausalNode::leaf("WU-Z2", "sha-z2", vec![], vec!["docs2.md".into()]),
            CausalNode::leaf(
                "WU-A",
                "sha-a",
                vec![],
                vec!["shared1.rs".into(), "shared2.rs".into()],
            ),
            CausalNode::leaf(
                "WU-B",
                "sha-b",
                vec!["WU-A".into()],
                vec!["shared1.rs".into(), "shared2.rs".into()],
            ),
        ],
    };

    let eval_interact = ScriptedProbeEvaluator {
        failing_sets: vec![["WU-A".to_string(), "WU-B".to_string()]
            .into_iter()
            .collect()],
        flaky_nodes: HashSet::new(),
        broken_dep_nodes: HashSet::new(),
        node_files: HashMap::new(),
    };
    let test = RegressionTest::new("REG-INTERACT", "cargo test", 2);
    let proof_int = RegressionValidator::analyze(
        dir,
        "R-INT",
        "GOOD-100",
        "BAD-101",
        &tree_prioritized,
        &test,
        &eval_interact,
        &RegressionSearchConfig {
            max_interaction_probes: 1,
            stability_runs: 2,
            now: 1_735_400_100,
        },
    )
    .unwrap();
    assert_eq!(
        proof_int.attribution.class,
        RegressionAttributionClass::CompositionInteraction
    );
    // Strict budget=1 succeeds ONLY because interaction_priority_score ranks (WU-A, WU-B) first!
    assert_eq!(proof_int.interaction_probes.len(), 1);
    assert_eq!(
        proof_int.attribution.work_units,
        vec!["WU-A".to_string(), "WU-B".to_string()]
    );
    proof_int.verify_integrity().unwrap();

    // Case 1b: Two pairs tied at 1 dependency (Z1->A: score=10) vs 1 dep + 2 shared files vs 2 shared files without dep:
    // Also verify shared-file-only scoring beats zero-score unrelated pair within budget=1
    let tree_files_only = CausalNode {
        node_id: "ROOT-F".to_string(),
        label: "CP-FILES".to_string(),
        work_unit_id: None,
        commit_sha: None,
        dependencies: vec![],
        touched_files: vec![],
        children: vec![
            CausalNode::leaf("WU-U1", "u1", vec![], vec!["other1.rs".into()]),
            CausalNode::leaf("WU-U2", "u2", vec![], vec!["other2.rs".into()]),
            CausalNode::leaf(
                "WU-F1",
                "f1",
                vec![],
                vec!["mod.rs".into(), "api.rs".into()],
            ),
            CausalNode::leaf(
                "WU-F2",
                "f2",
                vec![],
                vec!["mod.rs".into(), "api.rs".into()],
            ),
        ],
    };
    let eval_files = ScriptedProbeEvaluator {
        failing_sets: vec![["WU-F1".to_string(), "WU-F2".to_string()]
            .into_iter()
            .collect()],
        flaky_nodes: HashSet::new(),
        broken_dep_nodes: HashSet::new(),
        node_files: HashMap::new(),
    };
    let proof_files = RegressionValidator::analyze(
        dir,
        "R-INT-FILES",
        "GOOD-100",
        "BAD-101",
        &tree_files_only,
        &test,
        &eval_files,
        &RegressionSearchConfig {
            max_interaction_probes: 1,
            stability_runs: 2,
            now: 1_735_400_101,
        },
    )
    .unwrap();
    assert_eq!(
        proof_files.attribution.class,
        RegressionAttributionClass::CompositionInteraction
    );

    let tree = tree_prioritized;

    // Case 2: Flaky / DependencyInvalid probe MUST NEVER emit PruneIsolatedSearch and must result in Unknown
    let eval_flaky = ScriptedProbeEvaluator {
        failing_sets: vec![],
        flaky_nodes: ["WU-A".to_string()].into_iter().collect(),
        broken_dep_nodes: ["WU-B".to_string()].into_iter().collect(),
        node_files: HashMap::new(),
    };
    let proof_flaky = RegressionValidator::analyze(
        dir,
        "R-FLAKY",
        "GOOD-100",
        "BAD-101",
        &tree,
        &test,
        &eval_flaky,
        &RegressionSearchConfig::default(),
    )
    .unwrap();
    assert_eq!(
        proof_flaky.attribution.class,
        RegressionAttributionClass::Unknown
    );
    assert!(!proof_flaky
        .probes
        .iter()
        .any(|p| (p.hypothesis == "WU-A" || p.hypothesis == "WU-B")
            && p.action == ProbeAction::PruneIsolatedSearch));
    proof_flaky.verify_integrity().unwrap();
}

#[test]
fn test_regression_edge_cases_integrity_conflicts_and_flaky_shell() {
    let temp = tempdir().unwrap();
    let dir = temp.path();
    git_cmd(dir, &["init", "-b", "main"]);
    git_cmd(dir, &["config", "user.email", "reg2@vwl.local"]);
    git_cmd(dir, &["config", "user.name", "VWL Reg2"]);

    let good = commit_file(dir, "val.txt", "good\n", "base");
    let modify1 = commit_file(dir, "val.txt", "v2\n", "mod1");
    let modify2 = commit_file(dir, "val.txt", "v3-conflict\n", "mod2");

    // 1. Applying modify2 alone directly onto `good` causes a cherry-pick conflict -> DependencyInvalid
    let eval = GitWorktreeProbeEvaluator::new(dir);
    let node_conflict = CausalNode::leaf(
        "WU-CONF",
        &modify2,
        vec![modify1.clone()],
        vec!["val.txt".into()],
    );
    let test = RegressionTest::new("REG-EDGE", "grep -q '^good$' val.txt", 2);
    let conflict_out = eval
        .evaluate_subset(&good, &[&node_conflict], &test, 2)
        .unwrap();
    assert_eq!(conflict_out.result, ProbeResult::DependencyInvalid);

    // Non-existent base commit returns ProbeInvalid; empty commits returns ProbeInvalid
    let bad_base = eval
        .evaluate_baseline("deadbeefdeadbeef", &test, 1)
        .unwrap();
    assert_eq!(bad_base.result, ProbeResult::ProbeInvalid);
    let empty_node = CausalNode {
        node_id: "EMPTY".into(),
        label: "EMPTY".into(),
        work_unit_id: None,
        commit_sha: None,
        dependencies: vec![],
        touched_files: vec![],
        children: vec![],
    };
    let empty_out = eval
        .evaluate_subset(&good, &[&empty_node], &test, 1)
        .unwrap();
    assert_eq!(empty_out.result, ProbeResult::ProbeInvalid);

    // Flaky shell test toggles across runs -> ProbeResult::Flaky
    let toggle_path = dir.join("toggle.flag");
    let _ = fs::remove_file(&toggle_path);
    let flaky_cmd = format!(
        "if [ -f {} ]; then exit 1; else touch {}; exit 0; fi",
        toggle_path.display(),
        toggle_path.display()
    );
    let flaky_test = RegressionTest::new("REG-FLAKY-SH", flaky_cmd, 2);
    let flaky_out = eval.evaluate_baseline(&good, &flaky_test, 2).unwrap();
    assert_eq!(flaky_out.result, ProbeResult::Flaky);
    assert!(!flaky_out.deterministic);

    // 2. Contributed attribution + Budget exhaustion + Integrity checks
    let tree = CausalNode::from_causal_links(
        &[
            vwl_core::CausalLink {
                link_id: "L1".into(),
                canonical_line: "agent-main".into(),
                parent_commit: good.clone(),
                canonical_commit: modify1.clone(),
                work_unit_ids: vec!["WU-X".into()],
                composition_proof_id: "CP-1".into(),
                published_at: 1,
            },
            vwl_core::CausalLink {
                link_id: "L2".into(),
                canonical_line: "agent-main".into(),
                parent_commit: modify1,
                canonical_commit: modify2,
                work_unit_ids: vec!["WU-Y".into(), "WU-Z".into()],
                composition_proof_id: "CP-2".into(),
                published_at: 2,
            },
        ],
        "CanonicalTree",
    );
    assert_eq!(tree.collect_leaf_work_units().len(), 3);
    assert!(tree.children[0].children.is_empty());
    assert_eq!(tree.children[1].children.len(), 2);

    // Two independent failing subtrees -> Contributed
    let contrib_eval = ScriptedProbeEvaluator {
        failing_sets: vec![
            ["WU-X".to_string()].into_iter().collect(),
            ["WU-Y".to_string()].into_iter().collect(),
        ],
        flaky_nodes: HashSet::new(),
        broken_dep_nodes: HashSet::new(),
        node_files: HashMap::new(),
    };
    let contrib_proof = RegressionValidator::analyze(
        dir,
        "R-CONTRIB",
        "GOOD",
        "BAD",
        &tree,
        &test,
        &contrib_eval,
        &RegressionSearchConfig::default(),
    )
    .unwrap();
    assert_eq!(
        contrib_proof.attribution.class,
        RegressionAttributionClass::Contributed
    );
    assert_eq!(contrib_proof.attribution.work_units, vec!["WU-X", "WU-Y"]);

    // Interaction budget = 0 forces honest Unknown
    let budget_eval = ScriptedProbeEvaluator {
        failing_sets: vec![["WU-X".to_string(), "WU-Y".to_string()]
            .into_iter()
            .collect()],
        flaky_nodes: HashSet::new(),
        broken_dep_nodes: HashSet::new(),
        node_files: HashMap::new(),
    };
    let budget_proof = RegressionValidator::analyze(
        dir,
        "R-BUDGET",
        "GOOD",
        "BAD",
        &tree,
        &test,
        &budget_eval,
        &RegressionSearchConfig {
            max_interaction_probes: 0,
            stability_runs: 2,
            now: 42,
        },
    )
    .unwrap();
    assert_eq!(
        budget_proof.attribution.class,
        RegressionAttributionClass::Unknown
    );
    assert_eq!(RegressionStore::new(dir).list().unwrap().len(), 2);

    // Tamper proof checks
    let mut bad_git = contrib_proof.clone();
    bad_git.canonical_git_mutated = true;
    assert!(bad_git.verify_integrity().is_err());

    let mut bad_digest = contrib_proof.clone();
    bad_digest.known_good_canonical = "tampered".into();
    assert!(bad_digest.verify_integrity().is_err());

    let mut empty_rcpt = contrib_proof.clone();
    empty_rcpt.probes[0].receipt_digest = String::new();
    empty_rcpt.proof_digest = empty_rcpt.compute_digest().unwrap();
    assert!(empty_rcpt.verify_integrity().is_err());

    let mut bad_prune = contrib_proof.clone();
    bad_prune.probes[0].action = ProbeAction::PruneIsolatedSearch;
    bad_prune.probes[0].result = ProbeResult::Fail;
    bad_prune.proof_digest = bad_prune.compute_digest().unwrap();
    assert!(bad_prune.verify_integrity().is_err());

    let mut non_det_prune = contrib_proof.clone();
    non_det_prune.probes[0].action = ProbeAction::PruneIsolatedSearch;
    non_det_prune.probes[0].result = ProbeResult::Pass;
    non_det_prune.probes[0].deterministic = false;
    non_det_prune.proof_digest = non_det_prune.compute_digest().unwrap();
    assert!(non_det_prune.verify_integrity().is_err());

    let mut bad_dep_prune = contrib_proof.clone();
    bad_dep_prune.probes[0].action = ProbeAction::PruneIsolatedSearch;
    bad_dep_prune.probes[0].result = ProbeResult::Pass;
    bad_dep_prune.probes[0].deterministic = true;
    bad_dep_prune.probes[0].dependencies_valid = false;
    bad_dep_prune.proof_digest = bad_dep_prune.compute_digest().unwrap();
    assert!(bad_dep_prune.verify_integrity().is_err());

    let mut empty_root_prune = contrib_proof;
    empty_root_prune.probes[0].action = ProbeAction::PruneIsolatedSearch;
    empty_root_prune.probes[0].result = ProbeResult::Pass;
    empty_root_prune.probes[0].deterministic = true;
    empty_root_prune.probes[0].dependencies_valid = true;
    empty_root_prune.probes[0].replay_root = " ".to_string();
    empty_root_prune.proof_digest = empty_root_prune.compute_digest().unwrap();
    assert!(empty_root_prune.verify_integrity().is_err());

    // Unstable known_bad (returns PASS) -> Unknown
    let unstable = RegressionValidator::analyze(
        dir,
        "R-UNSTABLE",
        "GOOD",
        "GOOD",
        &tree,
        &test,
        &budget_eval,
        &RegressionSearchConfig::default(),
    )
    .unwrap();
    assert!(!unstable.reproduction.is_stable);
    assert_eq!(
        unstable.attribution.class,
        RegressionAttributionClass::Unknown
    );
}
