use std::fs;
use tempfile::tempdir;
use vwl_core::autonomy::{
    AutonomyStore, GithubEventIngress, GithubIntakeEvent, GithubIntakeOutcome, LocalAutonomyMode,
    NodeRunner,
};
use vwl_core::{
    AutonomyMode, ClaimLeaseStore, DoctorEngine, DoctorStatus, EscalationEngine,
    EscalationReasonCode, EscalationRequest, EscalationStore, ExistingGithubResource,
    ExistingGithubState, GitHubPrincipal, InitOptions, InitPipeline, Mode, NodeRegistryStore,
    ObjectKind, ObjectProvenance, OriginType, ProjectBindings, QueueKind, SlotKind, TypedQueueItem,
    TypedQueueStore, ValidatorRole,
};

fn setup_repo_with_init(dir: &std::path::Path, now: u64) {
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "auto@vwl.local"][..],
        &["config", "user.name", "VWL Auto"][..],
    ] {
        std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
    }
    fs::write(dir.join("README.md"), "# Auto\n").unwrap();
    std::process::Command::new("git")
        .args(["add", "."])
        .current_dir(dir)
        .output()
        .unwrap();
    std::process::Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(dir)
        .output()
        .unwrap();

    InitPipeline::run(
        dir,
        &InitOptions {
            org_name: Some("horia-ai".to_string()),
            repo_name: Some("vwl-auto".to_string()),
            principal: GitHubPrincipal {
                github_user_id: 1,
                login: "horia-maintainer".to_string(),
                role: "ADMIN".to_string(),
                recorded_at: now,
            },
            autonomy_mode: AutonomyMode::Assisted,
            force: false,
            install_hooks: true,
            now,
        },
    )
    .unwrap();
}

#[test]
fn test_multi_node_single_host_autonomy_decoupled_from_eligibility_and_cas_convergence() {
    let temp = tempdir().unwrap();
    let repo_root = temp.path();
    let now = 1_735_300_000u64;
    setup_repo_with_init(repo_root, now);

    // Register second concurrent Developer node N102 on same host alongside N101
    let registry = NodeRegistryStore::new(repo_root);
    let n101 = registry
        .list_nodes()
        .unwrap()
        .into_iter()
        .find(|n| n.alias == "N101")
        .unwrap();
    let n102 = registry
        .register_node(
            "N102",
            Mode::Developer,
            vec![],
            "Second Dev Node",
            None,
            now + 1,
        )
        .unwrap();

    // Seed one WorkQueue item
    let queues = TypedQueueStore::new(repo_root);
    let item = TypedQueueItem::new(
        "Q-WORK-100",
        QueueKind::WorkQueue,
        ObjectKind::WorkUnit,
        "dedup-wu-100",
        ObjectProvenance::new(
            OriginType::InternalSpec,
            "spec-writer",
            None,
            None,
            "corr-100",
            "WU-AUTO-100",
        )
        .unwrap(),
        ".vwl/ledger/tasks/WU-AUTO-100.yaml",
        now + 2,
    )
    .unwrap();
    queues.enqueue(&item).unwrap();

    // 1. Paused node does not claim, yet cryptographic NodeProfile eligibility stays valid
    AutonomyStore::set_mode(repo_root, &n101.node_id, LocalAutonomyMode::Paused, now + 3).unwrap();
    assert!(n101.verify().unwrap());
    let paused_res = NodeRunner::run_tick(repo_root, "N101", false, now + 4).unwrap();
    assert!(!paused_res.executed);
    assert_eq!(paused_res.reason, "NODE_PAUSED");
    assert!(paused_res.claimed_slot.is_none());

    // 2. Manual mode skips idle autonomous tick, but manual shorthand (force_manual_step=true) claims same CAS pipeline
    AutonomyStore::set_mode(repo_root, &n101.node_id, LocalAutonomyMode::Manual, now + 5).unwrap();
    let manual_idle = NodeRunner::run_tick(repo_root, "N101", false, now + 6).unwrap();
    assert!(!manual_idle.executed);
    assert_eq!(manual_idle.reason, "NODE_MANUAL_MODE");

    // Switch N101 & N102 to Autonomous: N101 claims Q-WORK-100 cleanly with fence=1, N102 gets zero duplicate claim
    AutonomyStore::set_mode(
        repo_root,
        &n101.node_id,
        LocalAutonomyMode::Autonomous,
        now + 7,
    )
    .unwrap();
    AutonomyStore::set_mode(
        repo_root,
        &n102.node_id,
        LocalAutonomyMode::Autonomous,
        now + 7,
    )
    .unwrap();

    let first_claim = NodeRunner::run_tick(repo_root, "N101", false, now + 8).unwrap();
    assert!(first_claim.executed);
    assert_eq!(first_claim.claimed_slot.as_deref(), Some("WU-AUTO-100"));
    assert_eq!(first_claim.fencing_token, Some(1));
    assert!(first_claim.execution_id.is_some());

    // Second autonomous node on same host cannot double-claim WU-AUTO-100
    let second_claim = NodeRunner::run_tick(repo_root, "N102", false, now + 9).unwrap();
    assert!(!second_claim.executed);
    assert!(second_claim.claimed_slot.is_none());
}

#[test]
fn test_webhook_poll_dedup_self_loop_prevention_escalation_resume_and_doctor_drift() {
    let temp = tempdir().unwrap();
    let repo_root = temp.path();
    let now = 1_735_300_100u64;
    setup_repo_with_init(repo_root, now);

    // 1. Webhook + Poller duplicate events dedup cleanly
    let ev1 = GithubIntakeEvent {
        delivery_id: "deliv-issue-42-open".to_string(),
        source: "webhook".to_string(),
        repo: "horia-ai/vwl".to_string(),
        issue_number: 42,
        title: "Add caching".to_string(),
        body: "Needs deterministic cache test".to_string(),
        author: "contributor".to_string(),
        author_is_vwl_bot: false,
        has_vwl_marker: false,
        has_needs_human_label: false,
        derived_intent: false,
        received_at: now + 1,
    };
    assert_eq!(
        GithubEventIngress::process(repo_root, &ev1).unwrap(),
        GithubIntakeOutcome::AcceptedToTriage
    );

    let mut poll_dup = ev1.clone();
    poll_dup.source = "poller".to_string();
    assert_eq!(
        GithubEventIngress::process(repo_root, &poll_dup).unwrap(),
        GithubIntakeOutcome::IgnoredDuplicate
    );

    // 2. VWL-posted bot comment / issue with VWL marker NEVER loops back into TriageQueue
    let bot_comment = GithubIntakeEvent {
        delivery_id: "deliv-bot-comment-42".to_string(),
        source: "webhook".to_string(),
        repo: "horia-ai/vwl".to_string(),
        issue_number: 42,
        title: "[VWL] Status Update".to_string(),
        body: "<!-- vwl-projection -->\nStatus: IMPLEMENTING".to_string(),
        author: "vwl-bot".to_string(),
        author_is_vwl_bot: true,
        has_vwl_marker: true,
        has_needs_human_label: false,
        derived_intent: false,
        received_at: now + 2,
    };
    assert_eq!(
        GithubEventIngress::process(repo_root, &bot_comment).unwrap(),
        GithubIntakeOutcome::IgnoredSelfLoop
    );

    // Explicit DerivedIntent promotion allows bot issue/comment into TriageQueue
    let mut derived = bot_comment.clone();
    derived.delivery_id = "deliv-bot-derived-42".to_string();
    derived.derived_intent = true;
    assert_eq!(
        GithubEventIngress::process(repo_root, &derived).unwrap(),
        GithubIntakeOutcome::AcceptedToTriage
    );

    // 3. Human comment on vwl:needs-human escalation resumes Escalation -> ResumeToken cleanly
    let queues = TypedQueueStore::new(repo_root);
    let esc_store = EscalationStore::new(repo_root);
    let _esc = EscalationEngine::open_escalation(
        &esc_store,
        &queues,
        &EscalationRequest {
            work_unit_id: "WU-42".to_string(),
            waiting_execution_id: "exec-triage-42".to_string(),
            raised_by_node_id: "node-triage".to_string(),
            origin_type: OriginType::ExternalHuman,
            reason_code: EscalationReasonCode::AmbiguousIntent,
            question: "Which cache TTL in seconds?".to_string(),
            correlation_key: "horia-ai/vwl#42".to_string(),
            now: now + 3,
        },
    )
    .unwrap();

    let human_reply = GithubIntakeEvent {
        delivery_id: "deliv-human-answer-42".to_string(),
        source: "poller".to_string(),
        repo: "horia-ai/vwl".to_string(),
        issue_number: 42,
        title: "RE: Cache TTL".to_string(),
        body: "Use 300s TTL".to_string(),
        author: "horia-maintainer".to_string(),
        author_is_vwl_bot: false,
        has_vwl_marker: false,
        has_needs_human_label: true,
        derived_intent: false,
        received_at: now + 4,
    };
    assert_eq!(
        GithubEventIngress::process(repo_root, &human_reply).unwrap(),
        GithubIntakeOutcome::EscalationResumed
    );

    // 4. Projection drift surfaced by DoctorEngine + github_projection_is_authority=true fails readiness
    let drifted = ExistingGithubState {
        resources: vec![ExistingGithubResource {
            resource_kind: "ruleset".to_string(),
            name: "VWL Verification Gates".to_string(),
            spec: "manual-conflict".to_string(),
            managed_by_vwl: false,
            compatible: false,
        }],
    };
    drifted.save(repo_root).unwrap();
    let doc_drifted = DoctorEngine::check(repo_root, now + 5).unwrap();
    assert!(doc_drifted
        .warnings
        .iter()
        .any(|w| w.contains("PROJECTION_DRIFT_WARNING")));

    let mut bindings = ProjectBindings::load(repo_root).unwrap();
    bindings.github_projection_is_authority = true;
    bindings.save(repo_root).unwrap();
    let doc_bad_auth = DoctorEngine::check(repo_root, now + 6).unwrap();
    assert_eq!(doc_bad_auth.status, DoctorStatus::NotReady);
}

#[test]
fn test_autonomy_edge_cases_validator_queues_and_ingress_guards() {
    let temp = tempdir().unwrap();
    let repo_root = temp.path();
    let now = 1_735_300_200u64;
    setup_repo_with_init(repo_root, now);

    let registry = NodeRegistryStore::new(repo_root);
    let n101 = registry
        .list_nodes()
        .unwrap()
        .into_iter()
        .find(|n| n.alias == "N101")
        .unwrap();
    let val_node = registry
        .register_node(
            "VAL1",
            Mode::Validator,
            vec![ValidatorRole::Integration],
            "Validator Node",
            None,
            now + 1,
        )
        .unwrap();

    // Unknown selector fails cleanly; N101 looked up by exact node_id + force_manual_step=true works in Manual mode
    assert!(NodeRunner::run_tick(repo_root, "NONEXISTENT", false, now + 2).is_err());

    let queues = TypedQueueStore::new(repo_root);
    let leases = ClaimLeaseStore::new(repo_root);

    queues
        .enqueue(
            &TypedQueueItem::new(
                "Q-WORK-MANUAL",
                QueueKind::WorkQueue,
                ObjectKind::WorkUnit,
                "dedup-manual",
                ObjectProvenance::new(
                    OriginType::InternalSpec,
                    "spec",
                    None,
                    None,
                    "corr-m",
                    "WU-MANUAL-1",
                )
                .unwrap(),
                ".vwl/ledger/tasks/WU-MANUAL-1.yaml",
                now + 2,
            )
            .unwrap(),
        )
        .unwrap();

    AutonomyStore::set_mode(repo_root, &n101.node_id, LocalAutonomyMode::Manual, now + 2).unwrap();
    let forced = NodeRunner::run_tick(repo_root, &n101.node_id, true, now + 3).unwrap();
    assert!(forced.executed);
    assert_eq!(forced.claimed_slot.as_deref(), Some("WU-MANUAL-1"));
    assert_eq!(
        leases.get_lease("WU-MANUAL-1").unwrap().unwrap().slot_kind,
        SlotKind::WorkUnit
    );

    // Validator claims ValidationQueue with ValidationSlot and TriageQueue with TriageSlot
    AutonomyStore::set_mode(
        repo_root,
        &val_node.node_id,
        LocalAutonomyMode::Autonomous,
        now + 4,
    )
    .unwrap();
    queues
        .enqueue(
            &TypedQueueItem::new(
                "Q-VAL-1",
                QueueKind::ValidationQueue,
                ObjectKind::Candidate,
                "dedup-val-1",
                ObjectProvenance::new(
                    OriginType::InternalDeveloper,
                    "dev",
                    None,
                    None,
                    "corr-v",
                    "CAND-VAL-1",
                )
                .unwrap(),
                ".vwl/ledger/executions/EX-1.yaml",
                now + 4,
            )
            .unwrap(),
        )
        .unwrap();
    queues
        .enqueue(
            &TypedQueueItem::new(
                "Q-TRI-1",
                QueueKind::TriageQueue,
                ObjectKind::IssueIntake,
                "dedup-tri-1",
                ObjectProvenance::new(
                    OriginType::ExternalHuman,
                    "github:webhook",
                    None,
                    None,
                    "corr-t",
                    "TRI-1",
                )
                .unwrap(),
                "github://horia-ai/vwl/issues/9",
                now + 5,
            )
            .unwrap(),
        )
        .unwrap();

    let v_res = NodeRunner::run_tick(repo_root, &val_node.node_id, false, now + 6).unwrap();
    assert_eq!(v_res.claimed_slot.as_deref(), Some("CAND-VAL-1"));
    assert_eq!(
        leases.get_lease("CAND-VAL-1").unwrap().unwrap().slot_kind,
        SlotKind::ValidationSlot
    );

    let t_res = NodeRunner::run_tick(repo_root, "VAL1", false, now + 7).unwrap();
    assert_eq!(t_res.claimed_slot.as_deref(), Some("TRI-1"));
    assert_eq!(
        leases.get_lease("TRI-1").unwrap().unwrap().slot_kind,
        SlotKind::TriageSlot
    );

    // GithubEventIngress validation and self-loop edge cases
    let mut bad_deliv = GithubIntakeEvent {
        delivery_id: "   ".to_string(),
        source: "webhook".to_string(),
        repo: "horia-ai/vwl".to_string(),
        issue_number: 50,
        title: "t".to_string(),
        body: "b".to_string(),
        author: "u".to_string(),
        author_is_vwl_bot: false,
        has_vwl_marker: false,
        has_needs_human_label: false,
        derived_intent: false,
        received_at: now + 8,
    };
    assert!(GithubEventIngress::process(repo_root, &bad_deliv).is_err());
    bad_deliv.delivery_id = "ok-deliv".to_string();
    bad_deliv.repo = " ".to_string();
    assert!(GithubEventIngress::process(repo_root, &bad_deliv).is_err());

    let mut only_marker = bad_deliv.clone();
    only_marker.repo = "horia-ai/vwl".to_string();
    only_marker.delivery_id = "only-marker".to_string();
    only_marker.has_vwl_marker = true;
    assert_eq!(
        GithubEventIngress::process(repo_root, &only_marker).unwrap(),
        GithubIntakeOutcome::IgnoredSelfLoop
    );

    let mut only_body_comment = only_marker.clone();
    only_body_comment.delivery_id = "only-body-comment".to_string();
    only_body_comment.has_vwl_marker = false;
    only_body_comment.body = "hi <!-- vwl-note -->".to_string();
    assert_eq!(
        GithubEventIngress::process(repo_root, &only_body_comment).unwrap(),
        GithubIntakeOutcome::IgnoredSelfLoop
    );

    let mut bot_with_needs_human = only_marker.clone();
    bot_with_needs_human.delivery_id = "only-bot-needs-human".to_string();
    bot_with_needs_human.has_vwl_marker = false;
    bot_with_needs_human.author_is_vwl_bot = true;
    bot_with_needs_human.has_needs_human_label = true;
    assert_eq!(
        GithubEventIngress::process(repo_root, &bot_with_needs_human).unwrap(),
        GithubIntakeOutcome::IgnoredSelfLoop
    );

    // Correlation key matching across two waiting escalations
    let esc_store = EscalationStore::new(repo_root);
    let esc_99 = EscalationEngine::open_escalation(
        &esc_store,
        &queues,
        &EscalationRequest {
            work_unit_id: "WU-99".to_string(),
            waiting_execution_id: "exec-99".to_string(),
            raised_by_node_id: "node-triage".to_string(),
            origin_type: OriginType::ExternalHuman,
            reason_code: EscalationReasonCode::AmbiguousIntent,
            question: "Scope 99?".to_string(),
            correlation_key: "horia-ai/vwl#99".to_string(),
            now: now + 9,
        },
    )
    .unwrap();
    let esc_51 = EscalationEngine::open_escalation(
        &esc_store,
        &queues,
        &EscalationRequest {
            work_unit_id: "WU-51".to_string(),
            waiting_execution_id: "exec-51".to_string(),
            raised_by_node_id: "node-triage".to_string(),
            origin_type: OriginType::ExternalHuman,
            reason_code: EscalationReasonCode::AmbiguousIntent,
            question: "Scope 51?".to_string(),
            correlation_key: "horia-ai/vwl#51".to_string(),
            now: now + 10,
        },
    )
    .unwrap();

    // Comment without needs-human label does not resume waiting escalation; goes to triage
    let no_label = GithubIntakeEvent {
        delivery_id: "human-51-no-label".to_string(),
        source: "webhook".to_string(),
        repo: "horia-ai/vwl".to_string(),
        issue_number: 51,
        title: "reply".to_string(),
        body: "Clarification".to_string(),
        author: "maintainer".to_string(),
        author_is_vwl_bot: false,
        has_vwl_marker: false,
        has_needs_human_label: false,
        derived_intent: false,
        received_at: now + 11,
    };
    assert_eq!(
        GithubEventIngress::process(repo_root, &no_label).unwrap(),
        GithubIntakeOutcome::AcceptedToTriage
    );

    // Comment WITH needs-human label resumes esc_51 only, leaving esc_99 waiting, and writes dedup marker under .vwl/ledger/github_events
    let mut with_label = no_label;
    with_label.delivery_id = "human-51-with-label".to_string();
    with_label.has_needs_human_label = true;
    with_label.received_at = now + 12;
    assert_eq!(
        GithubEventIngress::process(repo_root, &with_label).unwrap(),
        GithubIntakeOutcome::EscalationResumed
    );
    let updated_99 = esc_store
        .get_escalation(&esc_99.escalation_id)
        .unwrap()
        .unwrap();
    let updated_51 = esc_store
        .get_escalation(&esc_51.escalation_id)
        .unwrap()
        .unwrap();
    assert_eq!(updated_99.status, vwl_core::EscalationStatus::Waiting);
    assert_eq!(updated_51.status, vwl_core::EscalationStatus::Resolved);
    let dedup_files: Vec<_> = fs::read_dir(repo_root.join(".vwl/ledger/github_events"))
        .unwrap()
        .collect();
    assert_eq!(dedup_files.len(), 2);
}
