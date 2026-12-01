use crate::error::{Result, VwlError};
use crate::identity::{verify_signature, NodeKeypair};
use crate::runtime_crypto::{EncryptedPayload, ProjectDataKey};
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct SegmentEventInput {
    pub slot_id: String,
    pub claim_fence: u64,
    pub writer_node: String,
    pub execution_id: String,
    pub checkpoint_ref: Option<String>,
    pub plaintext_bytes: Vec<u8>,
    pub compress_threshold: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LedgerSegment {
    pub seq: u64,
    pub segment_id: String,
    pub project_id: String,
    pub profile_digest: String,
    pub slot_id: String,
    pub claim_fence: u64,
    pub writer_node: String,
    pub execution_id: String,
    pub prev_segment_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_ref: Option<String>,
    pub compressed: bool,
    pub plaintext_digest: String,
    pub payload: EncryptedPayload,
    pub segment_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writer_signature: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSegmentRecord {
    pub segment: LedgerSegment,
    pub plaintext: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeCheckpoint {
    pub checkpoint_epoch: u64,
    pub project_id: String,
    pub profile_digest: String,
    pub last_committed_seq: u64,
    pub last_segment_digest: String,
    pub segment_index: Vec<String>,
    pub compressed: bool,
    pub plaintext_digest: String,
    pub state_payload: EncryptedPayload,
    pub checkpoint_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRecovery {
    pub checkpoint_snapshot: Option<Vec<u8>>,
    pub tail_records: Vec<VerifiedSegmentRecord>,
    pub quarantined_files: Vec<String>,
}

pub struct RuntimeLedgerStore {
    segments_dir: PathBuf,
    checkpoints_dir: PathBuf,
    quarantine_dir: PathBuf,
    project_id: String,
    profile_digest: String,
}

fn write_atomic(target: &Path, content: &[u8]) -> Result<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("segment");
    let tmp_path = target.with_file_name(format!(".{}.writing.{}", file_name, nanos));
    {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(content)?;
        f.sync_all()?;
    }
    fs::rename(&tmp_path, target)?;
    Ok(())
}

fn compress_zlib(data: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data)?;
    Ok(encoder.finish()?)
}

fn decompress_zlib(data: &[u8]) -> Result<Vec<u8>> {
    let mut decoder = ZlibDecoder::new(data);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out)?;
    Ok(out)
}

impl LedgerSegment {
    fn aad_bytes(&self) -> Vec<u8> {
        format!(
            "vwl-seg|{}|{}|{}|{}|{}|{}|{}|{}",
            self.project_id,
            self.profile_digest,
            self.slot_id,
            self.claim_fence,
            self.prev_segment_digest,
            self.seq,
            self.plaintext_digest,
            self.compressed
        )
        .into_bytes()
    }

    pub fn compute_digest(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.seq.to_be_bytes());
        hasher.update(self.segment_id.as_bytes());
        hasher.update(self.project_id.as_bytes());
        hasher.update(self.profile_digest.as_bytes());
        hasher.update(self.slot_id.as_bytes());
        hasher.update(self.claim_fence.to_be_bytes());
        hasher.update(self.writer_node.as_bytes());
        hasher.update(self.execution_id.as_bytes());
        hasher.update(self.prev_segment_digest.as_bytes());
        hasher.update(self.checkpoint_ref.as_deref().unwrap_or("none").as_bytes());
        hasher.update([u8::from(self.compressed)]);
        hasher.update(self.plaintext_digest.as_bytes());
        hasher.update(self.payload.nonce_hex.as_bytes());
        hasher.update(self.payload.ciphertext_hex.as_bytes());
        hex::encode(hasher.finalize())
    }
}

impl RuntimeCheckpoint {
    fn aad_bytes(&self) -> Vec<u8> {
        format!(
            "vwl-ckpt|{}|{}|{}|{}|{}|{}",
            self.project_id,
            self.profile_digest,
            self.checkpoint_epoch,
            self.last_committed_seq,
            self.last_segment_digest,
            self.plaintext_digest
        )
        .into_bytes()
    }

    pub fn compute_digest(&self) -> String {
        let mut hasher = Sha256::new();
        hasher.update(self.checkpoint_epoch.to_be_bytes());
        hasher.update(self.project_id.as_bytes());
        hasher.update(self.profile_digest.as_bytes());
        hasher.update(self.last_committed_seq.to_be_bytes());
        hasher.update(self.last_segment_digest.as_bytes());
        for s in &self.segment_index {
            hasher.update(s.as_bytes());
            hasher.update(b"|");
        }
        hasher.update([u8::from(self.compressed)]);
        hasher.update(self.plaintext_digest.as_bytes());
        hasher.update(self.state_payload.nonce_hex.as_bytes());
        hasher.update(self.state_payload.ciphertext_hex.as_bytes());
        hex::encode(hasher.finalize())
    }
}

impl RuntimeLedgerStore {
    pub fn new(
        repo_root: &Path,
        project_id: impl Into<String>,
        profile_digest: impl Into<String>,
    ) -> Result<Self> {
        let base = repo_root.join(".vwl").join("runtime_ledger");
        let segments_dir = base.join("segments");
        let checkpoints_dir = base.join("checkpoints");
        let quarantine_dir = base.join("quarantine");
        fs::create_dir_all(&segments_dir)?;
        fs::create_dir_all(&checkpoints_dir)?;
        fs::create_dir_all(&quarantine_dir)?;

        Ok(Self {
            segments_dir,
            checkpoints_dir,
            quarantine_dir,
            project_id: project_id.into(),
            profile_digest: profile_digest.into(),
        })
    }

    fn load_sorted_committed_segments(&self) -> Result<Vec<LedgerSegment>> {
        let mut entries: Vec<_> = fs::read_dir(&self.segments_dir)?
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.path()
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".seg.yaml"))
            })
            .collect();
        entries.sort_by_key(|e| e.file_name());

        let mut segments = Vec::with_capacity(entries.len());
        for e in entries {
            let content = fs::read_to_string(e.path())?;
            let seg: LedgerSegment = serde_yaml::from_str(&content)
                .map_err(|err| VwlError::SerializationError(err.to_string()))?;
            segments.push(seg);
        }
        segments.sort_by_key(|s| s.seq);
        Ok(segments)
    }

    pub fn append_segment(
        &self,
        pdk: &ProjectDataKey,
        writer_key: Option<&NodeKeypair>,
        input: SegmentEventInput,
    ) -> Result<LedgerSegment> {
        if pdk.project_id() != self.project_id {
            return Err(VwlError::CryptoError(
                "PDK project_id does not match RuntimeLedgerStore project_id".to_string(),
            ));
        }

        let existing = self.load_sorted_committed_segments()?;
        let (next_seq, prev_digest) = if let Some(last) = existing.last() {
            (last.seq + 1, last.segment_digest.clone())
        } else {
            (1, "GENESIS".to_string())
        };

        let plaintext_digest = hex::encode(Sha256::digest(&input.plaintext_bytes));
        let compressed = input.plaintext_bytes.len() >= input.compress_threshold;
        let bytes_to_seal = if compressed {
            compress_zlib(&input.plaintext_bytes)?
        } else {
            input.plaintext_bytes
        };

        let segment_id = format!("seg-{}", &plaintext_digest[..12]);
        let mut seg = LedgerSegment {
            seq: next_seq,
            segment_id,
            project_id: self.project_id.clone(),
            profile_digest: self.profile_digest.clone(),
            slot_id: input.slot_id,
            claim_fence: input.claim_fence,
            writer_node: input.writer_node,
            execution_id: input.execution_id,
            prev_segment_digest: prev_digest,
            checkpoint_ref: input.checkpoint_ref,
            compressed,
            plaintext_digest,
            payload: EncryptedPayload {
                nonce_hex: String::new(),
                ciphertext_hex: String::new(),
            },
            segment_digest: String::new(),
            writer_signature: None,
        };

        let aad = seg.aad_bytes();
        seg.payload = pdk.encrypt_bytes(&aad, &bytes_to_seal)?;
        seg.segment_digest = seg.compute_digest();
        if let Some(kp) = writer_key {
            seg.writer_signature = Some(kp.sign_message(seg.segment_digest.as_bytes()));
        }

        let yaml =
            serde_yaml::to_string(&seg).map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let target = self
            .segments_dir
            .join(format!("{:08}_{}.seg.yaml", seg.seq, seg.segment_id));
        write_atomic(&target, yaml.as_bytes())?;
        Ok(seg)
    }

    fn verify_and_decrypt_segment(
        &self,
        pdk: &ProjectDataKey,
        seg: &LedgerSegment,
        expected_prev_digest: &str,
        expected_writer_pubkey: Option<&str>,
    ) -> Result<VerifiedSegmentRecord> {
        if seg.project_id != self.project_id || seg.profile_digest != self.profile_digest {
            return Err(VwlError::ReplayDivergence(
                "INTEGRITY_FAILURE: Segment project/profile mismatch".to_string(),
            ));
        }
        if seg.prev_segment_digest != expected_prev_digest {
            return Err(VwlError::ReplayDivergence(format!(
                "INTEGRITY_FAILURE: Segment {} chain break (expected prev {}, got {})",
                seg.seq, expected_prev_digest, seg.prev_segment_digest
            )));
        }
        let recomputed_digest = seg.compute_digest();
        if recomputed_digest != seg.segment_digest {
            return Err(VwlError::ReplayDivergence(format!(
                "INTEGRITY_FAILURE: Segment {} digest mismatch",
                seg.seq
            )));
        }
        if let Some(pk) = expected_writer_pubkey {
            let sig = seg.writer_signature.as_deref().ok_or_else(|| {
                VwlError::ReplayDivergence(format!(
                    "INTEGRITY_FAILURE: Segment {} missing required writer signature",
                    seg.seq
                ))
            })?;
            let valid = verify_signature(pk, seg.segment_digest.as_bytes(), sig)?;
            if !valid {
                return Err(VwlError::ReplayDivergence(format!(
                    "INTEGRITY_FAILURE: Segment {} invalid writer signature",
                    seg.seq
                )));
            }
        }

        let aad = seg.aad_bytes();
        let sealed_plain = pdk.decrypt_bytes(&aad, &seg.payload)?;
        let plaintext = if seg.compressed {
            decompress_zlib(&sealed_plain)?
        } else {
            sealed_plain
        };
        let actual_pt_digest = hex::encode(Sha256::digest(&plaintext));
        if actual_pt_digest != seg.plaintext_digest {
            return Err(VwlError::ReplayDivergence(format!(
                "INTEGRITY_FAILURE: Segment {} plaintext digest mismatch",
                seg.seq
            )));
        }

        Ok(VerifiedSegmentRecord {
            segment: seg.clone(),
            plaintext,
        })
    }

    pub fn verify_and_read_all(
        &self,
        pdk: &ProjectDataKey,
        expected_writer_pubkey: Option<&str>,
    ) -> Result<Vec<VerifiedSegmentRecord>> {
        let segments = self.load_sorted_committed_segments()?;
        let mut records = Vec::with_capacity(segments.len());
        let mut expected_prev = "GENESIS".to_string();
        for (idx, seg) in segments.iter().enumerate() {
            let expected_seq = (idx as u64) + 1;
            if seg.seq != expected_seq {
                return Err(VwlError::ReplayDivergence(format!(
                    "INTEGRITY_FAILURE: Missing or out-of-order segment seq (expected {}, got {})",
                    expected_seq, seg.seq
                )));
            }
            let rec =
                self.verify_and_decrypt_segment(pdk, seg, &expected_prev, expected_writer_pubkey)?;
            expected_prev = seg.segment_digest.clone();
            records.push(rec);
        }
        Ok(records)
    }

    pub fn read_slot_segments(
        &self,
        pdk: &ProjectDataKey,
        slot_id: &str,
        expected_writer_pubkey: Option<&str>,
    ) -> Result<Vec<VerifiedSegmentRecord>> {
        let segments = self.load_sorted_committed_segments()?;
        let mut expected_prev = "GENESIS".to_string();
        let mut slot_records = Vec::new();
        for (idx, seg) in segments.iter().enumerate() {
            let expected_seq = (idx as u64) + 1;
            if seg.seq != expected_seq || seg.prev_segment_digest != expected_prev {
                return Err(VwlError::ReplayDivergence(
                    "INTEGRITY_FAILURE: Ledger chain corrupted during slot lookup".to_string(),
                ));
            }
            if seg.compute_digest() != seg.segment_digest {
                return Err(VwlError::ReplayDivergence(
                    "INTEGRITY_FAILURE: Segment digest mismatch during slot lookup".to_string(),
                ));
            }
            if seg.slot_id == slot_id {
                slot_records.push(self.verify_and_decrypt_segment(
                    pdk,
                    seg,
                    &expected_prev,
                    expected_writer_pubkey,
                )?);
            }
            expected_prev = seg.segment_digest.clone();
        }
        Ok(slot_records)
    }

    pub fn write_checkpoint(
        &self,
        pdk: &ProjectDataKey,
        checkpoint_epoch: u64,
        snapshot_bytes: Vec<u8>,
    ) -> Result<RuntimeCheckpoint> {
        let segments = self.load_sorted_committed_segments()?;
        let (last_seq, last_digest) = if let Some(last) = segments.last() {
            (last.seq, last.segment_digest.clone())
        } else {
            (0, "GENESIS".to_string())
        };
        let segment_index: Vec<String> = segments.iter().map(|s| s.segment_id.clone()).collect();
        let plaintext_digest = hex::encode(Sha256::digest(&snapshot_bytes));
        let compressed = snapshot_bytes.len() >= 128;
        let to_seal = if compressed {
            compress_zlib(&snapshot_bytes)?
        } else {
            snapshot_bytes
        };

        let mut ckpt = RuntimeCheckpoint {
            checkpoint_epoch,
            project_id: self.project_id.clone(),
            profile_digest: self.profile_digest.clone(),
            last_committed_seq: last_seq,
            last_segment_digest: last_digest,
            segment_index,
            compressed,
            plaintext_digest,
            state_payload: EncryptedPayload {
                nonce_hex: String::new(),
                ciphertext_hex: String::new(),
            },
            checkpoint_digest: String::new(),
        };
        let aad = ckpt.aad_bytes();
        ckpt.state_payload = pdk.encrypt_bytes(&aad, &to_seal)?;
        ckpt.checkpoint_digest = ckpt.compute_digest();

        let yaml = serde_yaml::to_string(&ckpt)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        let target = self
            .checkpoints_dir
            .join(format!("{:08}_ckpt.yaml", checkpoint_epoch));
        write_atomic(&target, yaml.as_bytes())?;
        Ok(ckpt)
    }

    pub fn recover_from_latest_checkpoint(
        &self,
        pdk: &ProjectDataKey,
        expected_writer_pubkey: Option<&str>,
    ) -> Result<CheckpointRecovery> {
        // Quarantine any uncommitted/partial .tmp or .writing artifacts
        let mut quarantined_files = Vec::new();
        for entry in fs::read_dir(&self.segments_dir)? {
            let entry = entry?;
            let fname = entry.file_name().to_string_lossy().to_string();
            if fname.ends_with(".tmp") || fname.contains(".writing.") {
                let dest = self.quarantine_dir.join(&fname);
                fs::rename(entry.path(), dest)?;
                quarantined_files.push(fname);
            }
        }
        quarantined_files.sort();

        // Load checkpoints sorted descending by epoch
        let mut ckpts: Vec<RuntimeCheckpoint> = Vec::new();
        for entry in fs::read_dir(&self.checkpoints_dir)? {
            let entry = entry?;
            if entry
                .path()
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with("_ckpt.yaml"))
            {
                let raw = fs::read_to_string(entry.path())?;
                let c: RuntimeCheckpoint = serde_yaml::from_str(&raw)
                    .map_err(|e| VwlError::SerializationError(e.to_string()))?;
                ckpts.push(c);
            }
        }
        ckpts.sort_by_key(|a| std::cmp::Reverse(a.checkpoint_epoch));

        let segments = self.load_sorted_committed_segments()?;
        if let Some(ckpt) = ckpts.first() {
            if ckpt.compute_digest() != ckpt.checkpoint_digest {
                return Err(VwlError::ReplayDivergence(
                    "INTEGRITY_FAILURE: Checkpoint digest mismatch".to_string(),
                ));
            }
            let aad = ckpt.aad_bytes();
            let sealed_snap = pdk.decrypt_bytes(&aad, &ckpt.state_payload)?;
            let snapshot = if ckpt.compressed {
                decompress_zlib(&sealed_snap)?
            } else {
                sealed_snap
            };
            if hex::encode(Sha256::digest(&snapshot)) != ckpt.plaintext_digest {
                return Err(VwlError::ReplayDivergence(
                    "INTEGRITY_FAILURE: Checkpoint plaintext digest mismatch".to_string(),
                ));
            }

            let mut tail_records = Vec::new();
            let mut expected_prev = ckpt.last_segment_digest.clone();
            for (expected_seq, seg) in (ckpt.last_committed_seq + 1..)
                .zip(segments.iter().filter(|s| s.seq > ckpt.last_committed_seq))
            {
                if seg.seq != expected_seq {
                    return Err(VwlError::ReplayDivergence(format!(
                        "INTEGRITY_FAILURE: Missing tail segment seq {} (got {})",
                        expected_seq, seg.seq
                    )));
                }
                let rec = self.verify_and_decrypt_segment(
                    pdk,
                    seg,
                    &expected_prev,
                    expected_writer_pubkey,
                )?;
                expected_prev = seg.segment_digest.clone();
                tail_records.push(rec);
            }

            Ok(CheckpointRecovery {
                checkpoint_snapshot: Some(snapshot),
                tail_records,
                quarantined_files,
            })
        } else {
            let tail_records = self.verify_and_read_all(pdk, expected_writer_pubkey)?;
            Ok(CheckpointRecovery {
                checkpoint_snapshot: None,
                tail_records,
                quarantined_files,
            })
        }
    }
}
