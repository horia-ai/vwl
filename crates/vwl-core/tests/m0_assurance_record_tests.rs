use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};
use tempfile::tempdir;
use vwl_core::assurance::{
    capture_git_provenance, AssuranceObserver, AssuranceProfile, AssuranceRecord, AssuranceStore,
    ClassAssurance, EffectClass, Enforcement, GitProvenance, Observation, UntrackedManifestEntry,
};
use vwl_core::spawn_isolation::IsolationLevel;

fn git_cmd(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir);
    for var in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_cmd(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn sample_git_provenance() -> GitProvenance {
    GitProvenance {
        base_tree: "a".repeat(40),
        candidate_tree: "b".repeat(40),
        delta_digest: "c".repeat(64),
        tracked_files_changed: vec!["tracked.txt".to_string()],
        untracked_manifest: vec![UntrackedManifestEntry {
            path: "scratch.txt".to_string(),
            sha256: sha256_hex(b"scratch\n"),
        }],
    }
}

fn class(record: &AssuranceRecord, class: EffectClass) -> &ClassAssurance {
    record
        .classes
        .iter()
        .find(|item| item.class == class)
        .unwrap_or_else(|| panic!("missing class {:?}", class))
}

fn repo_with_candidate() -> (tempfile::TempDir, PathBuf, String, String) {
    let temp = tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.email", "test@vwl.local"]);
    git(&repo, &["config", "user.name", "VWL Test"]);

    fs::write(repo.join("tracked.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);

    fs::write(repo.join("tracked.txt"), "base\ncandidate\n").unwrap();
    git(&repo, &["add", "tracked.txt"]);
    git(&repo, &["commit", "-q", "-m", "candidate"]);
    let candidate = git(&repo, &["rev-parse", "HEAD"]);

    fs::write(repo.join("scratch.txt"), "scratch\n").unwrap();
    (temp, repo, base, candidate)
}

fn complete_classes() -> Vec<ClassAssurance> {
    [
        EffectClass::Process,
        EffectClass::Filesystem,
        EffectClass::Network,
        EffectClass::Secrets,
        EffectClass::Git,
        EffectClass::Capability,
    ]
    .into_iter()
    .map(|class| ClassAssurance {
        class,
        observation: Observation::CompleteWithinBoundary,
        enforcement: if class == EffectClass::Network {
            Enforcement::DenyByDefault
        } else {
            Enforcement::Allowlist
        },
        note: "fully observed within boundary".to_string(),
    })
    .collect()
}

#[test]
fn harness_observed_baseline_is_honest_for_each_isolation_level() {
    let git = sample_git_provenance();
    let cases = [
        (
            IsolationLevel::Full,
            Enforcement::Allowlist,
            Enforcement::AuditOnly,
        ),
        (
            IsolationLevel::Partial,
            Enforcement::AuditOnly,
            Enforcement::AuditOnly,
        ),
        (IsolationLevel::None, Enforcement::None, Enforcement::None),
    ];

    for (isolation, capability_enforcement, secrets_enforcement) in cases {
        let record = AssuranceRecord::harness_observed(
            "exec-dev-M0-ASSURE-002",
            "node-dev-1",
            "M0-ASSURE-002",
            isolation,
            Some(git.clone()),
        );

        assert_eq!(record.profile, AssuranceProfile::HarnessObserved);
        assert_eq!(
            record.effective_profile(),
            AssuranceProfile::HarnessObserved
        );
        assert!(record.observer.is_none());
        assert_eq!(record.receipts, Vec::<String>::new());
        assert_eq!(record.dropped_events, 0);
        assert!(record.created_at > 0);

        assert_eq!(
            class(&record, EffectClass::Process).observation,
            Observation::None
        );
        assert_eq!(
            class(&record, EffectClass::Process).enforcement,
            Enforcement::None
        );
        assert_eq!(
            class(&record, EffectClass::Filesystem).observation,
            Observation::None
        );
        assert_eq!(
            class(&record, EffectClass::Filesystem).enforcement,
            Enforcement::None
        );
        assert_eq!(
            class(&record, EffectClass::Network).observation,
            Observation::None
        );
        assert_eq!(
            class(&record, EffectClass::Network).enforcement,
            Enforcement::None
        );

        assert_eq!(
            class(&record, EffectClass::Secrets).observation,
            Observation::None
        );
        assert_eq!(
            class(&record, EffectClass::Secrets).enforcement,
            secrets_enforcement
        );
        assert_eq!(
            class(&record, EffectClass::Git).observation,
            Observation::CompleteWithinBoundary
        );
        assert_eq!(
            class(&record, EffectClass::Git).enforcement,
            Enforcement::None
        );
        assert_eq!(
            class(&record, EffectClass::Capability).observation,
            Observation::Partial
        );
        assert_eq!(
            class(&record, EffectClass::Capability).enforcement,
            capability_enforcement
        );
    }

    let no_git = AssuranceRecord::harness_observed(
        "exec-dev-M0-ASSURE-002-no-git",
        "node-dev-1",
        "M0-ASSURE-002",
        IsolationLevel::Full,
        None,
    );
    assert_eq!(
        class(&no_git, EffectClass::Git).observation,
        Observation::None
    );
}

#[test]
fn capture_git_provenance_records_tracked_and_untracked_state() {
    let (_temp, repo, base, candidate) = repo_with_candidate();

    let provenance = capture_git_provenance(&repo, &base, &candidate).unwrap();

    assert_eq!(
        provenance.tracked_files_changed,
        vec!["tracked.txt".to_string()]
    );
    assert_eq!(provenance.untracked_manifest.len(), 1);
    assert_eq!(provenance.untracked_manifest[0].path, "scratch.txt");
    assert_eq!(
        provenance.untracked_manifest[0].sha256,
        sha256_hex(b"scratch\n")
    );
    assert_eq!(provenance.base_tree.len(), 40);
    assert_eq!(provenance.candidate_tree.len(), 40);
    assert_eq!(provenance.delta_digest.len(), 64);

    provenance.verify_against(&repo, &candidate).unwrap();
}

#[test]
fn verify_against_detects_candidate_tree_tampering() {
    let (_temp, repo, base, candidate) = repo_with_candidate();
    let provenance = capture_git_provenance(&repo, &base, &candidate).unwrap();

    fs::write(repo.join("tracked.txt"), "tampered\n").unwrap();
    git(&repo, &["add", "tracked.txt"]);
    git(&repo, &["commit", "-q", "-m", "tampered"]);
    let tampered_candidate = git(&repo, &["rev-parse", "HEAD"]);

    let err = provenance
        .verify_against(&repo, &tampered_candidate)
        .unwrap_err()
        .to_string();
    assert!(err.contains("ASSURANCE_DELTA_MISMATCH"), "{err}");
}

#[test]
fn render_why_lists_gaps_without_stronger_m0_wording() {
    let record = AssuranceRecord::harness_observed(
        "exec-dev-M0-ASSURE-002",
        "node-dev-1",
        "M0-ASSURE-002",
        IsolationLevel::Full,
        Some(sample_git_provenance()),
    );

    let why = record.render_why();
    let why_lower = why.to_ascii_lowercase();

    assert!(
        why.starts_with("assurance profile: HARNESS_OBSERVED\n"),
        "{why}"
    );
    assert!(
        why.contains("PROCESS: observation=NONE enforcement=NONE"),
        "{why}"
    );
    assert!(
        why.contains("FILESYSTEM: observation=NONE enforcement=NONE"),
        "{why}"
    );
    assert!(
        why.contains("NETWORK: observation=NONE enforcement=NONE"),
        "{why}"
    );
    assert!(why.contains("gaps:"), "{why}");
    assert!(why.contains("NOT GUARANTEED: PROCESS"), "{why}");
    assert!(why.contains("NOT GUARANTEED: FILESYSTEM"), "{why}");
    assert!(why.contains("NOT GUARANTEED: NETWORK"), "{why}");
    assert!(
        why.contains(
            "assurance is not validation; the Decision still requires independent validation"
        ),
        "{why}"
    );
    assert!(!why_lower.contains("sandbox mediated"), "{why}");
    assert!(!why_lower.contains("high assurance"), "{why}");
}

#[test]
fn effective_profile_requires_observer_for_stronger_assurance() {
    let mut record = AssuranceRecord {
        execution_id: "exec-strong".to_string(),
        node_id: "node-1".to_string(),
        work_unit: "M0-ASSURE-002".to_string(),
        profile: AssuranceProfile::HighAssurance,
        classes: complete_classes(),
        git: Some(sample_git_provenance()),
        observer: None,
        dropped_events: 0,
        policy_epoch: 7,
        receipts: vec!["rcpt-1".to_string()],
        created_at: 7,
    };

    assert_eq!(
        record.effective_profile(),
        AssuranceProfile::HarnessObserved
    );

    record.observer = Some(AssuranceObserver {
        name: "observer-1".to_string(),
        digest: "digest-1".to_string(),
    });
    assert_eq!(record.effective_profile(), AssuranceProfile::HighAssurance);
}

#[test]
fn store_roundtrip_and_path_traversal_rejection() {
    let temp = tempdir().unwrap();
    let store = AssuranceStore::new(temp.path());

    let mut older = AssuranceRecord::harness_observed(
        "exec-older",
        "node-1",
        "M0-ASSURE-002",
        IsolationLevel::Partial,
        Some(sample_git_provenance()),
    );
    older.created_at = 10;

    let mut newer = AssuranceRecord::harness_observed(
        "exec-newer",
        "node-1",
        "M0-ASSURE-002",
        IsolationLevel::Full,
        Some(sample_git_provenance()),
    );
    newer.created_at = 20;

    store.record(&older).unwrap();
    store.record(&newer).unwrap();

    let roundtrip = store.get("exec-newer").unwrap().unwrap();
    assert_eq!(roundtrip.execution_id, "exec-newer");

    let latest = store.latest_for_wu("M0-ASSURE-002").unwrap().unwrap();
    assert_eq!(latest.execution_id, "exec-newer");

    let bad_record = AssuranceRecord::harness_observed(
        "../escape",
        "node-1",
        "M0-ASSURE-002",
        IsolationLevel::None,
        None,
    );
    let record_err = store.record(&bad_record).unwrap_err().to_string();
    assert!(record_err.contains("Invalid"), "{record_err}");

    let get_err = store.get("../escape").unwrap_err().to_string();
    assert!(get_err.contains("Invalid"), "{get_err}");
}
