use tempfile::tempdir;
use vwl_core::protocol_profile::{
    ActivationState, CompatibilityVerdict, CryptoSuiteVersion, NodeProtocolCapabilities,
    ProtocolProfile,
};

#[test]
fn test_protocol_profile_bootstrap_default_and_digest_determinism() {
    let p1 = ProtocolProfile::bootstrap_default();
    let p2 = ProtocolProfile::bootstrap_default();

    assert_eq!(p1.protocol_epoch, 1);
    assert_eq!(p1.license_policy, ActivationState::Inactive);
    assert_eq!(p1.economic_policy, ActivationState::Inactive);
    assert_eq!(p1.crypto_suite.aead, "chacha20poly1305");
    assert_eq!(
        p1.crypto_suite.key_wrap,
        "x25519-hkdf-sha256-chacha20poly1305"
    );
    assert_eq!(p1.crypto_suite.compression, "deflate-zlib");
    assert_eq!(p1.compute_digest(), p2.compute_digest());
    assert_eq!(p1.compute_digest().len(), 64);

    // Changing any policy field alters digest
    let mut modified = p1.clone();
    modified.protocol_epoch = 2;
    assert_ne!(p1.compute_digest(), modified.compute_digest());

    let mut modified_crypto = p1.clone();
    modified_crypto.crypto_suite = CryptoSuiteVersion {
        aead: "aes256gcm".to_string(),
        ..p1.crypto_suite.clone()
    };
    assert_ne!(p1.compute_digest(), modified_crypto.compute_digest());
}

#[test]
fn test_protocol_profile_persistence_roundtrip() {
    let dir = tempdir().unwrap();
    let p = ProtocolProfile::load_or_create(dir.path()).unwrap();
    assert!(dir.path().join(".vwl/protocol_profile.yaml").exists());

    let loaded = ProtocolProfile::load(dir.path()).unwrap();
    assert_eq!(p, loaded);
}

#[test]
fn test_protocol_profile_compatibility_evaluation() {
    let mut profile = ProtocolProfile::bootstrap_default();
    let node_caps = NodeProtocolCapabilities::current_binary();

    assert_eq!(
        profile.check_compatibility(&node_caps),
        CompatibilityVerdict::Compatible
    );
    assert!(profile.check_compatibility(&node_caps).can_claim());

    // Newer project epoch -> node must upgrade
    profile.protocol_epoch = node_caps.supported_epoch_max + 1;
    profile.core_protocol_min = profile.protocol_epoch;
    profile.core_protocol_max = profile.protocol_epoch;
    let verdict = profile.check_compatibility(&node_caps);
    assert!(matches!(
        verdict,
        CompatibilityVerdict::UpgradeRequired { .. }
    ));
    assert!(!verdict.can_claim());

    // Unsupported schema version -> ProfileUnsupported
    let mut unsupported = ProtocolProfile::bootstrap_default();
    unsupported.ledger_schema_version = node_caps.supported_ledger_schema_max + 5;
    let u_verdict = unsupported.check_compatibility(&node_caps);
    assert!(matches!(
        u_verdict,
        CompatibilityVerdict::ProfileUnsupported { .. }
    ));
    assert!(!u_verdict.can_claim());

    // Unsupported crypto suite -> ProfileUnsupported
    let mut bad_crypto = ProtocolProfile::bootstrap_default();
    bad_crypto.crypto_suite.aead = "unknown-cipher".to_string();
    let c_verdict = bad_crypto.check_compatibility(&node_caps);
    assert!(matches!(
        c_verdict,
        CompatibilityVerdict::ProfileUnsupported { .. }
    ));
    assert!(!c_verdict.can_claim());

    // Historical epoch below node min but readable -> ReadOnlyCompatible (cannot claim)
    let old_profile = ProtocolProfile::bootstrap_default();
    let future_node = NodeProtocolCapabilities {
        supported_epoch_min: 2,
        supported_epoch_max: 3,
        supported_ledger_schema_max: 5,
        supported_receipt_schema_max: 5,
        supported_crypto_suites: vec!["chacha20poly1305".to_string()],
    };
    let ro_verdict = old_profile.check_compatibility(&future_node);
    assert!(matches!(
        ro_verdict,
        CompatibilityVerdict::ReadOnlyCompatible { .. }
    ));
    assert!(!ro_verdict.can_claim());
    assert_eq!(ro_verdict.label(), "ReadOnlyCompatible");
    assert_eq!(CompatibilityVerdict::Compatible.label(), "Compatible");
    assert_eq!(
        CompatibilityVerdict::UpgradeRequired {
            reason: "x".to_string()
        }
        .label(),
        "UpgradeRequired"
    );
    assert_eq!(
        CompatibilityVerdict::ProfileUnsupported {
            reason: "x".to_string()
        }
        .label(),
        "ProfileUnsupported"
    );

    // Exact boundary: epoch == supported_epoch_min AND core_protocol_max == supported_epoch_min => Compatible
    let mut exact_min = ProtocolProfile::bootstrap_default();
    exact_min.protocol_epoch = 2;
    exact_min.core_protocol_min = 2;
    exact_min.core_protocol_max = 2;
    assert_eq!(
        exact_min.check_compatibility(&future_node),
        CompatibilityVerdict::Compatible
    );

    // When protocol_epoch >= min BUT core_protocol_max < min => still ReadOnlyCompatible
    let mut mixed_max = ProtocolProfile::bootstrap_default();
    mixed_max.protocol_epoch = 2;
    mixed_max.core_protocol_max = 1;
    assert_eq!(
        mixed_max.check_compatibility(&future_node).label(),
        "ReadOnlyCompatible"
    );

    // When protocol_epoch < min AND core_protocol_max >= min => still ReadOnlyCompatible (kills < vs >)
    let mut mixed_epoch = ProtocolProfile::bootstrap_default();
    mixed_epoch.protocol_epoch = 1;
    mixed_epoch.core_protocol_max = 3;
    assert_eq!(
        mixed_epoch.check_compatibility(&future_node).label(),
        "ReadOnlyCompatible"
    );
}
