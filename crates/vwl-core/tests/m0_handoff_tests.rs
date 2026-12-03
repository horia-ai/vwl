use tempfile::tempdir;
use vwl_core::handoff::*;
use vwl_core::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind};

const WU: &str = "WU-101";

fn claim(root: &std::path::Path, node: &str, now: u64) -> u64 {
    ClaimLeaseStore::new(root)
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: WU.to_string(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: node.to_string(),
            execution_id: None,
            ttl_secs: None,
            now,
        })
        .unwrap()
        .lease
        .fencing_token
}

fn verified(name: &str, receipt: &str) -> PredicateState {
    PredicateState {
        name: name.to_string(),
        status: PredicateStatus::Verified,
        receipt_digest: Some(receipt.to_string()),
        reused_from: None,
    }
}

fn interrupted_ex1(root: &std::path::Path, base: &str) -> ExecutionCheckpoint {
    claim(root, "N101", 10);
    let store = HandoffStore::new(root);
    let mut cp = store
        .begin_execution(
            WU,
            "N101",
            "opencode",
            Some("model-a".into()),
            base,
            DEFAULT_DEVELOPER_PREDICATES,
            10,
        )
        .unwrap();
    for p in cp.predicates.iter_mut() {
        match p.name.as_str() {
            "baseline_green" | "reproduce" | "create_failing_test" | "prove_RED" => {
                *p = verified(&p.name.clone(), &format!("sha256:{}", p.name));
            }
            "implement" => p.status = PredicateStatus::Partial,
            _ => {}
        }
    }
    cp.context_notes
        .push("half-written parser in src/x.rs".into());
    store
        .interrupt(cp, InterruptionClass::QuotaExhausted)
        .unwrap()
}

fn resume_req(node: &str, harness: &str, base: &str, now: u64) -> ResumeRequest {
    ResumeRequest {
        work_unit_id: WU.to_string(),
        successor_node_id: node.to_string(),
        harness: harness.to_string(),
        model: Some("model-b".into()),
        current_base_sha: base.to_string(),
        ttl_secs: None,
        now,
    }
}

#[test]
fn test_quota_exhaustion_handoff_reuses_verified_red_and_new_fence_rejects_old() {
    let t = tempdir().unwrap();
    let ex1 = interrupted_ex1(t.path(), "C100");
    assert_eq!(ex1.fence, 1);
    let store = HandoffStore::new(t.path());
    let plan = store
        .resume(&resume_req("N101", "claude", "C100", 20))
        .unwrap();
    assert_eq!(plan.generation, 2);
    assert_eq!(plan.fence, 2);
    assert!(!plan.stale_parent);
    assert_eq!(
        plan.reused_predicates,
        vec![
            "baseline_green",
            "reproduce",
            "create_failing_test",
            "prove_RED"
        ]
    );
    // Partial implementation is context, not completion.
    assert_eq!(plan.first_unsatisfied.as_deref(), Some("implement"));
    assert!(plan.reexecute_predicates.contains(&"implement".to_string()));
    assert!(plan
        .context_notes
        .iter()
        .any(|n| n.contains("half-written")));

    // Late write from fence 1 is rejected; fence 2 is authoritative.
    let leases = ClaimLeaseStore::new(t.path());
    let err = leases
        .validate_authority(WU, "N101", 1, 21)
        .unwrap_err()
        .to_string();
    assert!(err.contains("STALE_FENCE"), "{err}");
    assert!(leases.validate_authority(WU, "N101", 2, 21).is_ok());

    // Lineage EX-1 -> EX-2 with provenance.
    let lineage = store.lineage(WU).unwrap();
    assert_eq!(lineage.len(), 2);
    assert_eq!(lineage[0].harness, "opencode");
    assert_eq!(lineage[1].harness, "claude");
    assert_eq!(lineage[1].resumed_from.as_deref(), Some("WU-101-EX-1"));
    let s = store.summary(WU).unwrap();
    assert_eq!(s.handoffs, 1);
    assert_eq!(s.verified_steps_reused, 4);
    assert_eq!(s.interruptions.get("QUOTA_EXHAUSTED"), Some(&1));
}

#[test]
fn test_stale_base_forces_reexecution_of_all_predicates() {
    let t = tempdir().unwrap();
    interrupted_ex1(t.path(), "C100");
    let plan = HandoffStore::new(t.path())
        .resume(&resume_req("N101", "claude", "C101", 20))
        .unwrap();
    assert!(plan.stale_parent);
    assert!(plan.reused_predicates.is_empty());
    assert_eq!(plan.first_unsatisfied.as_deref(), Some("baseline_green"));
}

#[test]
fn test_verified_predicate_without_receipt_is_rejected() {
    let t = tempdir().unwrap();
    claim(t.path(), "N101", 1);
    let store = HandoffStore::new(t.path());
    let mut cp = store
        .begin_execution(WU, "N101", "opencode", None, "C100", &["a"], 1)
        .unwrap();
    cp.predicates[0].status = PredicateStatus::Verified;
    let err = store
        .interrupt(cp, InterruptionClass::ManualPause)
        .unwrap_err()
        .to_string();
    assert!(err.contains("receipt"), "{err}");
}

#[test]
fn test_unknown_external_effect_holds_resume_until_reconciled() {
    let t = tempdir().unwrap();
    claim(t.path(), "N101", 1);
    let store = HandoffStore::new(t.path());
    let mut cp = store
        .begin_execution(WU, "N101", "opencode", None, "C100", &["a"], 1)
        .unwrap();
    cp.effects.push(OutstandingEffect {
        op_id: "OP-91".into(),
        description: "gh issue comment".into(),
        status: EffectStatus::Unknown,
    });
    store
        .interrupt(cp, InterruptionClass::QuotaExhausted)
        .unwrap();
    let err = store
        .resume(&resume_req("N101", "claude", "C100", 5))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("UNKNOWN_EFFECT_HOLD") && err.contains("OP-91"),
        "{err}"
    );
    // No lease was granted while held.
    assert!(
        ClaimLeaseStore::new(t.path())
            .get_lease(WU)
            .unwrap()
            .unwrap()
            .released
    );

    store
        .reconcile_effect(WU, "OP-91", EffectStatus::Applied)
        .unwrap();
    let plan = store
        .resume(&resume_req("N101", "claude", "C100", 6))
        .unwrap();
    assert_eq!(plan.generation, 2);
}

#[test]
fn test_cannot_resume_active_execution_and_stale_executor_cannot_interrupt_successor() {
    let t = tempdir().unwrap();
    claim(t.path(), "N101", 1);
    let store = HandoffStore::new(t.path());
    let ex1 = store
        .begin_execution(WU, "N101", "opencode", None, "C100", &["a"], 1)
        .unwrap();
    assert!(store
        .resume(&resume_req("N102", "claude", "C100", 2))
        .is_err());
    store
        .interrupt(ex1.clone(), InterruptionClass::HarnessExited)
        .unwrap();
    store
        .resume(&resume_req("N102", "claude", "C100", 3))
        .unwrap();
    // EX-1 comes back after quota reset: fenced out.
    let err = store
        .interrupt(ex1, InterruptionClass::ManualPause)
        .unwrap_err()
        .to_string();
    assert!(err.contains("STALE_FENCE"), "{err}");
}

#[test]
fn test_different_node_handoff_creates_new_execution_without_transferring_authority() {
    let t = tempdir().unwrap();
    interrupted_ex1(t.path(), "C100");
    let plan = HandoffStore::new(t.path())
        .resume(&resume_req("N102", "codex", "C100", 20))
        .unwrap();
    let leases = ClaimLeaseStore::new(t.path());
    assert!(leases
        .validate_authority(WU, "N101", plan.fence, 21)
        .is_err());
    assert!(leases
        .validate_authority(WU, "N102", plan.fence, 21)
        .is_ok());
    assert_eq!(
        HandoffStore::new(t.path())
            .latest(WU)
            .unwrap()
            .unwrap()
            .node_id,
        "N102"
    );
}

#[test]
fn test_interruption_class_roundtrip() {
    for raw in [
        "QUOTA_EXHAUSTED",
        "RATE_LIMITED",
        "CONTEXT_EXHAUSTED",
        "MODEL_UNAVAILABLE",
        "HARNESS_EXITED",
        "NODE_OFFLINE",
        "PROCESS_CRASHED",
        "MANUAL_PAUSE",
        "POLICY_BUDGET_EXHAUSTED",
        "UNKNOWN_EXTERNAL_EFFECT",
    ] {
        assert_eq!(InterruptionClass::parse(raw).unwrap().as_str(), raw);
    }
    assert!(InterruptionClass::parse("nope").is_err());
}
