use tempfile::tempdir;
use vwl_core::{
    EscalationEngine, EscalationReasonCode, EscalationRequest, EscalationStatus, EscalationStore,
    HumanDecisionInput, OriginType, QueueItemStatus, QueueKind, TypedQueueStore,
};

#[test]
fn test_human_escalation_lifecycle_waiting_dedup_and_resume_without_triage_reentry() {
    let temp = tempdir().unwrap();
    let store = EscalationStore::new(temp.path());
    let queue_store = TypedQueueStore::new(temp.path());

    assert_eq!(EscalationReasonCode::all().len(), 10);
    for (raw, expected) in [
        ("AMBIGUOUS_INTENT", EscalationReasonCode::AmbiguousIntent),
        (
            "CONFLICTING_REQUIREMENTS",
            EscalationReasonCode::ConflictingRequirements,
        ),
        ("BUSINESS_DECISION", EscalationReasonCode::BusinessDecision),
        (
            "MISSING_INFORMATION",
            EscalationReasonCode::MissingInformation,
        ),
        (
            "DESTRUCTIVE_CHANGE",
            EscalationReasonCode::DestructiveChange,
        ),
        (
            "SECURITY_POLICY_DECISION",
            EscalationReasonCode::SecurityPolicyDecision,
        ),
        (
            "UNRESOLVED_VALIDATOR_CONFLICT",
            EscalationReasonCode::UnresolvedValidatorConflict,
        ),
        (
            "INDEPENDENCE_UNAVAILABLE",
            EscalationReasonCode::IndependenceUnavailable,
        ),
        ("BUDGET_APPROVAL", EscalationReasonCode::BudgetApproval),
        ("OUT_OF_POLICY", EscalationReasonCode::OutOfPolicy),
    ] {
        assert_eq!(
            EscalationReasonCode::from_str_flexible(&raw.to_lowercase()),
            Some(expected)
        );
    }
    assert!(EscalationReasonCode::from_str_flexible("NONEXISTENT").is_none());

    // Empty fields fail cleanly
    for bad in [("", "EX-1", "Q"), ("WU-1", "", "Q"), ("WU-1", "EX-1", " ")] {
        assert!(EscalationEngine::open_escalation(
            &store,
            &queue_store,
            &EscalationRequest {
                work_unit_id: bad.0.to_string(),
                waiting_execution_id: bad.1.to_string(),
                raised_by_node_id: "N1".to_string(),
                origin_type: OriginType::InternalSpec,
                reason_code: EscalationReasonCode::AmbiguousIntent,
                question: bad.2.to_string(),
                correlation_key: "k".to_string(),
                now: 1,
            },
        )
        .is_err());
    }

    // 1. Opening an escalation persists WAITING object and routes to HUMAN_QUEUE (never TRIAGE_QUEUE)
    let req = EscalationRequest {
        work_unit_id: "WU-SPEC-9".to_string(),
        waiting_execution_id: "EX-SPEC-9".to_string(),
        raised_by_node_id: "N-SPEC-1".to_string(),
        origin_type: OriginType::InternalSpec,
        reason_code: EscalationReasonCode::AmbiguousIntent,
        question: "Should timeout retry backoff be exponential or linear?".to_string(),
        correlation_key: "spec-9-backoff".to_string(),
        now: 1_700_000_010,
    };

    let esc =
        EscalationEngine::open_escalation(&store, &queue_store, &req).expect("open escalation");
    assert_eq!(esc.status, EscalationStatus::Waiting);
    assert_eq!(esc.github_label, "vwl:needs-human");
    assert_eq!(
        queue_store.list_queue(QueueKind::HumanQueue).unwrap().len(),
        1
    );
    assert!(queue_store
        .list_queue(QueueKind::TriageQueue)
        .unwrap()
        .is_empty());

    // 2. Duplicate waiting escalation with same correlation_key does NOT spam duplicate question!
    let dedup =
        EscalationEngine::open_escalation(&store, &queue_store, &req).expect("dedup return");
    assert_eq!(dedup.escalation_id, esc.escalation_id);
    assert_eq!(store.list_escalations().unwrap().len(), 1);
    assert_eq!(
        queue_store.list_queue(QueueKind::HumanQueue).unwrap().len(),
        1
    );

    // 2b. Different correlation_key, reason_code, or work_unit_id opens distinct escalation rather than deduplicating
    let distinct = EscalationEngine::open_escalation(
        &store,
        &queue_store,
        &EscalationRequest {
            correlation_key: "different-key".to_string(),
            ..req.clone()
        },
    )
    .expect("distinct escalation");
    assert_ne!(distinct.escalation_id, esc.escalation_id);

    let distinct_reason = EscalationEngine::open_escalation(
        &store,
        &queue_store,
        &EscalationRequest {
            reason_code: EscalationReasonCode::BudgetApproval,
            ..req.clone()
        },
    )
    .expect("distinct reason escalation");
    assert_ne!(distinct_reason.escalation_id, esc.escalation_id);

    let distinct_wu = EscalationEngine::open_escalation(
        &store,
        &queue_store,
        &EscalationRequest {
            work_unit_id: "WU-OTHER".to_string(),
            ..req.clone()
        },
    )
    .expect("distinct work_unit escalation");
    assert_ne!(distinct_wu.escalation_id, esc.escalation_id);

    // 3. Invalid HumanDecision with empty authority or answer is rejected.
    assert!(EscalationEngine::record_decision(
        &store,
        &queue_store,
        &HumanDecisionInput {
            escalation_id: esc.escalation_id.clone(),
            decided_by: "".to_string(),
            answer: "Use exponential".to_string(),
            via_channel: "cli".to_string(),
            promote_as_new_intent: false,
            now: 1_700_000_020,
        },
    )
    .is_err());
    assert!(EscalationEngine::record_decision(
        &store,
        &queue_store,
        &HumanDecisionInput {
            escalation_id: esc.escalation_id.clone(),
            decided_by: "human:trifan".to_string(),
            answer: "  ".to_string(),
            via_channel: "cli".to_string(),
            promote_as_new_intent: false,
            now: 1_700_000_020,
        },
    )
    .is_err());

    // 4. Valid HumanDecision resolves WAITING -> Resolved, returns ResumeToken, and does NOT create Triage item!
    let resolved = EscalationEngine::record_decision(
        &store,
        &queue_store,
        &HumanDecisionInput {
            escalation_id: esc.escalation_id.clone(),
            decided_by: "github:@trifan".to_string(),
            answer: "Use exponential backoff capped at 60s".to_string(),
            via_channel: "github_comment:vwl:needs-human".to_string(),
            promote_as_new_intent: false,
            now: 1_700_000_030,
        },
    )
    .expect("record decision");

    assert_eq!(resolved.escalation.status, EscalationStatus::Resolved);
    assert_eq!(resolved.resume.waiting_execution_id, "EX-SPEC-9");
    assert_eq!(
        resolved.resume.decision.answer,
        "Use exponential backoff capped at 60s"
    );
    assert!(queue_store
        .list_queue(QueueKind::TriageQueue)
        .unwrap()
        .is_empty());
    let hq = queue_store.list_queue(QueueKind::HumanQueue).unwrap();
    assert!(hq
        .iter()
        .any(|i| i.item_id == resolved.escalation.queue_item_id
            && i.status == QueueItemStatus::Processed));

    // After resolution, same (work_unit, reason, correlation_key) can open a fresh escalation cleanly
    let reopened = EscalationEngine::open_escalation(
        &store,
        &queue_store,
        &EscalationRequest {
            now: 1_700_000_050,
            ..req
        },
    )
    .expect("reopen after resolution");
    assert_ne!(reopened.escalation_id, esc.escalation_id);

    // 5. Re-answering an already resolved escalation is blocked (idempotency guard).
    assert!(EscalationEngine::record_decision(
        &store,
        &queue_store,
        &HumanDecisionInput {
            escalation_id: esc.escalation_id.clone(),
            decided_by: "github:@other".to_string(),
            answer: "Overwrite with linear".to_string(),
            via_channel: "cli".to_string(),
            promote_as_new_intent: false,
            now: 1_700_000_040,
        },
    )
    .is_err());
}
