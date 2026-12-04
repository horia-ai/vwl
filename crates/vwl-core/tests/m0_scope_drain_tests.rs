//! M0-SCOPEFIX-003: a held claim is resumable only while an active or paused (draining) scope admits it.
use std::collections::BTreeMap;
use tempfile::tempdir;
use vwl_core::factory_scope::{Lineage, ScopeSelector, ScopeStore};

fn lineage(task: &str, issue: u64) -> Lineage {
    let mut task_issue = BTreeMap::new();
    task_issue.insert(task.to_string(), issue);
    Lineage {
        task_issue,
        issue_milestone: BTreeMap::new(),
        task_project: "proj".to_string(),
        descendants: BTreeMap::new(),
    }
}

#[test]
fn active_and_paused_scopes_admit_a_held_claim_closed_or_unrelated_do_not() {
    let t = tempdir().unwrap();
    let r = t.path();
    let store = ScopeStore::new(r);
    let lin = lineage("T-1", 7);

    assert!(
        !ScopeStore::admits_active_or_paused(r, "T-1", &lin),
        "no scope at all: a stale claim is not resumed"
    );

    let sel = ScopeSelector::parse("issue 7").unwrap();
    store.start(&sel, "tester").unwrap();
    assert!(
        ScopeStore::admits_active_or_paused(r, "T-1", &lin),
        "active scope admits"
    );
    assert!(
        !ScopeStore::admits_active_or_paused(r, "T-OTHER", &lin),
        "a task outside the scope is not admitted"
    );

    store.pause(&sel, "tester").unwrap();
    assert!(
        ScopeStore::admits_active_or_paused(r, "T-1", &lin),
        "paused scope: in-flight claims may drain"
    );
    assert!(
        ScopeStore::admit_claim(r, "T-1", &lin, 0).is_err(),
        "but a NEW autonomous claim is still refused while paused"
    );

    // an unrelated scope never admits it
    let other = ScopeSelector::parse("issue 8").unwrap();
    store.start(&other, "tester").unwrap();
    assert!(ScopeStore::admits_active_or_paused(r, "T-1", &lin));
    let lin2 = lineage("T-1", 99);
    assert!(!ScopeStore::admits_active_or_paused(r, "T-1", &lin2));
}

#[test]
fn project_scope_admits_every_task_of_the_project() {
    let t = tempdir().unwrap();
    let r = t.path();
    let store = ScopeStore::new(r);
    let sel = ScopeSelector::parse("project proj").unwrap();
    store.start(&sel, "tester").unwrap();
    let lin = Lineage {
        task_issue: BTreeMap::new(),
        issue_milestone: BTreeMap::new(),
        task_project: "proj".to_string(),
        descendants: BTreeMap::new(),
    };
    assert!(ScopeStore::admits_active_or_paused(r, "ANY", &lin));
}
