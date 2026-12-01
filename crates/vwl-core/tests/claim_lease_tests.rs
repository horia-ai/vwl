use std::sync::{Arc, Barrier};
use tempfile::tempdir;
use vwl_core::claim_lease::{ClaimLeaseRequest, ClaimLeaseStore, LeaseDecision, SlotKind};

#[test]
fn test_atomic_cas_contention_exact_one_winner_with_claim_conflict() {
    let dir = tempdir().unwrap();
    let repo_root = dir.path();

    let barrier = Arc::new(Barrier::new(8));
    let mut results: Vec<Result<LeaseDecision, String>> = Vec::new();

    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for idx in 0..8 {
            let bar = Arc::clone(&barrier);
            handles.push(s.spawn(move || {
                let store = ClaimLeaseStore::new(repo_root);
                bar.wait();
                store
                    .acquire_lease(&ClaimLeaseRequest {
                        slot_id: "WU-RACE-001".to_string(),
                        slot_kind: SlotKind::WorkUnit,
                        owner_node_id: format!("N10{}", idx),
                        execution_id: Some(format!("EX-race-{}", idx)),
                        ttl_secs: Some(60),
                        now: 1700001000,
                    })
                    .map_err(|e| e.to_string())
            }));
        }
        for h in handles {
            results.push(h.join().unwrap());
        }
    });

    let winners: Vec<&LeaseDecision> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    let conflicts: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();

    assert_eq!(winners.len(), 1, "Exactly one racer must acquire the lease");
    assert_eq!(
        conflicts.len(),
        7,
        "All 7 losers must receive CLAIM_CONFLICT"
    );
    assert_eq!(winners[0].lease.fencing_token, 1);
    for err in conflicts {
        assert!(
            err.contains("CLAIM_CONFLICT"),
            "Expected CLAIM_CONFLICT error, got: {}",
            err
        );
    }
}

#[test]
fn test_lease_expiry_reclaim_increments_fence_and_rejects_stale_owner() {
    let dir = tempdir().unwrap();
    let store = ClaimLeaseStore::new(dir.path());

    // Node N101 acquires at t=1000 with TTL=50 (expires at 1050)
    let first = store
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-81".to_string(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: "N101".to_string(),
            execution_id: Some("EX-101".to_string()),
            ttl_secs: Some(50),
            now: 1000,
        })
        .unwrap();
    assert_eq!(first.lease.fencing_token, 1);
    assert!(first.lease.is_active(1049));
    assert!(!first.lease.is_active(1050));

    // Validate N101 authority at t=1040 -> OK
    assert!(store.validate_authority("WU-81", "N101", 1, 1040).is_ok());

    // Before expiry, N102 fails with CLAIM_CONFLICT
    let early_err = store
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-81".to_string(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: "N102".to_string(),
            execution_id: Some("EX-102".to_string()),
            ttl_secs: Some(60),
            now: 1020,
        })
        .unwrap_err()
        .to_string();
    assert!(early_err.contains("CLAIM_CONFLICT"));

    // After expiry (t=1050), N102 re-claims and gets monotonic fence = 2
    let second = store
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-81".to_string(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: "N102".to_string(),
            execution_id: Some("EX-102".to_string()),
            ttl_secs: Some(60),
            now: 1050,
        })
        .unwrap();
    assert_eq!(second.lease.fencing_token, 2);
    assert_eq!(second.lease.owner_node_id, "N102");

    // Stale N101 holding fence 1 CANNOT submit authoritative transition
    let stale_err = store
        .validate_authority("WU-81", "N101", 1, 1055)
        .unwrap_err()
        .to_string();
    assert!(
        stale_err.contains("STALE_FENCE"),
        "Expected STALE_FENCE rejection, got: {}",
        stale_err
    );

    // Current owner N102 holding fence 2 succeeds
    assert!(store.validate_authority("WU-81", "N102", 2, 1055).is_ok());

    // Release by wrong owner rejected; release by N102 succeeds and prevents fence 2 reuse
    assert!(store.release_lease("WU-81", Some("N101"), Some(1)).is_err());
    assert!(store.release_lease("WU-81", Some("N102"), Some(2)).is_ok());
    assert!(store.validate_authority("WU-81", "N102", 2, 1060).is_err());

    // Re-acquiring released slot keeps monotonically increasing fence (3)
    let third = store
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "WU-81".to_string(),
            slot_kind: SlotKind::ValidationSlot,
            owner_node_id: "N201".to_string(),
            execution_id: Some("EX-201".to_string()),
            ttl_secs: Some(120),
            now: 1065,
        })
        .unwrap();
    assert_eq!(third.lease.fencing_token, 3);
    assert_eq!(third.lease.slot_kind, SlotKind::ValidationSlot);

    // Exhaustive SlotKind/validation/expiry/owner/list assertions
    assert_eq!(SlotKind::TriageSlot.to_string(), "TRIAGE_SLOT");
    assert_eq!(SlotKind::SpecSlot.as_str(), "SPEC_SLOT");
    assert_eq!(SlotKind::WorkUnit.as_str(), "WORK_UNIT");
    assert_eq!(SlotKind::CompositionSlot.as_str(), "COMPOSITION_SLOT");
    assert_eq!(SlotKind::RepairSlot.as_str(), "REPAIR_SLOT");

    assert!(store.list_leases().unwrap().len() == 1);
    assert!(store
        .validate_authority("NONEXISTENT", "N201", 1, 1070)
        .is_err());
    assert!(store
        .validate_authority("WU-81", "WRONG_OWNER", 3, 1070)
        .is_err());
    assert!(store.validate_authority("WU-81", "N201", 3, 1200).is_err()); // expired
    assert!(store
        .release_lease("WU-81", Some("N201"), Some(99))
        .is_err());
    assert!(store
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "".to_string(),
            slot_kind: SlotKind::WorkUnit,
            owner_node_id: "N201".to_string(),
            execution_id: None,
            ttl_secs: None,
            now: 1070,
        })
        .is_err());

    // Open-ended lease (no TTL) stays active until released
    let open = store
        .acquire_lease(&ClaimLeaseRequest {
            slot_id: "OPEN-SLOT".to_string(),
            slot_kind: SlotKind::SpecSlot,
            owner_node_id: "N301".to_string(),
            execution_id: None,
            ttl_secs: None,
            now: 1070,
        })
        .unwrap();
    assert!(open.lease.is_active(u64::MAX));
    assert!(store.release_lease("NONEXISTENT-FREE", None, None).is_ok());
}
