use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::review_target::{
    ContractProvenance, ReviewKind, ReviewStatus, ReviewTarget, ReviewTargetStore,
};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@x.io")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@x.io")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, body: &str) -> String {
    std::fs::write(dir.join(file), body).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

fn repo() -> tempfile::TempDir {
    let t = tempdir().unwrap();
    git(t.path(), &["init", "-q", "-b", "main"]);
    t
}

#[test]
fn commit_target_binds_base_head_and_diff_digest() {
    let t = repo();
    let base = commit(t.path(), "a.txt", "one");
    let head = commit(t.path(), "a.txt", "two");
    let rt = ReviewTarget::from_commit(t.path(), &head).unwrap();
    assert_eq!(rt.kind, ReviewKind::Commit);
    assert_eq!(rt.base_sha, base);
    assert_eq!(rt.head_sha, head);
    assert_eq!(rt.diff_digest.len(), 64);
    assert_eq!(
        rt.contract_provenance,
        ContractProvenance::ReviewTimeDerived
    );
    let again = ReviewTarget::from_commit(t.path(), &head).unwrap();
    assert_eq!(rt.id, again.id);
}

#[test]
fn first_commit_uses_the_empty_tree_as_base() {
    let t = repo();
    let head = commit(t.path(), "a.txt", "one");
    let rt = ReviewTarget::from_commit(t.path(), &head).unwrap();
    assert_eq!(rt.base_sha, "4b825dc642cb6eb9a060e54bf8d69288fbee4904");
}

#[test]
fn pr_range_target_and_moving_head_makes_validation_stale() {
    let t = repo();
    let base = commit(t.path(), "a.txt", "one");
    git(t.path(), &["checkout", "-q", "-b", "feature"]);
    let head1 = commit(t.path(), "b.txt", "feat1");
    let rt = ReviewTarget::from_pr(t.path(), 42, &base, &head1).unwrap();
    assert_eq!(rt.kind, ReviewKind::Pr);
    assert_eq!(rt.pr_number, Some(42));
    assert_eq!(rt.status_for_head(&head1), ReviewStatus::Current);

    let head2 = commit(t.path(), "b.txt", "feat2");
    assert_eq!(rt.status_for_head(&head2), ReviewStatus::Stale);
    let rt2 = ReviewTarget::from_pr(t.path(), 42, &base, &head2).unwrap();
    assert_ne!(rt.id, rt2.id);
    assert_ne!(rt.diff_digest, rt2.diff_digest);
}

#[test]
fn branch_target_resolves_against_merge_base() {
    let t = repo();
    let base = commit(t.path(), "a.txt", "one");
    git(t.path(), &["checkout", "-q", "-b", "feature"]);
    let head = commit(t.path(), "b.txt", "feat");
    git(t.path(), &["checkout", "-q", "main"]);
    commit(t.path(), "c.txt", "main moves on");
    let rt = ReviewTarget::from_branch(t.path(), "feature", "main").unwrap();
    assert_eq!(rt.kind, ReviewKind::Branch);
    assert_eq!(rt.base_sha, base);
    assert_eq!(rt.head_sha, head);
}

#[test]
fn unknown_revision_is_an_error_not_a_fabricated_target() {
    let t = repo();
    commit(t.path(), "a.txt", "one");
    let err = ReviewTarget::from_commit(t.path(), "deadbeefdeadbeef").unwrap_err();
    assert!(
        err.to_string().contains("REVIEW_TARGET_UNRESOLVED"),
        "{err}"
    );
}

#[test]
fn store_roundtrip_is_idempotent_and_never_invents_a_spec() {
    let t = repo();
    let head = commit(t.path(), "a.txt", "one");
    let rt = ReviewTarget::from_commit(t.path(), &head).unwrap();
    let store = ReviewTargetStore::new(t.path());
    store.record(&rt).unwrap();
    store.record(&rt).unwrap();
    let got = store.get(&rt.id).unwrap().unwrap();
    assert_eq!(got.diff_digest, rt.diff_digest);
    assert_eq!(store.list().unwrap().len(), 1);
    assert!(rt.acceptance_contract.derived_at_review);
    assert!(rt
        .acceptance_contract
        .statement
        .contains("derived at review time"));
    assert!(rt.spec_id.is_none());
}
