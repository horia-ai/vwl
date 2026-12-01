use tempfile::tempdir;
use vwl_core::identity::NodeKeypair;
use vwl_core::runtime_crypto::{
    EncryptedPayload, EncryptionKeypair, KeyDomain, KeyEnvelope, ProjectDataKey,
};

#[test]
fn test_runtime_crypto_domain_separation_and_pdk_envelope_roundtrip() {
    let signing_kp = NodeKeypair::generate();
    let enc_kp = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
    let org_recovery_kp = EncryptionKeypair::generate(KeyDomain::OrgRecovery);
    let rogue_kp = EncryptionKeypair::generate(KeyDomain::NodeEncryption);

    // Signing key and encryption key must be distinct domains & public keys
    assert_ne!(signing_kp.public_key_hex(), enc_kp.public_key_hex());
    assert_eq!(enc_kp.domain(), KeyDomain::NodeEncryption);
    assert_eq!(org_recovery_kp.domain(), KeyDomain::OrgRecovery);
    assert_eq!(KeyDomain::NodeSigning.as_str(), "node_signing");
    assert_eq!(KeyDomain::NodeEncryption.as_str(), "node_encryption");
    assert_eq!(KeyDomain::ProjectData.as_str(), "project_data");
    assert_eq!(KeyDomain::OrgRecovery.as_str(), "org_recovery");
    assert_eq!(KeyDomain::EconomicWallet.as_str(), "economic_wallet");
    assert_eq!(KeyDomain::ReleaseSigning.as_str(), "release_signing");
    let enc_dbg = format!("{:?}", enc_kp);
    assert!(enc_dbg.contains("REDACTED"));
    assert!(enc_dbg.contains("EncryptionKeypair"));

    // Generate Project Data Key epoch 1
    let pdk = ProjectDataKey::generate("proj-vwl-core", 1);
    assert_eq!(pdk.project_id(), "proj-vwl-core");
    assert_eq!(pdk.epoch(), 1);
    // Debug must redact raw PDK secret
    let dbg = format!("{:?}", pdk);
    assert!(dbg.contains("REDACTED"));

    // Wrap PDK for authorized Node and for Org recovery
    let node_env = KeyEnvelope::wrap_pdk(
        &pdk,
        "N101",
        KeyDomain::NodeEncryption,
        &enc_kp.public_key_hex(),
    )
    .unwrap();
    let recovery_env = KeyEnvelope::wrap_pdk(
        &pdk,
        "org-recovery",
        KeyDomain::OrgRecovery,
        &org_recovery_kp.public_key_hex(),
    )
    .unwrap();

    // Authorized Node unwraps identical PDK
    let unwrapped_node_pdk = node_env.unwrap_pdk(&enc_kp).unwrap();
    assert_eq!(unwrapped_node_pdk.epoch(), 1);
    assert_eq!(unwrapped_node_pdk.project_id(), "proj-vwl-core");

    // Org recovery key unwraps identical PDK
    let unwrapped_recovery_pdk = recovery_env.unwrap_pdk(&org_recovery_kp).unwrap();

    // Unauthorized Node cannot unwrap
    assert!(node_env.unwrap_pdk(&rogue_kp).is_err());
    // Domain mismatch cannot unwrap (Node cannot unwrap OrgRecovery envelope even if public key somehow collided)
    assert!(recovery_env.unwrap_pdk(&enc_kp).is_err());

    // Seal payload with PDK, decrypt with unwrapped Node & Recovery PDKs
    let aad = b"proj-vwl-core:epoch=1:seg=001";
    let plaintext = b"secret bounded protocol state";
    let sealed = pdk.encrypt_bytes(aad, plaintext).unwrap();
    assert_ne!(sealed.ciphertext_hex, hex::encode(plaintext));

    let dec1 = unwrapped_node_pdk.decrypt_bytes(aad, &sealed).unwrap();
    let dec2 = unwrapped_recovery_pdk.decrypt_bytes(aad, &sealed).unwrap();
    assert_eq!(dec1, plaintext);
    assert_eq!(dec2, plaintext);

    // Wrong AAD fails authentication
    assert!(unwrapped_node_pdk
        .decrypt_bytes(b"wrong-aad", &sealed)
        .is_err());

    // Tampered ciphertext fails AEAD authentication
    let mut tampered: EncryptedPayload = sealed.clone();
    tampered.ciphertext_hex = "00".repeat(tampered.ciphertext_hex.len() / 2);
    assert!(unwrapped_node_pdk.decrypt_bytes(aad, &tampered).is_err());
}

#[test]
fn test_runtime_crypto_epoch_rotation_excludes_revoked_node() {
    let node_a = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
    let node_b = EncryptionKeypair::generate(KeyDomain::NodeEncryption);

    let pdk_1 = ProjectDataKey::generate("proj-1", 1);
    let env_a_1 = KeyEnvelope::wrap_pdk(
        &pdk_1,
        "A",
        KeyDomain::NodeEncryption,
        &node_a.public_key_hex(),
    )
    .unwrap();

    // Epoch 2 rotates PDK and revokes Node A (only wraps for Node B)
    let pdk_2 = ProjectDataKey::generate("proj-1", 2);
    let env_b_2 = KeyEnvelope::wrap_pdk(
        &pdk_2,
        "B",
        KeyDomain::NodeEncryption,
        &node_b.public_key_hex(),
    )
    .unwrap();

    let seg_1 = pdk_1.encrypt_bytes(b"p1:1", b"epoch 1").unwrap();
    let seg_2 = pdk_2.encrypt_bytes(b"p1:2", b"epoch 2").unwrap();

    // Node A can read epoch 1
    let unwrapped_a1 = env_a_1.unwrap_pdk(&node_a).unwrap();
    assert_eq!(
        unwrapped_a1.decrypt_bytes(b"p1:1", &seg_1).unwrap(),
        b"epoch 1"
    );
    // Node A cannot read epoch 2 with epoch 1 PDK or unwrap Node B's envelope
    assert!(unwrapped_a1.decrypt_bytes(b"p1:2", &seg_2).is_err());
    assert!(env_b_2.unwrap_pdk(&node_a).is_err());

    // Node B can unwrap epoch 2 and read epoch 2
    let unwrapped_b2 = env_b_2.unwrap_pdk(&node_b).unwrap();
    assert_eq!(unwrapped_b2.epoch(), 2);
    assert_eq!(
        unwrapped_b2.decrypt_bytes(b"p1:2", &seg_2).unwrap(),
        b"epoch 2"
    );

    // Mutating envelope metadata (recipient_id / project_id / epoch) fails AAD authentication on unwrap
    let mut forged_rec = env_b_2.clone();
    forged_rec.recipient_id = "forged-node".to_string();
    assert!(forged_rec.unwrap_pdk(&node_b).is_err());

    let mut forged_epoch = env_b_2.clone();
    forged_epoch.epoch = 99;
    assert!(forged_epoch.unwrap_pdk(&node_b).is_err());
}

#[test]
fn test_runtime_crypto_key_and_envelope_persistence() {
    let dir = tempdir().unwrap();
    let enc_kp = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
    let rec_kp = EncryptionKeypair::generate(KeyDomain::OrgRecovery);

    enc_kp
        .save_to_path(&dir.path().join(".vwl/identity/encryption.key"))
        .unwrap();
    let loaded_enc =
        EncryptionKeypair::load_from_path(&dir.path().join(".vwl/identity/encryption.key"))
            .unwrap();
    assert_eq!(loaded_enc.public_key_hex(), enc_kp.public_key_hex());
    assert_eq!(loaded_enc.domain(), KeyDomain::NodeEncryption);

    let pdk = ProjectDataKey::generate("proj-persist", 1);
    let mut env = KeyEnvelope::wrap_pdk(
        &pdk,
        "node-1",
        KeyDomain::NodeEncryption,
        &enc_kp.public_key_hex(),
    )
    .unwrap();
    assert_eq!(env.canonical_digest().len(), 64);
    let signer = NodeKeypair::generate();
    env.sign_with(&signer).unwrap();
    assert!(env.verify_signature(&signer.public_key_hex()).unwrap());

    // Tampering envelope invalidates signature and alters digest
    let mut tampered_env = env.clone();
    tampered_env.recipient_id = "attacker".to_string();
    assert_ne!(tampered_env.canonical_digest(), env.canonical_digest());
    assert!(!tampered_env
        .verify_signature(&signer.public_key_hex())
        .unwrap());

    env.save_to_ledger(dir.path()).unwrap();
    let envelopes = KeyEnvelope::load_for_project(dir.path(), "proj-persist").unwrap();
    assert_eq!(envelopes.len(), 1);
    let unwrapped = envelopes[0].unwrap_pdk(&loaded_enc).unwrap();
    let ct = pdk.encrypt_bytes(b"aad", b"hello").unwrap();
    assert_eq!(unwrapped.decrypt_bytes(b"aad", &ct).unwrap(), b"hello");

    rec_kp
        .save_to_path(&dir.path().join(".vwl/identity/org_recovery.key"))
        .unwrap();
    let loaded_rec =
        EncryptionKeypair::load_from_path(&dir.path().join(".vwl/identity/org_recovery.key"))
            .unwrap();
    assert_eq!(loaded_rec.domain(), KeyDomain::OrgRecovery);
}
