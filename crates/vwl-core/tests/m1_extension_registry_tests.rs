use std::fs;
use std::path::Path;
use tempfile::tempdir;
use vwl_core::extensions::{ExtensionRegistry, McpSpec};
use vwl_core::{HarnessRefreshEngine, HarnessRefreshOptions};

fn skill(root: &Path, name: &str, body: &str) -> std::path::PathBuf {
    let dir = root.join(".opencode").join("skills").join(name);
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join("SKILL.md");
    fs::write(
        &p,
        format!("---\nname: {name}\ndescription: custom\n---\n{body}\n"),
    )
    .unwrap();
    p
}

fn mcp(name: &str, env: &[(&str, &str)]) -> McpSpec {
    McpSpec {
        name: name.to_string(),
        command: vec!["node".to_string(), "server.js".to_string()],
        env: env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    }
}

fn refresh(root: &Path) {
    HarnessRefreshEngine::refresh(root, &HarnessRefreshOptions::default()).unwrap();
}

#[test]
fn test_skill_is_registered_with_digest_and_tamper_is_detected() {
    let t = tempdir().unwrap();
    let p = skill(t.path(), "my-skill", "v1");
    let reg = ExtensionRegistry::new(t.path());
    let entry = reg
        .add_skill(&p, &["developer".to_string(), "validator".to_string()])
        .unwrap();
    assert_eq!(entry.name, "my-skill");
    assert_eq!(entry.sha256.len(), 64);
    assert!(t.path().join(".vwl/extensions.yaml").exists());
    assert!(reg.verify().unwrap().is_empty());
    fs::write(&p, "---\nname: my-skill\n---\nEVIL\n").unwrap();
    let problems = reg.verify().unwrap();
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0].contains("my-skill") && problems[0].contains("digest"),
        "{problems:?}"
    );
}

#[test]
fn test_registration_rejects_shadowing_bad_paths_and_unknown_roles() {
    let t = tempdir().unwrap();
    let reg = ExtensionRegistry::new(t.path());
    let shadow = skill(t.path(), "tdd-mutation-testing", "shadow");
    let err = reg
        .add_skill(&shadow, &["developer".to_string()])
        .unwrap_err()
        .to_string();
    assert!(err.contains("built-in"), "{err}");
    assert!(reg
        .add_skill(&t.path().join("nope/SKILL.md"), &["developer".to_string()])
        .is_err());
    let ok = skill(t.path(), "fine-skill", "x");
    assert!(reg.add_skill(&ok, &["wizard".to_string()]).is_err());
    assert!(reg.add_skill(&ok, &[]).is_err());
}

#[test]
fn test_mcp_secrets_must_be_references_and_stripe_is_operator_only() {
    let t = tempdir().unwrap();
    let reg = ExtensionRegistry::new(t.path());
    // Assembled at runtime so no scannable secret literal exists in source.
    let fake = format!("{}_{}_{}", "sk", "live", "4eC39HqLyjWDarjtT1zdp7dc");
    let literal = mcp("my-mcp", &[("API_KEY", fake.as_str())]);
    let err = reg
        .add_mcp(&literal, &["developer".to_string()])
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("reference") || err.contains("SECRET_DETECTED"),
        "{err}"
    );
    let plain_literal = mcp("my-mcp", &[("API_KEY", "hunter2hunter2hunter2")]);
    assert!(reg
        .add_mcp(&plain_literal, &["developer".to_string()])
        .is_err());
    let good = mcp("my-mcp", &[("API_KEY", "${MY_API_KEY}")]);
    assert!(reg.add_mcp(&good, &["developer".to_string()]).is_ok());
    assert!(reg
        .add_mcp(&mcp("vwl-stripe", &[]), &["developer".to_string()])
        .is_err());
    assert!(reg
        .add_mcp(&mcp("github", &[]), &["developer".to_string()])
        .is_err());
    // Re-adding an identical entry is idempotent; a conflicting one is rejected.
    assert!(reg.add_mcp(&good, &["developer".to_string()]).is_ok());
    let conflicting = McpSpec {
        command: vec!["other".to_string()],
        ..good.clone()
    };
    assert!(reg
        .add_mcp(&conflicting, &["developer".to_string()])
        .is_err());
}

#[test]
fn test_role_profiles_expose_only_allowed_extensions() {
    let t = tempdir().unwrap();
    let reg = ExtensionRegistry::new(t.path());
    let p = skill(t.path(), "dev-only", "x");
    reg.add_skill(&p, &["developer".to_string()]).unwrap();
    reg.add_mcp(
        &mcp("dev-mcp", &[("TOKEN", "${DEV_TOKEN}")]),
        &["developer".to_string()],
    )
    .unwrap();
    reg.add_mcp(&mcp("val-mcp", &[]), &["validator".to_string()])
        .unwrap();
    let dev = reg.role_profile("developer").unwrap();
    assert_eq!(dev.skills, vec!["dev-only".to_string()]);
    assert_eq!(
        dev.mcps.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        vec!["dev-mcp"]
    );
    let val = reg.role_profile("validator").unwrap();
    assert!(val.skills.is_empty());
    assert_eq!(
        val.mcps.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        vec!["val-mcp"]
    );
}

#[test]
fn test_harness_refresh_renders_registered_extensions_into_role_profiles_only() {
    let t = tempdir().unwrap();
    std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(t.path())
        .env_remove("GIT_DIR")
        .status()
        .unwrap();
    let reg = ExtensionRegistry::new(t.path());
    let p = skill(t.path(), "dev-only", "x");
    reg.add_skill(&p, &["developer".to_string()]).unwrap();
    reg.add_mcp(
        &mcp("dev-mcp", &[("TOKEN", "${DEV_TOKEN}")]),
        &["developer".to_string()],
    )
    .unwrap();
    refresh(t.path());
    let read = |f: &str| fs::read_to_string(t.path().join(".vwl/mcp").join(f)).unwrap();
    let dev = read("developer.json");
    assert!(
        dev.contains("dev-mcp") && dev.contains("${DEV_TOKEN}") && dev.contains("dev-only"),
        "{dev}"
    );
    for other in [
        "validator.json",
        "spec-writer.json",
        "operator-treasury.json",
    ] {
        let c = read(other);
        assert!(
            !c.contains("dev-mcp") && !c.contains("dev-only"),
            "{other}: {c}"
        );
    }
    let before = dev.clone();
    refresh(t.path());
    assert_eq!(read("developer.json"), before, "refresh must be idempotent");
}
