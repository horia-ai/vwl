use std::fs;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::{
    CanonicalAdvanceOutcome, Canonicalizer, CanonicalizerStore, ClaimLeaseRequest, ClaimLeaseStore,
    CompositionVerdict, DecisionOutcome, GitPublicationPolicy, Mode, PromotionMode,
    PublicationProfile, SlotKind,
};

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git cmd");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn setup_repo_with_c100() -> (tempfile::TempDir, String) {
    let temp = tempdir().unwrap();
    git(temp.path(), &["init", "-b", "main"]);
    git(temp.path(), &["config", "user.email", "t@vwl.local"]);
    git(temp.path(), &["config", "user.name", "VWL"]);
    fs::write(temp.path().join("README.md"), "base C100\n").unwrap();
    git(temp.path(), &["add", "README.md"]);
    git(temp.path(), &["commit", "-m", "C100"]);
    let c100 = git(temp.path(), &["rev-parse", "HEAD"]);
    git(temp.path(), &["branch", "agent-main", &c100]);
    (temp, c100)
}

#[test]
fn test_canonicalizer_linear_cas_stale_parent_pr_block_branch_and_promote() {
    let (temp, c100) = setup_repo_with_c100();
    let policy = GitPublicationPolicy::default();
    assert_eq!(policy.base_line, "main");
    assert_eq!(policy.canonical_line, "agent-main");
    assert_eq!(policy.publication_profile, PublicationProfile::VwlNative);
    assert_eq!(policy.promotion_mode, PromotionMode::Human);

    // 1. VWL_NATIVE forbids Developer/Validator PR creation & canonical push
    assert!(Canonicalizer::check_pr_creation_allowed(&policy, Mode::Developer).is_err());
    assert!(Canonicalizer::check_pr_creation_allowed(&policy, Mode::Validator).is_err());

    // 2. Two parallel WUs starting at C100: C-A and C-B
    git(temp.path(), &["checkout", "-b", "wu-a", &c100]);
    fs::write(temp.path().join("a.txt"), "feature A\n").unwrap();
    git(temp.path(), &["add", "a.txt"]);
    git(temp.path(), &["commit", "-m", "C101-A"]);
    let c101_a = git(temp.path(), &["rev-parse", "HEAD"]);

    git(temp.path(), &["checkout", "-b", "wu-b", &c100]);
    fs::write(temp.path().join("b.txt"), "feature B\n").unwrap();
    git(temp.path(), &["add", "b.txt"]);
    git(temp.path(), &["commit", "-m", "CB-stale"]);
    let cb_stale = git(temp.path(), &["rev-parse", "HEAD"]);

    let store = CanonicalizerStore::new(temp.path());

    // First advances agent-main: C100 -> C101_A cleanly
    let adv_1 = Canonicalizer::advance_canonical_line(
        temp.path(),
        &store,
        &policy,
        &c100,
        &c101_a,
        vec!["WU-A".to_string()],
        "COMP-1",
        DecisionOutcome::Confirmed,
        CompositionVerdict::Passed,
        1_700_000_010,
    )
    .expect("first advance succeeds");
    assert_eq!(adv_1.outcome, CanonicalAdvanceOutcome::Advanced);
    assert_eq!(adv_1.canonical_commit, c101_a);
    assert_eq!(
        git(temp.path(), &["rev-parse", "refs/heads/agent-main"]),
        c101_a
    );
    assert_eq!(store.list_causal_links().unwrap().len(), 1);

    // Second (started at C100) receives STALE_PARENT instead of silent rebase!
    let adv_stale = Canonicalizer::advance_canonical_line(
        temp.path(),
        &store,
        &policy,
        &c100,
        &cb_stale,
        vec!["WU-B".to_string()],
        "COMP-2",
        DecisionOutcome::Confirmed,
        CompositionVerdict::Passed,
        1_700_000_020,
    )
    .expect("stale parent returns structured STALE_PARENT result");
    assert_eq!(adv_stale.outcome, CanonicalAdvanceOutcome::StaleParent);
    assert!(adv_stale.reason.contains("STALE_PARENT"));
    assert_eq!(
        git(temp.path(), &["rev-parse", "refs/heads/agent-main"]),
        c101_a
    );

    // Re-execute WU-B atop C101_A -> C102 succeeds strictly linearly!
    git(temp.path(), &["checkout", "-b", "wu-b-reexec", &c101_a]);
    fs::write(temp.path().join("b.txt"), "feature B\n").unwrap();
    git(temp.path(), &["add", "b.txt"]);
    git(temp.path(), &["commit", "-m", "C102"]);
    let c102 = git(temp.path(), &["rev-parse", "HEAD"]);

    let adv_2 = Canonicalizer::advance_canonical_line(
        temp.path(),
        &store,
        &policy,
        &c101_a,
        &c102,
        vec!["WU-B".to_string()],
        "COMP-3",
        DecisionOutcome::Confirmed,
        CompositionVerdict::Passed,
        1_700_000_030,
    )
    .expect("re-executed advance succeeds");
    assert_eq!(adv_2.outcome, CanonicalAdvanceOutcome::Advanced);
    assert_eq!(
        git(temp.path(), &["rev-parse", "refs/heads/agent-main"]),
        c102
    );
    assert_eq!(store.list_causal_links().unwrap().len(), 2);

    // Unconfirmed decision or failed composition cannot publish to agent-main!
    assert!(Canonicalizer::advance_canonical_line(
        temp.path(),
        &store,
        &policy,
        &c102,
        &c102,
        vec!["WU-X".to_string()],
        "COMP-X",
        DecisionOutcome::Pending,
        CompositionVerdict::Passed,
        1_700_000_035,
    )
    .is_err());

    // 3. `/branch set` blocks switching while an active ClaimLease exists, succeeds after release!
    let leases = ClaimLeaseStore::new(temp.path());
    let l = leases
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-LIVE".to_string(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: "N101".to_string(),
            execution_id: Some("EX-1".to_string()),
            ttl_secs: Some(300),
            now: 1_700_000_040,
        })
        .unwrap()
        .lease;
    assert!(Canonicalizer::set_canonical_branch(
        temp.path(),
        &leases,
        &policy,
        "vwl-dev",
        1_700_000_045
    )
    .is_err());

    leases
        .release_lease("WU-LIVE", Some("N101"), Some(l.fencing_token))
        .unwrap();
    // Switching canonical branch to main without explicit override stays blocked!
    assert!(Canonicalizer::set_canonical_branch(
        temp.path(),
        &leases,
        &policy,
        "main",
        1_700_000_046
    )
    .is_err());
    let switched = Canonicalizer::set_canonical_branch(
        temp.path(),
        &leases,
        &policy,
        "vwl-dev",
        1_700_000_047,
    )
    .unwrap();
    assert_eq!(switched.canonical_line, "vwl-dev");
    assert_eq!(
        GitPublicationPolicy::load_or_default(temp.path())
            .unwrap()
            .canonical_line,
        "vwl-dev"
    );
    let st = Canonicalizer::branch_status(temp.path(), &leases, &switched, 1_700_000_048).unwrap();
    assert_eq!(st.active_claim_count, 0);

    // 4. `/promote` requires explicit human approval, zero unresolved challenges, and advances `main` linearly!
    assert!(Canonicalizer::promote(
        temp.path(),
        &store,
        &policy,
        false,
        "agent:dev",
        0,
        1_700_000_050
    )
    .is_err());
    assert!(Canonicalizer::promote(
        temp.path(),
        &store,
        &policy,
        true,
        "human:trifan",
        1,
        1_700_000_051
    )
    .is_err());

    let promo = Canonicalizer::promote(
        temp.path(),
        &store,
        &policy,
        true,
        "human:trifan",
        0,
        1_700_000_060,
    )
    .expect("human promote succeeds");
    assert_eq!(promo.to_commit, c102);
    assert_eq!(git(temp.path(), &["rev-parse", "refs/heads/main"]), c102);
    assert_eq!(store.list_promotions().unwrap().len(), 1);

    // 5. Reject merge commit (>1 parent) and unrelated non-ancestor commit; allow GithubPrCompat mode
    git(temp.path(), &["checkout", "-b", "merge-branch", &c102]);
    git(
        temp.path(),
        &["merge", "--no-ff", "wu-b-reexec", "-m", "merge"],
    );
    // force a real 2-parent merge commit atop c101_a vs cb_stale:
    git(temp.path(), &["checkout", "-b", "real-merge", &c101_a]);
    git(
        temp.path(),
        &["merge", "--no-ff", "wu-b", "-m", "merge commit"],
    );
    let merge_sha = git(temp.path(), &["rev-parse", "HEAD"]);
    assert!(Canonicalizer::advance_canonical_line(
        temp.path(),
        &store,
        &policy,
        &c102,
        &merge_sha,
        vec!["WU-M".to_string()],
        "COMP-M",
        DecisionOutcome::Confirmed,
        CompositionVerdict::Passed,
        1_700_000_070,
    )
    .is_err());
    // Non-ancestor candidate cb_stale cannot replace c102 even with expected_parent=c102
    assert!(Canonicalizer::advance_canonical_line(
        temp.path(),
        &store,
        &policy,
        &c102,
        &cb_stale,
        vec!["WU-NA".to_string()],
        "COMP-NA",
        DecisionOutcome::Confirmed,
        CompositionVerdict::Passed,
        1_700_000_071,
    )
    .is_err());
    let pr_compat = GitPublicationPolicy {
        publication_profile: PublicationProfile::GithubPrCompat,
        ..GitPublicationPolicy::default()
    };
    assert!(Canonicalizer::check_pr_creation_allowed(&pr_compat, Mode::Developer).is_ok());
}

#[test]
fn test_git_inspector_resolves_canonical_base_from_agent_main_policy() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "t@vwl.local"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    fs::write(temp.path().join("lib.rs"), "pub fn x() -> i32 { 1 }\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let head_out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let head_sha = String::from_utf8_lossy(&head_out.stdout).trim().to_string();

    // Create agent-main branch + .vwl/git_policy.yaml (no .vwl/canonical_base file)
    Command::new("git")
        .args(["branch", "agent-main", &head_sha])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let policy = GitPublicationPolicy::default();
    policy.save(temp.path()).unwrap();

    let info = vwl_core::GitInspector::inspect(temp.path()).unwrap();
    assert_eq!(info.canonical_base, Some(head_sha));
    assert_ne!(info.tree_sha, "empty");
}
