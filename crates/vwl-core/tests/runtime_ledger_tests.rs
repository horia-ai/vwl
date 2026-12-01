use std::fs;
use tempfile::tempdir;
use vwl_core::identity::NodeKeypair;
use vwl_core::runtime_crypto::{EncryptionKeypair, KeyDomain, ProjectDataKey};
use vwl_core::runtime_ledger::{RuntimeCheckpoint, RuntimeLedgerStore, SegmentEventInput};

#[test]
fn test_runtime_ledger_compression_aead_and_unauthorized_rejection() {
    let dir = tempdir().unwrap();
    let signer = NodeKeypair::generate();
    let pdk = ProjectDataKey::generate("proj-seg", 1);
    let wrong_pdk = ProjectDataKey::generate("proj-seg", 1);

    let store = RuntimeLedgerStore::new(dir.path(), "proj-seg", "prof-digest-v1").unwrap();

    // Large repetitive payload should trigger compression-before-encryption
    let large_payload = serde_json::json!({
        "event": "receipt_recorded",
        "details": "A".repeat(1024),
        "ok": true
    });
    let seg1 = store
        .append_segment(
            &pdk,
            Some(&signer),
            SegmentEventInput {
                slot_id: "WU-001".to_string(),
                claim_fence: 1,
                writer_node: "N101".to_string(),
                execution_id: "EX-001".to_string(),
                checkpoint_ref: None,
                plaintext_bytes: serde_json::to_vec(&large_payload).unwrap(),
                compress_threshold: 64,
            },
        )
        .unwrap();

    assert_eq!(seg1.seq, 1);
    assert_eq!(seg1.prev_segment_digest, "GENESIS");
    assert!(seg1.compressed);
    // Compressed + AEAD ciphertext hex should be much shorter than 1024*2
    assert!(seg1.payload.ciphertext_hex.len() < 400);
    assert!(seg1.writer_signature.is_some());

    // Wrong PDK cannot decrypt
    assert!(store
        .verify_and_read_all(&wrong_pdk, Some(&signer.public_key_hex()))
        .is_err());

    // Authorized PDK + wrong signer pubkey fails signature verification
    let other_signer = NodeKeypair::generate();
    assert!(store
        .verify_and_read_all(&pdk, Some(&other_signer.public_key_hex()))
        .is_err());

    // Authorized PDK + valid signer succeeds
    let records = store
        .verify_and_read_all(&pdk, Some(&signer.public_key_hex()))
        .unwrap();
    assert_eq!(records.len(), 1);
    let decoded: serde_json::Value = serde_json::from_slice(&records[0].plaintext).unwrap();
    assert_eq!(decoded, large_payload);
}

#[test]
fn test_runtime_ledger_tamper_detection_and_chain_break() {
    let dir = tempdir().unwrap();
    let pdk = ProjectDataKey::generate("proj-tamper", 1);
    let store = RuntimeLedgerStore::new(dir.path(), "proj-tamper", "prof-v1").unwrap();

    let seg1 = store
        .append_segment(
            &pdk,
            None,
            SegmentEventInput {
                slot_id: "WU-1".to_string(),
                claim_fence: 1,
                writer_node: "N1".to_string(),
                execution_id: "EX-1".to_string(),
                checkpoint_ref: None,
                plaintext_bytes: b"event-1".to_vec(),
                compress_threshold: 1024,
            },
        )
        .unwrap();
    assert!(!seg1.compressed);

    let seg2 = store
        .append_segment(
            &pdk,
            None,
            SegmentEventInput {
                slot_id: "WU-2".to_string(),
                claim_fence: 2,
                writer_node: "N1".to_string(),
                execution_id: "EX-2".to_string(),
                checkpoint_ref: None,
                plaintext_bytes: b"event-2".to_vec(),
                compress_threshold: 1024,
            },
        )
        .unwrap();
    assert_eq!(seg2.seq, 2);
    assert_eq!(seg2.prev_segment_digest, seg1.segment_digest);

    // Targeted slot lookup loads only requested slot
    let wu2_only = store.read_slot_segments(&pdk, "WU-2", None).unwrap();
    assert_eq!(wu2_only.len(), 1);
    assert_eq!(wu2_only[0].plaintext, b"event-2");

    // Mutate committed segment header/ciphertext directly on disk -> INTEGRITY_FAILURE
    let seg2_path = dir
        .path()
        .join(".vwl/runtime_ledger/segments")
        .join(format!("{:08}_{}.seg.yaml", seg2.seq, seg2.segment_id));
    let raw = fs::read_to_string(&seg2_path).unwrap();
    let tampered = raw.replace("claim_fence: 2", "claim_fence: 99");
    fs::write(&seg2_path, tampered).unwrap();

    assert!(store.verify_and_read_all(&pdk, None).is_err());

    // Even if attacker recomputes segment_digest after changing claim_fence, AEAD AAD must reject it!
    let mut forged_seg = seg2.clone();
    forged_seg.claim_fence = 99;
    forged_seg.segment_digest = forged_seg.compute_digest();
    assert_eq!(seg1.segment_digest.len(), 64);
    assert_ne!(seg1.segment_digest, seg2.segment_digest);
    fs::write(&seg2_path, serde_yaml::to_string(&forged_seg).unwrap()).unwrap();
    assert!(store.verify_and_read_all(&pdk, None).is_err());

    // Opening with mismatched profile_digest rejects segments
    let wrong_prof_store =
        RuntimeLedgerStore::new(dir.path(), "proj-tamper", "other-prof").unwrap();
    assert!(wrong_prof_store.verify_and_read_all(&pdk, None).is_err());

    // read_slot_segments also detects chain break / missing segment
    fs::write(&seg2_path, &raw).unwrap();
    let seg1_path = dir
        .path()
        .join(".vwl/runtime_ledger/segments")
        .join(format!("{:08}_{}.seg.yaml", seg1.seq, seg1.segment_id));
    fs::remove_file(&seg1_path).unwrap();
    assert!(store.read_slot_segments(&pdk, "WU-2", None).is_err());
}

#[test]
fn test_runtime_ledger_checkpoint_tail_replay_and_crash_partial_quarantine() {
    let dir = tempdir().unwrap();
    let pdk = ProjectDataKey::generate("proj-ckpt", 1);
    let store = RuntimeLedgerStore::new(dir.path(), "proj-ckpt", "prof-v1").unwrap();

    store
        .append_segment(
            &pdk,
            None,
            SegmentEventInput {
                slot_id: "S1".to_string(),
                claim_fence: 1,
                writer_node: "N1".to_string(),
                execution_id: "EX1".to_string(),
                checkpoint_ref: None,
                plaintext_bytes: b"committed-before-ckpt".to_vec(),
                compress_threshold: 1024,
            },
        )
        .unwrap();

    let ckpt: RuntimeCheckpoint = store
        .write_checkpoint(&pdk, 1, b"checkpoint-state-snap".to_vec())
        .unwrap();
    assert_eq!(ckpt.checkpoint_epoch, 1);
    assert_eq!(ckpt.last_committed_seq, 1);
    assert!(!ckpt.compressed);
    assert_eq!(ckpt.checkpoint_digest.len(), 64);

    // Append TWO post-checkpoint segments (tail seq 2 & seq 3)
    store
        .append_segment(
            &pdk,
            None,
            SegmentEventInput {
                slot_id: "S2".to_string(),
                claim_fence: 2,
                writer_node: "N1".to_string(),
                execution_id: "EX2".to_string(),
                checkpoint_ref: Some(ckpt.checkpoint_digest.clone()),
                plaintext_bytes: b"committed-tail-event".to_vec(),
                compress_threshold: 1024,
            },
        )
        .unwrap();
    store
        .append_segment(
            &pdk,
            None,
            SegmentEventInput {
                slot_id: "S3".to_string(),
                claim_fence: 3,
                writer_node: "N1".to_string(),
                execution_id: "EX3".to_string(),
                checkpoint_ref: Some(ckpt.checkpoint_digest.clone()),
                plaintext_bytes: b"committed-tail-event-2".to_vec(),
                compress_threshold: 1024,
            },
        )
        .unwrap();

    // Simulate crash leaving partial uncommitted temp file in segments dir
    let crash_tmp = dir
        .path()
        .join(".vwl/runtime_ledger/segments/00000004_partial.seg.tmp");
    fs::write(&crash_tmp, b"partial-corrupt-uncommitted-bytes").unwrap();

    // Recovery loads checkpoint + verifies committed tail (2 segments) + quarantines uncommitted temp tail
    let recovery = store.recover_from_latest_checkpoint(&pdk, None).unwrap();
    assert_eq!(
        recovery.checkpoint_snapshot.unwrap(),
        b"checkpoint-state-snap"
    );
    assert_eq!(recovery.tail_records.len(), 2);
    assert_eq!(recovery.tail_records[0].plaintext, b"committed-tail-event");
    assert_eq!(
        recovery.tail_records[1].plaintext,
        b"committed-tail-event-2"
    );
    assert_eq!(recovery.quarantined_files.len(), 1);
    assert!(!crash_tmp.exists());

    // Compressed checkpoint + checkpoint tampering detection (digest & AAD)
    let large_snap = vec![b'Z'; 256];
    let ckpt2 = store.write_checkpoint(&pdk, 2, large_snap.clone()).unwrap();
    assert!(ckpt2.compressed);
    assert_ne!(ckpt2.checkpoint_digest, ckpt.checkpoint_digest);
    assert_eq!(
        store
            .recover_from_latest_checkpoint(&pdk, None)
            .unwrap()
            .checkpoint_snapshot
            .unwrap(),
        large_snap
    );

    // Tamper checkpoint AAD field (last_committed_seq) and even recompute digest -> AEAD must fail!
    let ckpt2_path = dir
        .path()
        .join(".vwl/runtime_ledger/checkpoints/00000002_ckpt.yaml");
    let mut forged_ckpt = ckpt2.clone();
    forged_ckpt.last_committed_seq = 999;
    forged_ckpt.checkpoint_digest = forged_ckpt.compute_digest();
    fs::write(&ckpt2_path, serde_yaml::to_string(&forged_ckpt).unwrap()).unwrap();
    assert!(store.recover_from_latest_checkpoint(&pdk, None).is_err());

    // Keep unused EncryptionKeypair import meaningful across domain check
    let _enc = EncryptionKeypair::generate(KeyDomain::NodeEncryption);
}
