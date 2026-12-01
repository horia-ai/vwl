use tempfile::tempdir;
use vwl_core::queues::{
    IngestOutcome, ObjectKind, ObjectProvenance, OriginType, QueueKind, TypedQueueItem,
    TypedQueueStore,
};

#[test]
fn test_triage_loop_prevention_rejects_internal_and_projected_objects() {
    let dir = tempdir().unwrap();
    let store = TypedQueueStore::new(dir.path());

    // 1. Valid external human issue enters TRIAGE_QUEUE
    let ext_prov = ObjectProvenance::new(
        OriginType::ExternalHuman,
        "github-user:alice",
        None,
        None,
        "corr-918",
        "GH-918",
    )
    .unwrap();
    let ext_item = TypedQueueItem::new(
        "Q-EXT-918",
        QueueKind::TriageQueue,
        ObjectKind::IssueIntake,
        "gh:issue:opened:918",
        ext_prov,
        "GH-918",
        1700000100,
    )
    .unwrap();
    assert_eq!(store.enqueue(&ext_item).unwrap(), IngestOutcome::Enqueued);

    // 2. Internal WorkUnit trying to enter TRIAGE_QUEUE must be rejected
    let wu_prov = ObjectProvenance::new(
        OriginType::InternalSpec,
        "node:N301",
        Some("SPEC-918".to_string()),
        Some("EV-10".to_string()),
        "corr-918",
        "WU-918-1",
    )
    .unwrap();
    let bad_triage_wu = TypedQueueItem::new(
        "Q-BAD-WU",
        QueueKind::TriageQueue,
        ObjectKind::WorkUnit,
        "gh:issue:projected:wu-918-1",
        wu_prov.clone(),
        "WU-918-1",
        1700000101,
    )
    .unwrap();
    assert!(store.enqueue(&bad_triage_wu).is_err());

    // 3. VWL-projected GitHub issue/comment trying to re-enter TRIAGE_QUEUE must be rejected
    //    (both as GitHubProjection and disguised as IssueIntake!)
    let proj_prov = ObjectProvenance::new(
        OriginType::VwlProjection,
        "vwl-gh-projector",
        Some("WU-918-1".to_string()),
        Some("EV-11".to_string()),
        "corr-918",
        "GH-PROJ-501",
    )
    .unwrap();
    let bad_triage_proj = TypedQueueItem::new(
        "Q-BAD-PROJ",
        QueueKind::TriageQueue,
        ObjectKind::GitHubProjection,
        "gh:comment:501",
        proj_prov.clone(),
        "GH-PROJ-501",
        1700000102,
    )
    .unwrap();
    assert!(store.enqueue(&bad_triage_proj).is_err());

    let bad_triage_disguised = TypedQueueItem::new(
        "Q-BAD-DISGUISED",
        QueueKind::TriageQueue,
        ObjectKind::IssueIntake,
        "gh:comment:502",
        proj_prov,
        "GH-PROJ-502",
        1700000102,
    )
    .unwrap();
    assert!(store.enqueue(&bad_triage_disguised).is_err());

    assert!(OriginType::ExternalHuman.is_external_intake());
    assert!(OriginType::DerivedIntent.is_external_intake());
    assert!(!OriginType::InternalSpec.is_external_intake());
    assert!(!OriginType::VwlProjection.is_external_intake());
    assert_eq!(OriginType::InternalSpec.as_str(), "INTERNAL_SPEC");
    assert_eq!(ObjectKind::WorkUnit.as_str(), "WORK_UNIT");

    // 4. Same spec WorkUnit properly routes to WORK_QUEUE
    let valid_work = TypedQueueItem::new(
        "Q-WU-918-1",
        QueueKind::WorkQueue,
        ObjectKind::WorkUnit,
        "spec:emit:wu-918-1",
        wu_prov,
        "WU-918-1",
        1700000103,
    )
    .unwrap();
    assert_eq!(store.enqueue(&valid_work).unwrap(), IngestOutcome::Enqueued);

    // 5. Intentional DerivedIntent branching CAN enter TRIAGE_QUEUE
    let derived_prov = ObjectProvenance::new(
        OriginType::DerivedIntent,
        "node:N101",
        Some("WU-918-1".to_string()),
        Some("EV-12".to_string()),
        "corr-derived-1",
        "INTENT-999",
    )
    .unwrap();
    let derived_item = TypedQueueItem::new(
        "Q-DERIVED-999",
        QueueKind::TriageQueue,
        ObjectKind::IssueIntake,
        "derived:bug:999",
        derived_prov,
        "INTENT-999",
        1700000104,
    )
    .unwrap();
    assert_eq!(
        store.enqueue(&derived_item).unwrap(),
        IngestOutcome::Enqueued
    );

    assert_eq!(store.list_queue(QueueKind::TriageQueue).unwrap().len(), 2);
    assert_eq!(store.list_queue(QueueKind::WorkQueue).unwrap().len(), 1);
}

#[test]
fn test_webhook_poll_deduplication_and_all_queue_transitions() {
    let dir = tempdir().unwrap();
    let store = TypedQueueStore::new(dir.path());

    let prov = ObjectProvenance::new(
        OriginType::ExternalHuman,
        "github:bob",
        None,
        None,
        "corr-42",
        "GH-42",
    )
    .unwrap();
    let first = TypedQueueItem::new(
        "Q-42-A",
        QueueKind::TriageQueue,
        ObjectKind::IssueIntake,
        "webhook-delivery-uuid-42",
        prov.clone(),
        "GH-42",
        1700000200,
    )
    .unwrap();
    let duplicate = TypedQueueItem::new(
        "Q-42-B",
        QueueKind::TriageQueue,
        ObjectKind::IssueIntake,
        "webhook-delivery-uuid-42",
        prov,
        "GH-42",
        1700000205,
    )
    .unwrap();

    assert_eq!(store.enqueue(&first).unwrap(), IngestOutcome::Enqueued);
    assert_eq!(
        store.enqueue(&duplicate).unwrap(),
        IngestOutcome::Deduplicated
    );
    assert_eq!(store.list_queue(QueueKind::TriageQueue).unwrap().len(), 1);

    // Reload from disk preserves deduplication and queue isolation
    let reloaded = TypedQueueStore::new(dir.path());
    assert_eq!(
        reloaded.enqueue(&duplicate).unwrap(),
        IngestOutcome::Deduplicated
    );

    // Validate SpecQueue, ValidationQueue, RepairQueue, HumanQueue invariants
    let spec_item = TypedQueueItem::new(
        "Q-SPEC-42",
        QueueKind::SpecQueue,
        ObjectKind::SpecTask,
        "triage:ready-for-spec:42",
        ObjectProvenance::new(
            OriginType::InternalValidator,
            "node:N201",
            Some("GH-42".to_string()),
            None,
            "corr-42",
            "SPEC-42",
        )
        .unwrap(),
        "GH-42",
        1700000210,
    )
    .unwrap();
    assert_eq!(
        reloaded.enqueue(&spec_item).unwrap(),
        IngestOutcome::Enqueued
    );

    let val_item = TypedQueueItem::new(
        "Q-VAL-42",
        QueueKind::ValidationQueue,
        ObjectKind::Candidate,
        "dev:submit:sha123",
        ObjectProvenance::new(
            OriginType::InternalDeveloper,
            "node:N101",
            Some("WU-42".to_string()),
            None,
            "corr-42",
            "sha123",
        )
        .unwrap(),
        "sha123",
        1700000211,
    )
    .unwrap();
    assert_eq!(
        reloaded.enqueue(&val_item).unwrap(),
        IngestOutcome::Enqueued
    );

    let repair_item = TypedQueueItem::new(
        "Q-REP-42",
        QueueKind::RepairQueue,
        ObjectKind::RepairTask,
        "val:repair:inc-1",
        ObjectProvenance::new(
            OriginType::InternalValidator,
            "node:N201",
            Some("INC-1".to_string()),
            None,
            "corr-42",
            "REPAIR-1",
        )
        .unwrap(),
        "REPAIR-1",
        1700000212,
    )
    .unwrap();
    assert_eq!(
        reloaded.enqueue(&repair_item).unwrap(),
        IngestOutcome::Enqueued
    );

    let human_item = TypedQueueItem::new(
        "Q-HUM-42",
        QueueKind::HumanQueue,
        ObjectKind::HumanQuestion,
        "esc:q-1",
        ObjectProvenance::new(
            OriginType::InternalSpec,
            "node:N301",
            Some("SPEC-42".to_string()),
            None,
            "corr-42",
            "ESC-1",
        )
        .unwrap(),
        "ESC-1",
        1700000213,
    )
    .unwrap();
    assert_eq!(
        reloaded.enqueue(&human_item).unwrap(),
        IngestOutcome::Enqueued
    );

    // Mismatched object kind per queue rejected
    let wrong_queue = TypedQueueItem::new(
        "Q-BAD-SPEC",
        QueueKind::WorkQueue,
        ObjectKind::HumanQuestion,
        "bad:q-1",
        ObjectProvenance::new(
            OriginType::ExternalHuman,
            "alice",
            None,
            None,
            "corr-x",
            "X",
        )
        .unwrap(),
        "X",
        1700000214,
    )
    .unwrap();
    assert!(reloaded.enqueue(&wrong_queue).is_err());

    // Pending count is 1 before mark_processed, 0 after
    assert_eq!(
        reloaded.list_pending(QueueKind::TriageQueue).unwrap().len(),
        1
    );
    // Mark item processed removes it from pending queue list while keeping dedup history
    reloaded.mark_processed("Q-42-A").unwrap();
    assert_eq!(
        reloaded.list_pending(QueueKind::TriageQueue).unwrap().len(),
        0
    );
    assert_eq!(
        reloaded.list_queue(QueueKind::TriageQueue).unwrap().len(),
        1
    );
    assert!(reloaded.mark_processed("NONEXISTENT").is_err());

    // Exhaustive queue enum/validation & negative transition assertions
    assert_eq!(QueueKind::all().len(), 6);
    assert_eq!(QueueKind::TriageQueue.to_string(), "TRIAGE_QUEUE");
    assert_eq!(QueueKind::SpecQueue.to_string(), "SPEC_QUEUE");
    assert_eq!(QueueKind::WorkQueue.to_string(), "WORK_QUEUE");
    assert_eq!(QueueKind::ValidationQueue.to_string(), "VALIDATION_QUEUE");
    assert_eq!(QueueKind::RepairQueue.to_string(), "REPAIR_QUEUE");
    assert_eq!(QueueKind::HumanQueue.to_string(), "HUMAN_QUEUE");

    assert!(ObjectProvenance::new(OriginType::ExternalHuman, "", None, None, "c", "id").is_err());
    assert!(ObjectProvenance::new(OriginType::ExternalHuman, "p", None, None, "", "id").is_err());
    assert!(ObjectProvenance::new(OriginType::ExternalHuman, "p", None, None, "c", "").is_err());

    let valid_prov =
        ObjectProvenance::new(OriginType::ExternalHuman, "p", None, None, "c", "id").unwrap();
    assert!(TypedQueueItem::new(
        "",
        QueueKind::TriageQueue,
        ObjectKind::IssueIntake,
        "k",
        valid_prov.clone(),
        "p",
        1
    )
    .is_err());
    assert!(TypedQueueItem::new(
        "id",
        QueueKind::TriageQueue,
        ObjectKind::IssueIntake,
        "",
        valid_prov.clone(),
        "p",
        1
    )
    .is_err());
    assert!(TypedQueueItem::new(
        "id",
        QueueKind::TriageQueue,
        ObjectKind::IssueIntake,
        "k",
        valid_prov.clone(),
        "",
        1
    )
    .is_err());

    // Duplicate item_id with different dedup key fails
    let dup_id_item = TypedQueueItem::new(
        "Q-42-A",
        QueueKind::TriageQueue,
        ObjectKind::IssueIntake,
        "different-dedup-key",
        valid_prov.clone(),
        "GH-42",
        1700000220,
    )
    .unwrap();
    assert!(reloaded.enqueue(&dup_id_item).is_err());

    // SpecQueue, ValidationQueue, RepairQueue, HumanQueue reject invalid origins/kinds
    let proj_prov =
        ObjectProvenance::new(OriginType::VwlProjection, "gh", None, None, "c", "id").unwrap();
    for bad in [
        TypedQueueItem::new(
            "b1",
            QueueKind::SpecQueue,
            ObjectKind::SpecTask,
            "k1",
            valid_prov.clone(),
            "x",
            1,
        )
        .unwrap(),
        TypedQueueItem::new(
            "b2",
            QueueKind::SpecQueue,
            ObjectKind::SpecTask,
            "k2",
            proj_prov.clone(),
            "x",
            1,
        )
        .unwrap(),
        TypedQueueItem::new(
            "b3",
            QueueKind::SpecQueue,
            ObjectKind::WorkUnit,
            "k3",
            ObjectProvenance::new(OriginType::InternalSpec, "s", None, None, "c", "x").unwrap(),
            "x",
            1,
        )
        .unwrap(),
        TypedQueueItem::new(
            "b4",
            QueueKind::ValidationQueue,
            ObjectKind::Candidate,
            "k4",
            valid_prov.clone(),
            "x",
            1,
        )
        .unwrap(),
        TypedQueueItem::new(
            "b5",
            QueueKind::ValidationQueue,
            ObjectKind::IssueIntake,
            "k5",
            ObjectProvenance::new(OriginType::InternalDeveloper, "d", None, None, "c", "x")
                .unwrap(),
            "x",
            1,
        )
        .unwrap(),
        TypedQueueItem::new(
            "b6",
            QueueKind::RepairQueue,
            ObjectKind::RepairTask,
            "k6",
            valid_prov.clone(),
            "x",
            1,
        )
        .unwrap(),
        TypedQueueItem::new(
            "b7",
            QueueKind::RepairQueue,
            ObjectKind::WorkUnit,
            "k7",
            ObjectProvenance::new(OriginType::InternalValidator, "v", None, None, "c", "x")
                .unwrap(),
            "x",
            1,
        )
        .unwrap(),
        TypedQueueItem::new(
            "b8",
            QueueKind::HumanQueue,
            ObjectKind::HumanQuestion,
            "k8",
            valid_prov,
            "x",
            1,
        )
        .unwrap(),
        TypedQueueItem::new(
            "b9",
            QueueKind::HumanQueue,
            ObjectKind::HumanQuestion,
            "k9",
            proj_prov,
            "x",
            1,
        )
        .unwrap(),
    ] {
        assert!(
            reloaded.enqueue(&bad).is_err(),
            "Expected {:?} to fail",
            bad.item_id
        );
    }
}
