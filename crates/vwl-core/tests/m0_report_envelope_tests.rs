use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::report::{ReportBuilder, ReportCategory, ReportEnvelope, ReportInput};

fn repo(dir: &Path) {
    for var in [
        "GIT_DIR",
        "GIT_INDEX_FILE",
        "GIT_WORK_TREE",
        "GIT_PREFIX",
        "GIT_COMMON_DIR",
    ] {
        std::env::remove_var(var);
    }
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap()
        .success());
    fs::write(
        dir.join("secret_source.rs"),
        "fn private_customer_logic() {}\n",
    )
    .unwrap();
}

fn gh() -> String {
    format!("{}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8")
}

fn input(category: &str) -> ReportInput {
    ReportInput {
        category: category.to_string(),
        command: "vwl dev --task T-1".to_string(),
        error_code: Some("STALE_FENCE".to_string()),
        harness: Some("opencode".to_string()),
        role: Some("developer".to_string()),
        summary: Some("fence rejected".to_string()),
    }
}

#[test]
fn test_envelope_is_built_from_local_state_and_never_discloses_source_or_ledger() {
    let t = tempdir().unwrap();
    repo(t.path());
    let env = ReportBuilder::build(t.path(), &input("bug")).unwrap();
    assert_eq!(env.schema, "vwl.report/v1");
    assert!(env.report_id.starts_with("RPT-"));
    assert_eq!(env.category, ReportCategory::Bug);
    assert!(!env.environment.os.is_empty() && !env.environment.arch.is_empty());
    assert!(!env.product.version.is_empty() && !env.product.distribution_digest.is_empty());
    assert!(!env.disclosure.source_code && !env.disclosure.raw_ledger && !env.disclosure.secrets);
    let json = serde_json::to_string(&env).unwrap();
    assert!(!json.contains("private_customer_logic") && !json.contains("secret_source"));
    assert_eq!(env.operation.error_code.as_deref(), Some("STALE_FENCE"));
}

#[test]
fn test_seeded_secrets_and_paths_are_removed_and_recorded_as_findings() {
    let t = tempdir().unwrap();
    repo(t.path());
    let mut i = input("crash");
    i.command = format!("vwl run --token={} /Users/alice/proj", gh());
    i.summary = Some(format!(
        "failed with Authorization: Bearer {}",
        "z".repeat(30)
    ));
    let env = ReportBuilder::build(t.path(), &i).unwrap();
    let json = serde_json::to_string(&env).unwrap();
    assert!(
        !json.contains(&gh()) && !json.contains("alice") && !json.contains(&"z".repeat(30)),
        "{json}"
    );
    assert!(!env.redaction.findings.is_empty());
    let md = env.to_markdown();
    assert!(!md.contains(&gh()) && !md.contains("alice"));
}

#[test]
fn test_report_id_is_stable_digest_bound_and_tamper_evident() {
    let t = tempdir().unwrap();
    repo(t.path());
    let a = ReportBuilder::build(t.path(), &input("bug")).unwrap();
    let b = ReportBuilder::build(t.path(), &input("bug")).unwrap();
    assert_eq!(a.report_id, b.report_id);
    assert_eq!(a.digest, b.digest);
    let other = ReportBuilder::build(t.path(), &input("documentation")).unwrap();
    assert_ne!(a.report_id, other.report_id);
    assert!(a.verify_digest().is_ok());
    let mut tampered = a.clone();
    tampered.operation.command = "vwl something else".to_string();
    assert!(tampered.verify_digest().is_err());
}

#[test]
fn test_export_writes_sanitized_json_and_markdown_and_security_is_private() {
    let t = tempdir().unwrap();
    repo(t.path());
    let env = ReportBuilder::build(t.path(), &input("security")).unwrap();
    let paths = ReportBuilder::export(t.path(), &env).unwrap();
    let json = fs::read_to_string(&paths.json).unwrap();
    let md = fs::read_to_string(&paths.markdown).unwrap();
    let parsed: ReportEnvelope = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.digest, env.digest);
    assert!(
        md.contains("PRIVATE") && md.contains("do not post publicly"),
        "{md}"
    );
    assert!(!env.destination.public_issue_allowed);
    let s = vwl_core::sanitizer::Sanitizer::new();
    assert!(s.assert_clean(&json).is_ok() && s.assert_clean(&md).is_ok());
    // Reports live under .vwl/reports and never leave the machine by themselves.
    assert!(paths
        .json
        .starts_with(t.path().join(".vwl").join("reports")));
}

#[test]
fn test_bug_report_destination_is_local_export_until_submission_is_approved() {
    let t = tempdir().unwrap();
    repo(t.path());
    let env = ReportBuilder::build(t.path(), &input("bug")).unwrap();
    assert!(env.destination.public_issue_allowed);
    assert_eq!(env.destination.trusted_target, "local-export");
    assert!(ReportBuilder::build(t.path(), &input("not-a-category")).is_err());
}
