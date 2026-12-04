//! M0-CLI-003: `vwl intake` CLI wiring for governed GitHub intake and the
//! Triage/Spec slot chain (wiki v7.7 sections 474, 484, 512-515).
//!
//! Uses recorded JSON fixtures only; tests never touch the network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn git_ok(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}{}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

struct Harness {
    _tmp: TempDir,
    repo: PathBuf,
    home: PathBuf,
}

impl Harness {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        git_ok(&repo, &["init", "-q", "-b", "main"]);
        git_ok(&repo, &["config", "user.email", "n001@example.com"]);
        git_ok(&repo, &["config", "user.name", "N001"]);
        // project repo identity for `vwl project repo` / `gh api repos/<repo>/issues/<n>`
        std::fs::create_dir_all(repo.join(".vwl")).unwrap();
        std::fs::write(
            repo.join(".vwl").join("project.yaml"),
            "name: \"fixture\"\nrepository: \"https://github.com/acme/widgets\"\n",
        )
        .unwrap();
        Self {
            _tmp: tmp,
            repo,
            home,
        }
    }

    fn vwl(&self, node: Option<&str>, args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_vwl"));
        cmd.args(args)
            .current_dir(&self.repo)
            .env("VWL_HOME", &self.home)
            .env("VWL_CREDENTIAL_STORE", "file")
            .env_remove("VWL_NODE");
        if let Some(node) = node {
            cmd.env("VWL_NODE", node);
        }
        cmd.output().unwrap()
    }

    fn vwl_ok(&self, node: Option<&str>, args: &[&str]) -> String {
        let out = self.vwl(node, args);
        assert!(
            out.status.success(),
            "vwl {:?} failed\nstdout: {}\nstderr: {}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }
}

fn fixture_arg(name: &str) -> String {
    fixture(name).to_string_lossy().to_string()
}

// ---------------------------------------------------------------- (1) intake

#[test]
fn admit_duplicate_status_triage_spec_chain() {
    let h = Harness::new();
    let issue = fixture_arg("github_issue_42.json");

    // admit
    let out = h.vwl_ok(None, &["intake", "issue", "42", "--from-json", &issue]);
    assert!(out.contains("Admitted"), "{out}");
    assert!(out.contains("INT-42"), "{out}");

    // duplicate
    let out = h.vwl_ok(None, &["intake", "issue", "42", "--from-json", &issue]);
    assert!(out.contains("Duplicate"), "{out}");
    assert!(!out.contains("Admitted"), "{out}");

    // status after admission
    let out = h.vwl_ok(None, &["intake", "status", "42"]);
    assert!(out.contains("Admitted"), "{out}");

    // triage claim by N001
    let claim = h.vwl_ok(Some("N001"), &["intake", "triage", "claim", "42"]);
    assert!(claim.to_lowercase().contains("claim"), "{claim}");
    assert!(claim.contains("N001"), "{claim}");

    // status while claimed
    let out = h.vwl_ok(None, &["intake", "status", "42"]);
    assert!(out.contains("N001"), "{out}");

    // second node refused: slot held
    let refused = h.vwl(Some("N002"), &["intake", "triage", "claim", "42"]);
    assert!(!refused.status.success(), "second node must be refused");
    let stderr = String::from_utf8_lossy(&refused.stderr).to_lowercase();
    let stdout = String::from_utf8_lossy(&refused.stdout).to_lowercase();
    let msg = format!("{stdout}\n{stderr}");
    assert!(
        msg.contains("held")
            || msg.contains("already claimed")
            || msg.contains("slot_claimed")
            || msg.contains("claim_conflict"),
        "plain-language slot-held error expected, got: {msg}"
    );

    // submit routing spec
    let out = h.vwl_ok(
        Some("N001"),
        &["intake", "triage", "submit", "42", "--routing", "spec"],
    );
    assert!(out.to_lowercase().contains("submitted"), "{out}");

    // status shows triaged
    let out = h.vwl_ok(None, &["intake", "status", "42"]);
    assert!(out.contains("Triaged"), "{out}");

    // spec claim
    let claim = h.vwl_ok(Some("N001"), &["intake", "spec", "claim", "42"]);
    assert!(claim.to_lowercase().contains("claim"), "{claim}");

    // spec submit with a task
    let out = h.vwl_ok(
        Some("N001"),
        &["intake", "spec", "submit", "42", "--task", "M0-CLI-003"],
    );
    assert!(out.to_lowercase().contains("submitted"), "{out}");

    // status shows Specified
    let out = h.vwl_ok(None, &["intake", "status", "42"]);
    assert!(out.contains("Specified"), "{out}");
    assert!(out.contains("M0-CLI-003"), "{out}");
}

#[test]
fn closed_issue_is_skipped() {
    let h = Harness::new();
    let issue = fixture_arg("github_issue_42_closed.json");
    let out = h.vwl_ok(None, &["intake", "issue", "42", "--from-json", &issue]);
    assert!(out.contains("SkippedClosed"), "{out}");
    // nothing admitted: status must fail cleanly
    let status = h.vwl(None, &["intake", "status", "42"]);
    assert!(!status.status.success());
}

#[test]
fn projection_marker_is_skipped() {
    let h = Harness::new();
    let issue = fixture_arg("github_issue_42_projection.json");
    let out = h.vwl_ok(None, &["intake", "issue", "42", "--from-json", &issue]);
    assert!(out.contains("SkippedSelfProjection"), "{out}");
    let status = h.vwl(None, &["intake", "status", "42"]);
    assert!(!status.status.success());
}

#[test]
fn wake_id_is_recorded() {
    let h = Harness::new();
    let issue = fixture_arg("github_issue_42.json");
    h.vwl_ok(
        None,
        &[
            "intake",
            "issue",
            "42",
            "--from-json",
            &issue,
            "--wake-id",
            "wake-123",
        ],
    );
    let record = h.repo.join(".vwl/ledger/intake/INT-42.yaml");
    let raw = std::fs::read_to_string(record).unwrap();
    assert!(raw.contains("wake-123"), "{raw}");
}

// --------------------------------------------------- (2) slot chain refusal

#[test]
fn stale_fence_is_plain_language() {
    let h = Harness::new();
    let issue = fixture_arg("github_issue_42.json");
    h.vwl_ok(None, &["intake", "issue", "42", "--from-json", &issue]);

    // claim, then submit with a bogus stale fence
    let claim = h.vwl_ok(Some("N001"), &["intake", "triage", "claim", "42"]);
    assert!(claim.contains("fence"), "{claim}");

    let out = h.vwl(
        Some("N001"),
        &[
            "intake",
            "triage",
            "submit",
            "42",
            "--routing",
            "spec",
            "--fence",
            "9999",
        ],
    );
    assert!(!out.status.success(), "stale fence must be refused");
    let msg = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .to_lowercase();
    assert!(
        msg.contains("stale") || msg.contains("fence"),
        "plain-language stale-fence error expected, got: {msg}"
    );
}

#[test]
fn triage_routings_are_supported() {
    for routing in ["spec", "direct", "human", "not-actionable"] {
        let h = Harness::new();
        let issue = fixture_arg("github_issue_42.json");
        h.vwl_ok(None, &["intake", "issue", "42", "--from-json", &issue]);
        h.vwl_ok(Some("N001"), &["intake", "triage", "claim", "42"]);
        let out = h.vwl(
            Some("N001"),
            &["intake", "triage", "submit", "42", "--routing", routing],
        );
        assert!(
            out.status.success(),
            "routing {routing} failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

// ------------------------------------------------------- (3) review gap note

#[test]
fn intake_help_documents_review_gap() {
    let h = Harness::new();
    let out = h.vwl_ok(None, &["intake", "--help"]);
    let lower = out.to_lowercase();
    assert!(
        lower.contains("vwl review") || lower.contains("review"),
        "intake --help must mention the vwl review gap: {out}"
    );
    assert!(
        lower.contains("gap") || lower.contains("not") || lower.contains("no review-target"),
        "intake --help must document the gap: {out}"
    );
}

// ---------------------------------------------------- network-free gh fetch

/// Build a fake `gh` on PATH that records its args and emits `fixture`. No network.
fn fake_gh(dir: &Path, fixture: &Path, argv_log: &Path) -> String {
    let bin = dir.join("fake-gh-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let script = bin.join("gh");
    let log = argv_log.to_string_lossy();
    let fix = fixture.to_string_lossy();
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{log}\"\ncat \"{fix}\"\nexit 0\n"),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

#[test]
fn gh_fetch_uses_project_repo_identity_and_endpoint() {
    let h = Harness::new();
    let argv_log = h._tmp.path().join("gh_args.log");
    let path = fake_gh(h._tmp.path(), &fixture("github_issue_42.json"), &argv_log);

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vwl"));
    cmd.args(["intake", "issue", "42"])
        .current_dir(&h.repo)
        .env("VWL_HOME", &h.home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env_remove("VWL_NODE")
        .env("PATH", &path);
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Admitted"), "{stdout}");

    // `gh api repos/<project repo identity>/issues/<n>`
    let args = std::fs::read_to_string(&argv_log).unwrap();
    let mut lines = args.lines();
    assert_eq!(lines.next(), Some("api"), "{args}");
    assert_eq!(lines.next(), Some("repos/acme/widgets/issues/42"), "{args}");
}

// ------------------------------------------------- routing label surfacing

#[test]
fn triaged_status_shows_routing_label() {
    let h = Harness::new();
    let issue = fixture_arg("github_issue_42.json");
    h.vwl_ok(None, &["intake", "issue", "42", "--from-json", &issue]);
    h.vwl_ok(Some("N001"), &["intake", "triage", "claim", "42"]);
    h.vwl_ok(
        Some("N001"),
        &["intake", "triage", "submit", "42", "--routing", "spec"],
    );
    let out = h.vwl_ok(None, &["intake", "status", "42"]);
    assert!(out.contains("routing: Spec"), "{out}");
}

// --------------------------------------------------- acting node resolution

#[test]
fn explicit_node_flag_is_used_when_no_env() {
    let h = Harness::new();
    let issue = fixture_arg("github_issue_42.json");
    h.vwl_ok(None, &["intake", "issue", "42", "--from-json", &issue]);
    // no VWL_NODE; explicit --node N001
    let claim = h.vwl_ok(None, &["intake", "triage", "claim", "42", "--node", "N001"]);
    assert!(claim.contains("N001"), "{claim}");
    // second node still refused while N001 holds
    let refused = h.vwl(None, &["intake", "triage", "claim", "42", "--node", "N002"]);
    assert!(!refused.status.success());
}
