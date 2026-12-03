use tempfile::tempdir;
use vwl_core::{
    assert_signing_and_encryption_domain_separation, AutonomyMode, DoctorEngine, DoctorStatus,
    EncryptionKeypair, ExistingGithubResource, ExistingGithubState, GitHubPrincipal,
    GithubIacPlanner, IacDisposition, InitOptions, InitPipeline, KeyDomain, KeyEnvelopeRecipient,
    NodeKeypair, PdkEpochManager, ProjectDataKey,
};

#[test]
fn test_multi_node_key_envelope_rotation_revocation_and_org_recovery_drill() {
    let temp = tempdir().unwrap();
    let repo_root = temp.path();

    let signer_kp = NodeKeypair::generate();
    let org_recovery_kp = EncryptionKeypair::generate(KeyDomain::OrgRecovery);
    let node_a_kp = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
    let node_b_kp = EncryptionKeypair::generate(KeyDomain::NodeEncryption);

    // 1. Domain separation verification (signing keypair vs encryption keypair, and domain check)
    assert!(assert_signing_and_encryption_domain_separation(&signer_kp, &node_a_kp).is_ok());
    assert!(assert_signing_and_encryption_domain_separation(&signer_kp, &org_recovery_kp).is_err());

    // 2. Epoch 1 distribution across Node A, Node B, and OrgRecovery over Git ledger
    let pdk_e1 = ProjectDataKey::generate("proj-m0-crypto", 1);
    let recipients_e1 = vec![
        KeyEnvelopeRecipient {
            recipient_id: "node-a".to_string(),
            domain: KeyDomain::NodeEncryption,
            pubkey_hex: node_a_kp.public_key_hex(),
        },
        KeyEnvelopeRecipient {
            recipient_id: "node-b".to_string(),
            domain: KeyDomain::NodeEncryption,
            pubkey_hex: node_b_kp.public_key_hex(),
        },
    ];
    let dist_e1 = PdkEpochManager::distribute_envelopes(
        repo_root,
        &pdk_e1,
        &recipients_e1,
        &org_recovery_kp.public_key_hex(),
        &signer_kp,
    )
    .expect("distribute epoch 1 envelopes");
    assert_eq!(dist_e1.len(), 3); // node-a, node-b, org-recovery

    // Encrypt historical segment under Epoch 1
    let seg_e1 = pdk_e1
        .encrypt_bytes(
            b"proj-m0-crypto:e1",
            b"confidential epoch-1 workunit record",
        )
        .expect("encrypt epoch 1");

    // Both Node A and Node B can unwrap Epoch 1 & decrypt
    let unwrapped_b_e1 =
        PdkEpochManager::unwrap_for_node(repo_root, "proj-m0-crypto", 1, "node-b", &node_b_kp)
            .expect("node-b unwrap e1");
    assert_eq!(
        unwrapped_b_e1
            .decrypt_bytes(b"proj-m0-crypto:e1", &seg_e1)
            .unwrap(),
        b"confidential epoch-1 workunit record"
    );

    // 3. Rotate Epoch 1 -> Epoch 2, revoking node-b
    let (pdk_e2, rotation) = PdkEpochManager::rotate_epoch(
        repo_root,
        "proj-m0-crypto",
        &pdk_e1,
        &[KeyEnvelopeRecipient {
            recipient_id: "node-a".to_string(),
            domain: KeyDomain::NodeEncryption,
            pubkey_hex: node_a_kp.public_key_hex(),
        }],
        &["node-b".to_string()],
        &org_recovery_kp.public_key_hex(),
        "node-admin",
        &signer_kp,
        1_735_100_000,
    )
    .expect("rotate to epoch 2");
    assert_eq!(pdk_e2.epoch(), 2);
    assert_eq!(rotation.previous_epoch, 1);
    assert_eq!(rotation.new_epoch, 2);
    assert_eq!(rotation.revoked_recipients, vec!["node-b".to_string()]);
    assert!(repo_root.join(".vwl/ledger/epochs").exists());

    let seg_e2 = pdk_e2
        .encrypt_bytes(b"proj-m0-crypto:e2", b"secret epoch-2 artifact")
        .expect("encrypt epoch 2");

    // Node A can unwrap Epoch 2 & decrypt seg_e2
    let unwrapped_a_e2 =
        PdkEpochManager::unwrap_for_node(repo_root, "proj-m0-crypto", 2, "node-a", &node_a_kp)
            .expect("node-a unwrap e2");
    assert_eq!(
        unwrapped_a_e2
            .decrypt_bytes(b"proj-m0-crypto:e2", &seg_e2)
            .unwrap(),
        b"secret epoch-2 artifact"
    );

    // Revoked Node B MUST still decrypt Epoch 1 ONLY and fail to unwrap/decrypt Epoch 2
    assert!(
        PdkEpochManager::unwrap_for_node(repo_root, "proj-m0-crypto", 1, "node-b", &node_b_kp)
            .is_ok()
    );
    assert!(
        PdkEpochManager::unwrap_for_node(repo_root, "proj-m0-crypto", 2, "node-b", &node_b_kp)
            .is_err()
    );

    // 4. Key-loss recovery drill: Node A loses keypair, generates replacement, OrgRecovery re-wraps Epoch 2
    let node_a_replacement = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
    let recovered_env = PdkEpochManager::recover_with_org_key(
        repo_root,
        "proj-m0-crypto",
        2,
        "node-a",
        &node_a_replacement.public_key_hex(),
        &org_recovery_kp,
        &signer_kp,
    )
    .expect("org recovery drill");
    assert_eq!(recovered_env.recipient_id, "node-a");

    let unwrapped_recovered = PdkEpochManager::unwrap_for_node(
        repo_root,
        "proj-m0-crypto",
        2,
        "node-a",
        &node_a_replacement,
    )
    .expect("recovered node-a unwrap e2");
    assert_eq!(
        unwrapped_recovered
            .decrypt_bytes(b"proj-m0-crypto:e2", &seg_e2)
            .unwrap(),
        b"secret epoch-2 artifact"
    );
}

#[test]
fn test_declarative_github_iac_plan_apply_classifications_and_non_destructive_conflict() {
    let temp = tempdir().unwrap();
    let repo_root = temp.path();

    std::process::Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(repo_root)
        .output()
        .unwrap();
    std::process::Command::new("git")
        .args(["config", "user.email", "iac@vwl.local"])
        .current_dir(repo_root)
        .output()
        .unwrap();
    std::process::Command::new("git")
        .args(["config", "user.name", "VWL IaC"])
        .current_dir(repo_root)
        .output()
        .unwrap();
    std::fs::write(repo_root.join("README.md"), "# IaC\n").unwrap();
    std::process::Command::new("git")
        .args(["add", "."])
        .current_dir(repo_root)
        .output()
        .unwrap();
    std::process::Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(repo_root)
        .output()
        .unwrap();

    InitPipeline::run(
        repo_root,
        &InitOptions {
            org_name: Some("horia-ai".to_string()),
            repo_name: Some("vwl-iac".to_string()),
            principal: GitHubPrincipal {
                github_user_id: 1,
                login: "horia-maintainer".to_string(),
                role: "ADMIN".to_string(),
                recorded_at: 1_735_100_000,
            },
            autonomy_mode: AutonomyMode::Assisted,
            force: false,
            install_hooks: true,
            now: 1_735_100_000,
        },
    )
    .unwrap();

    let mut existing = ExistingGithubState {
        resources: vec![
            ExistingGithubResource {
                resource_kind: "label".to_string(),
                name: "vwl:triaged".to_string(),
                spec: "color=0e8a16".to_string(),
                managed_by_vwl: true,
                compatible: true,
            },
            ExistingGithubResource {
                resource_kind: "label".to_string(),
                name: "vwl:needs-human".to_string(),
                spec: "color=d93f0b".to_string(),
                managed_by_vwl: false,
                compatible: true,
            },
            ExistingGithubResource {
                resource_kind: "project_field".to_string(),
                name: "VWL Status".to_string(),
                spec: "options=READY,IMPLEMENTING".to_string(),
                managed_by_vwl: false,
                compatible: true,
            },
            ExistingGithubResource {
                resource_kind: "ruleset".to_string(),
                name: "VWL Verification Gates".to_string(),
                spec: "manual-override-conflict".to_string(),
                managed_by_vwl: false,
                compatible: false,
            },
        ],
    };

    let plan = GithubIacPlanner::plan(repo_root, "horia-ai", "vwl-iac", &existing)
        .expect("plan github iac");
    let find_disp = |kind: &str, name: &str| {
        plan.actions
            .iter()
            .find(|a| a.resource_kind == kind && a.name == name)
            .map(|a| a.disposition)
    };
    assert_eq!(
        find_disp("label", "vwl:triaged"),
        Some(IacDisposition::Keep)
    );
    assert_eq!(
        find_disp("label", "vwl:needs-human"),
        Some(IacDisposition::Adopt)
    );
    assert_eq!(
        find_disp("project_field", "VWL Status"),
        Some(IacDisposition::Extend)
    );
    assert_eq!(
        find_disp("ruleset", "VWL Verification Gates"),
        Some(IacDisposition::Conflict)
    );
    assert_eq!(
        find_disp("label", "vwl:repair"),
        Some(IacDisposition::Create)
    );

    let apply_report = GithubIacPlanner::apply(repo_root, &plan, &mut existing)
        .expect("apply non-destructive iac");
    // Conflicting ruleset MUST NOT be destructively overwritten
    let ruleset = existing
        .resources
        .iter()
        .find(|r| r.name == "VWL Verification Gates")
        .unwrap();
    assert_eq!(ruleset.spec, "manual-override-conflict");
    assert!(!ruleset.managed_by_vwl);
    assert_eq!(
        apply_report.skipped_conflicts,
        vec!["ruleset:VWL Verification Gates".to_string()]
    );
    assert!(!apply_report.projection_is_authority);

    // Drift detection catches unapplied drift cleanly
    let drift = GithubIacPlanner::detect_drift(repo_root, &existing).expect("detect drift");
    assert!(!drift.is_empty());

    let doc = DoctorEngine::check(repo_root, 1_735_100_050).unwrap();
    assert_eq!(doc.status, DoctorStatus::ReadyForGovernedWork);
}
