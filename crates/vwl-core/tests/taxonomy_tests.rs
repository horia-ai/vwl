use tempfile::tempdir;
use vwl_core::taxonomy::{
    ExecutionIdentity, Mode, NodeProfile, NodeRegistryStore, NodeResolutionRequest, ScopeHierarchy,
    ValidatorRole,
};
use vwl_core::NodeKeypair;

#[test]
fn test_mode_role_and_scope_validation() {
    assert_eq!(Mode::from_str_flexible("dev").unwrap(), Mode::Developer);
    assert_eq!(
        Mode::from_str_flexible("spec_writer").unwrap(),
        Mode::SpecWriter
    );
    assert_eq!(
        Mode::from_str_flexible("verifier").unwrap(),
        Mode::Validator
    );
    assert_eq!(Mode::Developer.to_string(), "developer");
    assert_eq!(Mode::SpecWriter.to_string(), "spec_writer");
    assert_eq!(Mode::Validator.to_string(), "validator");
    assert!(Mode::from_str_flexible("unknown_mode").is_err());

    for (raw, expected, label) in [
        ("triage", ValidatorRole::Triage, "triage"),
        ("regression", ValidatorRole::Regression, "regression"),
        ("integration", ValidatorRole::Integration, "integration"),
        ("spec-drift", ValidatorRole::SpecDrift, "spec_drift"),
        ("security", ValidatorRole::Security, "security"),
        ("challenger", ValidatorRole::Challenger, "challenger"),
    ] {
        let parsed = ValidatorRole::from_str_flexible(raw).unwrap();
        assert_eq!(parsed, expected);
        assert_eq!(parsed.as_str(), label);
        assert_eq!(parsed.to_string(), label);
    }
    assert!(ValidatorRole::from_str_flexible("bad_role").is_err());
    assert_eq!(ValidatorRole::all().len(), 6);

    let scope = ScopeHierarchy::new("horia-ai", "horia-ai/vwl", "proj-core").unwrap();
    assert_eq!(scope.canonical_key(), "horia-ai/horia-ai/vwl/proj-core");
    assert!(ScopeHierarchy::new("", "repo", "proj").is_err());
    assert!(ScopeHierarchy::new("org", "repo", "  ").is_err());
}

#[test]
fn test_multi_node_coexistence_and_no_silent_guessing() {
    let dir = tempdir().unwrap();
    let store = NodeRegistryStore::new(dir.path());

    // Register multiple distinct Nodes on same host
    let n101 = store
        .register_node(
            "N101",
            Mode::Developer,
            vec![],
            "Dev Node 1",
            Some("host-a".to_string()),
            1700000001,
        )
        .unwrap();
    let n102 = store
        .register_node(
            "N102",
            Mode::Developer,
            vec![],
            "Dev Node 2",
            Some("host-a".to_string()),
            1700000002,
        )
        .unwrap();
    let n201 = store
        .register_node(
            "N201",
            Mode::Validator,
            vec![
                ValidatorRole::Triage,
                ValidatorRole::Regression,
                ValidatorRole::Challenger,
            ],
            "Validator Node 1",
            Some("host-a".to_string()),
            1700000003,
        )
        .unwrap();
    let n301 = store
        .register_node(
            "N301",
            Mode::SpecWriter,
            vec![],
            "SpecWriter Node 1",
            Some("host-a".to_string()),
            1700000004,
        )
        .unwrap();

    assert_ne!(n101.node_id, n102.node_id);
    assert_ne!(n101.encryption_public_key, n201.encryption_public_key);
    assert!(n101.verify().unwrap());
    assert!(n201.verify().unwrap());
    assert!(n301.verify().unwrap());

    // Duplicate alias rejected
    assert!(store
        .register_node("N101", Mode::Developer, vec![], "Dup", None, 1700000005)
        .is_err());

    // Non-validator cannot declare validator specialization roles
    assert!(store
        .register_node(
            "BAD",
            Mode::Developer,
            vec![ValidatorRole::Triage],
            "Bad",
            None,
            1700000006
        )
        .is_err());

    // Strict NodeResolutionPolicy:
    // 1. Multiple Developer nodes -> omit --node MUST fail (no silent guessing)
    let ambig = store.resolve_node(&NodeResolutionRequest::new(None, Mode::Developer, None));
    assert!(ambig.is_err());

    // 2. Explicit alias/node selects exact node
    let resolved_102 = store
        .resolve_node(&NodeResolutionRequest::new(
            Some("N102".to_string()),
            Mode::Developer,
            None,
        ))
        .unwrap();
    assert_eq!(resolved_102.node_id, n102.node_id);

    // 3. Single SpecWriter node -> deterministic selection when omitted
    let resolved_301 = store
        .resolve_node(&NodeResolutionRequest::new(None, Mode::SpecWriter, None))
        .unwrap();
    assert_eq!(resolved_301.alias, "N301");

    // 4. ValidatorRole capability enforcement
    assert!(store
        .resolve_node(&NodeResolutionRequest::new(
            Some("N201".to_string()),
            Mode::Validator,
            Some(ValidatorRole::Security),
        ))
        .is_err());
    assert!(store
        .resolve_node(&NodeResolutionRequest::new(
            Some("N201".to_string()),
            Mode::Validator,
            Some(ValidatorRole::Triage),
        ))
        .is_ok());

    // 5. Mode mismatch with explicit node rejected
    assert!(store
        .resolve_node(&NodeResolutionRequest::new(
            Some("N101".to_string()),
            Mode::Validator,
            Some(ValidatorRole::Triage),
        ))
        .is_err());
}

#[test]
fn test_execution_identity_minting_persistence_and_verification() {
    let dir = tempdir().unwrap();
    let store = NodeRegistryStore::new(dir.path());

    let n101 = store
        .register_node("N101", Mode::Developer, vec![], "Dev", None, 1700000001)
        .unwrap();
    let n201 = store
        .register_node(
            "N201",
            Mode::Validator,
            vec![ValidatorRole::Triage, ValidatorRole::Challenger],
            "Val",
            None,
            1700000002,
        )
        .unwrap();

    let ex_root = store
        .mint_execution(
            &NodeResolutionRequest::new(
                Some("N201".to_string()),
                Mode::Validator,
                Some(ValidatorRole::Triage),
            ),
            None,
            Some("horia-ai/vwl".to_string()),
            1700000100,
        )
        .unwrap();
    assert!(ex_root.execution_id.starts_with("EX-"));
    assert_eq!(ex_root.node_id, n201.node_id);
    assert_eq!(ex_root.validator_role, Some(ValidatorRole::Triage));
    assert!(ex_root.verify(&n201.signing_public_key).unwrap());

    // Subagent execution keeps parent_execution_id
    let ex_child = store
        .mint_execution(
            &NodeResolutionRequest::new(Some("N101".to_string()), Mode::Developer, None),
            Some(ex_root.execution_id.clone()),
            Some("horia-ai/vwl".to_string()),
            1700000101,
        )
        .unwrap();
    assert_eq!(
        ex_child.parent_execution_id.as_deref(),
        Some(ex_root.execution_id.as_str())
    );
    assert!(ex_child.verify(&n101.signing_public_key).unwrap());
    assert!(!ex_child.verify(&n201.signing_public_key).unwrap());

    // Tampering any field of ExecutionIdentity invalidates signature
    let mut tampered_exec = ex_root.clone();
    tampered_exec.validator_role = Some(ValidatorRole::Challenger);
    assert!(!tampered_exec.verify(&n201.signing_public_key).unwrap());

    // Persisted in .vwl/ledger/executions/
    let loaded = store.get_execution(&ex_child.execution_id).unwrap();
    assert_eq!(loaded, ex_child);
    assert_eq!(store.list_executions().unwrap().len(), 2);

    // Direct invalid ExecutionIdentity construction rejected
    let kp = NodeKeypair::generate();
    let invalid_validator = ExecutionIdentity::mint(
        &n201, &kp, None, // missing ValidatorRole
        None, None, 1700000102,
    );
    assert!(invalid_validator.is_err());

    let mut tampered = NodeProfile::new(
        &kp,
        "enc_pub",
        "N999",
        Mode::Developer,
        vec![],
        "TamperTest",
        None,
        1700000103,
    )
    .unwrap();
    tampered.mode = Mode::Validator;
    assert!(!tampered.verify().unwrap());

    // Legacy .vwl/identity/ fallback resolves and loads keypair
    let legacy_dir = tempdir().unwrap();
    let id_dir = legacy_dir.path().join(".vwl").join("identity");
    std::fs::create_dir_all(&id_dir).unwrap();
    let legacy_kp = NodeKeypair::generate();
    let legacy_cred = vwl_core::NodeCredential::new(&legacy_kp, "developer", "Legacy", 1700000200);
    std::fs::write(id_dir.join("node.key"), legacy_kp.to_hex()).unwrap();
    std::fs::write(
        id_dir.join("credential.yaml"),
        serde_yaml::to_string(&legacy_cred).unwrap(),
    )
    .unwrap();
    let legacy_store = NodeRegistryStore::new(legacy_dir.path());
    let resolved_legacy = legacy_store
        .resolve_node(&NodeResolutionRequest::new(None, Mode::Developer, None))
        .unwrap();
    assert_eq!(resolved_legacy.node_id, legacy_cred.node_id);
    assert!(legacy_store.load_keypair(&legacy_cred.node_id).is_ok());
    // 0 eligible nodes -> explicit Err
    assert!(legacy_store
        .resolve_node(&NodeResolutionRequest::new(None, Mode::SpecWriter, None))
        .is_err());
    assert!(legacy_store.load_keypair("node-wrong-id").is_err());
}
