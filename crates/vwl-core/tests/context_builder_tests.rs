use vwl_core::{
    validate_agent_surface_policy, validate_agent_surface_policy_for_role,
    validate_capability_request, ContextBuilder, ContextVisibilityPolicy, EncryptionKeypair,
    ExecutionIdentity, HeldOutTestCase, KeyDomain, KeyEnvelope, LedgerSliceSummary, Mode,
    PdkSession, ProjectDataKey, ProjectionInput, ValidatorRole,
};

fn developer_identity() -> ExecutionIdentity {
    ExecutionIdentity {
        execution_id: "exec-dev-1".to_string(),
        parent_execution_id: None,
        node_id: "node-dev-1".to_string(),
        mode: Mode::Developer,
        validator_role: None,
        project_id: Some("proj-vwl".to_string()),
        started_at: 100,
        signature: "sig-dev-1".to_string(),
    }
}

fn validator_identity(role: ValidatorRole) -> ExecutionIdentity {
    ExecutionIdentity {
        execution_id: format!("exec-val-{:?}", role).to_lowercase(),
        parent_execution_id: None,
        node_id: "node-val-1".to_string(),
        mode: Mode::Validator,
        validator_role: Some(role),
        project_id: Some("proj-vwl".to_string()),
        started_at: 101,
        signature: "sig-val-1".to_string(),
    }
}

fn spec_identity() -> ExecutionIdentity {
    ExecutionIdentity {
        execution_id: "exec-spec-1".to_string(),
        parent_execution_id: None,
        node_id: "node-spec-1".to_string(),
        mode: Mode::SpecWriter,
        validator_role: None,
        project_id: Some("proj-vwl".to_string()),
        started_at: 102,
        signature: "sig-spec-1".to_string(),
    }
}

fn sample_projection_input() -> ProjectionInput {
    let ledger_entries = (1..=25)
        .map(|i| LedgerSliceSummary {
            seq: i,
            event_kind: "WorkUnitSubmitted".to_string(),
            summary: format!("Ledger event {}", i),
        })
        .collect();

    ProjectionInput {
        task_id: "B2-CTX-001".to_string(),
        objective: "Implement bounded ContextBuilder".to_string(),
        acceptance: vec!["cargo test -p vwl-core --test context_builder_tests".to_string()],
        worktree_path: "/tmp/wt/b2-ctx-001".to_string(),
        allowed_doc_paths: vec!["docs/architecture.md".to_string()],
        relevant_files: vec!["crates/vwl-core/src/lib.rs".to_string()],
        ledger_entries,
        held_out_cases: vec![HeldOutTestCase {
            case_id: "HELD-OUT-001".to_string(),
            summary: "Hidden validator regression probe".to_string(),
            command: Some("cargo test --test secret_held_out".to_string()),
        }],
        implementer_chat_log: Some("SECRET_IMPLEMENTER_CHAT_TOKEN".to_string()),
        candidate_sha: Some("deadbeef123456".to_string()),
        receipt_digests: vec!["sha256:receipt001".to_string()],
        org_recovery_key_ref: Some("ORG_RECOVERY_PRIVATE_KEY_REF".to_string()),
        other_node_key_refs: vec!["OTHER_NODE_SIGNING_KEY_REF".to_string()],
    }
}

#[test]
fn test_pdk_session_keeps_key_in_memory_redacts_debug_and_drops_on_revocation_or_expiry() {
    let raw = [0xA5u8; 32];
    let pdk = ProjectDataKey::from_raw("proj-vwl", 3, raw);
    let recipient_kp = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
    let envelope = KeyEnvelope::wrap_pdk(
        &pdk,
        "node-dev-1",
        KeyDomain::NodeEncryption,
        &recipient_kp.public_key_hex(),
    )
    .expect("wrap PDK");

    let session = PdkSession::unwrap_from_envelope(&envelope, &recipient_kp, 3, Some(1000))
        .expect("unwrap session");
    assert!(session.is_active());
    assert_eq!(session.project_id(), "proj-vwl");
    assert_eq!(session.epoch(), 3);

    // Debug output must redact raw key bytes.
    let debug_str = format!("{:?}", session);
    assert!(debug_str.contains("[REDACTED]"));
    assert!(!debug_str.contains("a5a5a5a5"));

    // Active encrypt/decrypt round-trip succeeds before expiry.
    let ct = session
        .encrypt_state(b"ctx-aad", b"bounded-payload", Some(500))
        .expect("encrypt active");
    let pt = session
        .decrypt_state(b"ctx-aad", &ct, Some(999))
        .expect("decrypt before expiry");
    assert_eq!(pt, b"bounded-payload");

    // Expired timestamp blocks usage and invalidates session.
    assert!(session.decrypt_state(b"ctx-aad", &ct, Some(1000)).is_err());

    // Revocation clears key material cleanly.
    let mut revocable = PdkSession::unwrap_from_envelope(&envelope, &recipient_kp, 3, None)
        .expect("unwrap revocable");
    assert!(revocable.is_active());
    revocable.on_revocation();
    assert!(!revocable.is_active());
    assert!(revocable
        .encrypt_state(b"ctx-aad", b"payload", None)
        .is_err());

    // Stale envelope below required minimum epoch is rejected.
    assert!(PdkSession::unwrap_from_envelope(&envelope, &recipient_kp, 4, None).is_err());

    // Epoch advance ignores same/older epoch and invalidates only strictly newer epochs.
    let mut epoch_session = PdkSession::unwrap_from_envelope(&envelope, &recipient_kp, 3, None)
        .expect("unwrap epoch session");
    epoch_session.on_epoch_advance(3);
    assert!(epoch_session.is_active());
    epoch_session.on_epoch_advance(4);
    assert!(!epoch_session.is_active());
    assert!(ContextBuilder::build_projection(
        Some(&epoch_session),
        &developer_identity(),
        &sample_projection_input(),
        &ContextVisibilityPolicy::default(),
    )
    .is_err());
}

#[test]
fn test_context_builder_projects_strictly_role_scoped_bounded_views() {
    let raw = [0x42u8; 32];
    let pdk = ProjectDataKey::from_raw("proj-vwl", 1, raw);
    let session = PdkSession::from_pdk(pdk, None);
    let input = sample_projection_input();
    let policy = ContextVisibilityPolicy::default();

    let dev_proj =
        ContextBuilder::build_projection(Some(&session), &developer_identity(), &input, &policy)
            .expect("developer projection");
    assert_eq!(dev_proj.mode, Mode::Developer);
    assert_eq!(
        dev_proj.worktree_path.as_deref(),
        Some("/tmp/wt/b2-ctx-001")
    );
    assert!(dev_proj.held_out_cases.is_empty());
    assert!(dev_proj.candidate_sha.is_none());
    assert!(dev_proj.receipt_digests.is_empty());
    assert_eq!(dev_proj.ledger_slice.len(), 16);
    assert_eq!(dev_proj.ledger_slice.first().map(|s| s.seq), Some(10));
    assert_eq!(dev_proj.ledger_slice.last().map(|s| s.seq), Some(25));

    let dev_json = serde_json::to_string(&dev_proj).expect("serialize dev projection");
    let dev_md = dev_proj.render_markdown();
    assert!(dev_md.contains("# Task: B2-CTX-001"));
    assert!(dev_md.contains("## Allowed Paths"));
    assert!(!dev_md.contains("## Held-Out Validator Checks"));
    for forbidden in [
        "HELD-OUT-001",
        "secret_held_out",
        "SECRET_IMPLEMENTER_CHAT_TOKEN",
        "ORG_RECOVERY_PRIVATE_KEY_REF",
        "OTHER_NODE_SIGNING_KEY_REF",
        "42424242",
        "deadbeef123456",
        "sha256:receipt001",
    ] {
        assert!(
            !dev_json.contains(forbidden) && !dev_md.contains(forbidden),
            "Developer projection leaked forbidden content: {}",
            forbidden
        );
    }

    // Integration validator receives held-out cases and receipt digests, never implementer chat or keys.
    let val_proj = ContextBuilder::build_projection(
        Some(&session),
        &validator_identity(ValidatorRole::Integration),
        &input,
        &policy,
    )
    .expect("validator projection");
    assert_eq!(val_proj.mode, Mode::Validator);
    assert_eq!(val_proj.held_out_cases.len(), 1);
    assert_eq!(val_proj.candidate_sha.as_deref(), Some("deadbeef123456"));
    assert_eq!(val_proj.receipt_digests, vec!["sha256:receipt001"]);
    let val_json = serde_json::to_string(&val_proj).expect("serialize val projection");
    let val_md = val_proj.render_markdown();
    assert!(val_md.contains("## Held-Out Validator Checks"));
    assert!(val_md.contains("cargo test --test secret_held_out"));
    assert!(!val_json.contains("SECRET_IMPLEMENTER_CHAT_TOKEN"));
    assert!(!val_json.contains("ORG_RECOVERY_PRIVATE_KEY_REF"));
    assert!(!val_json.contains("OTHER_NODE_SIGNING_KEY_REF"));

    // Challenger blind mode omits held-out validator test suite by default.
    let chal_proj = ContextBuilder::build_projection(
        Some(&session),
        &validator_identity(ValidatorRole::Challenger),
        &input,
        &policy,
    )
    .expect("challenger projection");
    assert!(chal_proj.held_out_cases.is_empty());

    // SpecWriter omits worktree, candidate, and held-out cases.
    let spec_proj =
        ContextBuilder::build_projection(Some(&session), &spec_identity(), &input, &policy)
            .expect("spec projection");
    assert!(spec_proj.worktree_path.is_none());
    assert!(spec_proj.held_out_cases.is_empty());
    assert!(spec_proj.candidate_sha.is_none());

    let d_dev = dev_proj.projection_digest();
    let d_val = val_proj.projection_digest();
    assert_eq!(d_dev.len(), 64);
    assert_ne!(d_dev, d_val);
}

#[test]
fn test_agent_surface_policy_blocks_forbidden_paths_and_capabilities() {
    for blocked_path in [
        "",
        ".vwl/identity/node.key",
        ".vwl/nodes/dev-1/signing.key",
        ".vwl/nodes/dev-1/encryption.key",
        ".vwl/nodes/dev-1/custom.key",
        ".vwl/ledger/envelopes/env-001.yaml",
        ".vwl/runtime_ledger/seg-0001.enc",
        "subdir/../.vwl/identity/private.key",
        "./.vwl/runtime_ledger/checkpoint.json",
    ] {
        assert!(
            validate_agent_surface_policy(&[blocked_path]).is_err(),
            "Expected path '{}' to be blocked by agent surface policy",
            blocked_path
        );
    }

    assert!(validate_agent_surface_policy(&[
        "crates/vwl-core/src/lib.rs",
        "docs/architecture.md",
        ".vwl/gates.yaml",
        ".vwl/ledger/tasks/B2-CTX-001.yaml",
        ".vwl/nodes/dev-1/profile.yaml",
    ])
    .is_ok());

    // Role-specific held-out case path check
    for held_out in [
        ".vwl/held_out/tests.yaml",
        "held_out/cases.yaml",
        "tests/held_out/probe.rs",
    ] {
        assert!(
            validate_agent_surface_policy_for_role(&[held_out], Mode::Developer, None).is_err()
        );
    }
    assert!(validate_agent_surface_policy_for_role(
        &[".vwl/held_out/tests.yaml"],
        Mode::Validator,
        Some(ValidatorRole::Integration)
    )
    .is_ok());

    // Overlapping doc + relevant file deduplicates allowed_files cleanly and preserves exact max ledger slice
    let mut dup_input = sample_projection_input();
    dup_input
        .relevant_files
        .push("docs/architecture.md".to_string());
    let exact_policy = ContextVisibilityPolicy {
        max_ledger_entries: dup_input.ledger_entries.len(),
        ..ContextVisibilityPolicy::default()
    };
    let dedup_proj =
        ContextBuilder::build_projection(None, &developer_identity(), &dup_input, &exact_policy)
            .expect("dedup projection");
    assert_eq!(
        dedup_proj.allowed_files,
        vec![
            "docs/architecture.md".to_string(),
            "crates/vwl-core/src/lib.rs".to_string()
        ]
    );
    assert_eq!(
        dedup_proj.ledger_slice.len(),
        dup_input.ledger_entries.len()
    );

    // Forbidden capability requests must fail closed.
    for blocked_cap in [
        "raw_pdk",
        "org_recovery_key",
        "node_private_key",
        "wallet_private_key",
        "full_decrypted_ledger",
        "held_out_cases",
    ] {
        assert!(
            validate_capability_request(blocked_cap).is_err(),
            "Expected capability '{}' to be denied",
            blocked_cap
        );
    }
    assert!(validate_capability_request("bounded_task_context").is_ok());
    assert!(validate_capability_request("allowed_docs").is_ok());

    // ContextBuilder rejects forbidden path injection inside ProjectionInput.
    let mut bad_input = sample_projection_input();
    bad_input
        .relevant_files
        .push(".vwl/nodes/dev-1/signing.key".to_string());
    assert!(ContextBuilder::build_projection(
        None,
        &developer_identity(),
        &bad_input,
        &ContextVisibilityPolicy::default(),
    )
    .is_err());
}
