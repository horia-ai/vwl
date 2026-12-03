use std::fs;

use tempfile::tempdir;
use vwl_core::kit::{Kit, KitInstallState, KitSkillStatus};

const MANDATORY_SKILLS: &[&str] = &[
    "vwl-triage",
    "vwl-spec",
    "vwl-developer",
    "vwl-validator",
    "vwl-factory",
];

#[test]
fn test_kit_install_creates_manifest_and_is_idempotent() {
    let temp = tempdir().unwrap();

    let first = Kit::install(temp.path(), false).expect("first kit install");
    assert_eq!(first.manifest.state, KitInstallState::Created);
    assert_eq!(first.skills.len(), 5);
    assert!(first
        .skills
        .iter()
        .all(|item| item.state == KitInstallState::Created));

    let manifest_path = temp.path().join(".vwl/kit/manifest.yaml");
    assert!(manifest_path.exists());
    let manifest: serde_yaml::Value =
        serde_yaml::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["schema_version"].as_i64(), Some(1));
    assert_eq!(manifest["kit_version"].as_str(), Some("1"));
    assert_eq!(
        manifest["core_version"].as_str(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(manifest["skills"].as_sequence().map(Vec::len), Some(5));

    for skill in MANDATORY_SKILLS {
        let skill_path = temp
            .path()
            .join(".vwl/kit/skills")
            .join(skill)
            .join("SKILL.md");
        assert!(skill_path.exists(), "missing {}", skill_path.display());
    }

    let manifest_before = fs::read_to_string(&manifest_path).unwrap();
    let validator_path = temp.path().join(".vwl/kit/skills/vwl-validator/SKILL.md");
    let validator_before = fs::read_to_string(&validator_path).unwrap();

    let second = Kit::install(temp.path(), false).expect("second kit install");
    assert_eq!(second.manifest.state, KitInstallState::Unchanged);
    assert!(second
        .skills
        .iter()
        .all(|item| item.state == KitInstallState::Unchanged));
    assert_eq!(fs::read_to_string(&manifest_path).unwrap(), manifest_before);
    assert_eq!(
        fs::read_to_string(&validator_path).unwrap(),
        validator_before
    );

    let report = Kit::verify(temp.path()).expect("verify kit");
    assert!(report.manifest_present);
    assert!(report.core_version_matches);
    assert!(report
        .skills
        .iter()
        .all(|skill| skill.status == KitSkillStatus::Ok));
}

#[test]
fn test_kit_tamper_detection_preserves_without_repair_and_restores_with_repair() {
    let temp = tempdir().unwrap();
    Kit::install(temp.path(), false).expect("initial kit install");

    let validator_path = temp.path().join(".vwl/kit/skills/vwl-validator/SKILL.md");
    let original = fs::read_to_string(&validator_path).unwrap();
    fs::write(&validator_path, "tampered validator skill\n").unwrap();

    let report = Kit::verify(temp.path()).expect("verify tampered kit");
    let validator = report
        .skills
        .iter()
        .find(|skill| skill.name == "vwl-validator")
        .expect("validator skill status");
    assert_eq!(validator.status, KitSkillStatus::Modified);

    let no_repair = Kit::install(temp.path(), false).expect("install without repair");
    let validator_item = no_repair
        .skills
        .iter()
        .find(|item| item.name == "vwl-validator")
        .expect("validator install item");
    assert_eq!(validator_item.state, KitInstallState::PreservedModified);
    assert_eq!(
        fs::read_to_string(&validator_path).unwrap(),
        "tampered validator skill\n"
    );

    let repaired = Kit::install(temp.path(), true).expect("repair install");
    let validator_item = repaired
        .skills
        .iter()
        .find(|item| item.name == "vwl-validator")
        .expect("validator repair item");
    assert_eq!(validator_item.state, KitInstallState::Repaired);
    assert_eq!(fs::read_to_string(&validator_path).unwrap(), original);

    let repaired_report = Kit::verify(temp.path()).expect("verify repaired kit");
    assert!(repaired_report
        .skills
        .iter()
        .all(|skill| skill.status == KitSkillStatus::Ok));
}

#[test]
fn test_kit_missing_manifest_is_reported() {
    let temp = tempdir().unwrap();
    Kit::install(temp.path(), false).expect("initial kit install");

    fs::remove_file(temp.path().join(".vwl/kit/manifest.yaml")).unwrap();

    let report = Kit::verify(temp.path()).expect("verify without manifest");
    assert!(!report.manifest_present);
}
