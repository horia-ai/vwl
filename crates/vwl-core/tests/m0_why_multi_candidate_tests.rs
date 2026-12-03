use std::process::Command;
use tempfile::tempdir;
use vwl_core::observability::{CustomerPrincipal, CustomerRole, LedgerProjector, LedgerTarget};
use vwl_core::{Decision, DecisionOutcome, LocalLedger, Task, WorkUnit};

fn init_repo(dir: &std::path::Path) {
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@example.com"][..],
        &["config", "user.name", "t"][..],
    ] {
        assert!(Command::new("git")
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .current_dir(dir)
            .status()
            .unwrap()
            .success());
    }
}

fn admin() -> CustomerPrincipal {
    CustomerPrincipal {
        actor_id: "admin".into(),
        role: CustomerRole::ProjectAdmin,
        assigned_node_ids: vec![],
    }
}

fn seed(dir: &std::path::Path, confirmed: &str, rejected: &str) {
    let ledger = LocalLedger::new(dir).unwrap();
    ledger
        .append_task(&Task::new("T-1", "obj", vec!["true".into()], "b".repeat(40)).unwrap())
        .unwrap();
    for sha in [confirmed, rejected] {
        ledger
            .append_work_unit(&WorkUnit::new("T-1", sha, "b".repeat(40)).unwrap())
            .unwrap();
    }
    ledger
        .append_decision(&Decision {
            subject: confirmed.into(),
            outcome: DecisionOutcome::Confirmed,
            reason: "ok".into(),
        })
        .unwrap();
    ledger
        .append_decision(&Decision {
            subject: rejected.into(),
            outcome: DecisionOutcome::Rejected,
            reason: "bad".into(),
        })
        .unwrap();
}

/// The projection used to pick the WorkUnit by commit-sha sort order, so the answer depended on hash luck.
#[test]
fn test_why_finds_confirmed_commit_regardless_of_sha_sort_order() {
    let lo = "a".repeat(40);
    let hi = "f".repeat(40);
    for (confirmed, rejected) in [(lo.clone(), hi.clone()), (hi.clone(), lo.clone())] {
        let t = tempdir().unwrap();
        init_repo(t.path());
        seed(t.path(), &confirmed, &rejected);
        let why =
            LedgerProjector::project(t.path(), &admin(), &LedgerTarget::Commit(confirmed.clone()))
                .unwrap();
        assert_eq!(
            why.work_units.len(),
            1,
            "confirmed={confirmed} rejected={rejected}"
        );
        assert_eq!(why.work_units[0].decision_outcome, "CONFIRMED");
        let bad =
            LedgerProjector::project(t.path(), &admin(), &LedgerTarget::Commit(rejected.clone()))
                .unwrap();
        assert_eq!(bad.work_units.len(), 1);
        assert_eq!(bad.work_units[0].decision_outcome, "REJECTED");
    }
}

#[test]
fn test_task_overview_prefers_the_confirmed_candidate_over_a_rejected_sibling() {
    for (confirmed, rejected) in [
        ("a".repeat(40), "f".repeat(40)),
        ("f".repeat(40), "a".repeat(40)),
    ] {
        let t = tempdir().unwrap();
        init_repo(t.path());
        seed(t.path(), &confirmed, &rejected);
        let proj =
            LedgerProjector::project(t.path(), &admin(), &LedgerTarget::WorkUnit("T-1".into()))
                .unwrap();
        assert_eq!(
            proj.work_units[0].decision_outcome, "CONFIRMED",
            "{confirmed}"
        );
        assert_eq!(proj.work_units[0].candidate_commit, confirmed);
    }
}
