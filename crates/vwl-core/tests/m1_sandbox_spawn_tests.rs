use std::fs;
use std::path::Path;
use tempfile::tempdir;
use vwl_core::spawn_isolation::{IsolationLevel, SpawnIsolation};

fn project(root: &Path) {
    fs::create_dir_all(root.join(".vwl/mcp")).unwrap();
    fs::write(
        root.join(".vwl/mcp/developer.json"),
        r#"{"role":"developer","mcpServers":{"dev-mcp":{"command":"node","args":["dev.js"],"env":{"TOKEN":"${DEV_TOKEN}"}}}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".vwl/mcp/validator.json"),
        r#"{"role":"validator","mcpServers":{"val-mcp":{"command":"node","args":["val.js"]}}}"#,
    )
    .unwrap();
    // Project-level harness config contains servers for every role (and the user's own).
    fs::write(
        root.join("opencode.json"),
        r#"{"mcp":{"github":{"type":"local","command":["npx","gh"]},"dev-mcp":{"type":"local","command":["node","dev.js"]},"val-mcp":{"type":"local","command":["node","val.js"]},"my-own":{"type":"local","command":["x"]}}}"#,
    )
    .unwrap();
}

fn get<'a>(plan: &'a vwl_core::spawn_isolation::SpawnPlan, k: &str) -> Option<&'a str> {
    plan.env_set
        .iter()
        .find(|(n, _)| n == k)
        .map(|(_, v)| v.as_str())
}

#[test]
fn test_opencode_developer_gets_isolated_config_with_only_its_role_mcps() {
    let t = tempdir().unwrap();
    project(t.path());
    let plan = SpawnIsolation::plan(t.path(), "opencode", "developer").unwrap();
    assert_eq!(plan.level, IsolationLevel::Full);

    // The user's global config dir is replaced by an isolated one outside $HOME/.config.
    let xdg = get(&plan, "XDG_CONFIG_HOME").expect("XDG_CONFIG_HOME set");
    assert!(!xdg.contains(".config"), "{xdg}");
    let cfg = fs::read_to_string(Path::new(xdg).join("opencode/opencode.json")).unwrap();
    assert!(
        cfg.contains("dev-mcp") && !cfg.contains("val-mcp") && !cfg.contains("github"),
        "{cfg}"
    );

    // Project-level servers that this role may not use are explicitly disabled.
    let inline = get(&plan, "OPENCODE_CONFIG_CONTENT").expect("inline override");
    let v: serde_json::Value = serde_json::from_str(inline).unwrap();
    for off in ["github", "val-mcp", "my-own"] {
        assert_eq!(
            v["mcp"][off]["enabled"], false,
            "{off} must be disabled: {inline}"
        );
    }
    assert!(v["mcp"].get("dev-mcp").is_none() || v["mcp"]["dev-mcp"]["enabled"] != false);

    // Foreign (claude-code) skills and global agents are not pulled in.
    assert_eq!(get(&plan, "OPENCODE_DISABLE_CLAUDE_CODE"), Some("1"));
}

#[test]
fn test_validator_is_isolated_from_developer_extensions() {
    let t = tempdir().unwrap();
    project(t.path());
    let plan = SpawnIsolation::plan(t.path(), "opencode", "validator").unwrap();
    let inline: serde_json::Value =
        serde_json::from_str(get(&plan, "OPENCODE_CONFIG_CONTENT").unwrap()).unwrap();
    assert_eq!(inline["mcp"]["dev-mcp"]["enabled"], false);
    let xdg = get(&plan, "XDG_CONFIG_HOME").unwrap();
    let cfg = fs::read_to_string(Path::new(xdg).join("opencode/opencode.json")).unwrap();
    assert!(cfg.contains("val-mcp") && !cfg.contains("dev-mcp"));
}

#[test]
fn test_sensitive_environment_is_removed_for_every_harness() {
    let t = tempdir().unwrap();
    project(t.path());
    for h in ["opencode", "claude", "gemini", "copilot", "codex"] {
        let plan = SpawnIsolation::plan(t.path(), h, "developer").unwrap();
        for var in [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "STRIPE_SECRET_KEY",
            "PRIVATE_KEY",
        ] {
            assert!(
                plan.env_remove.iter().any(|v| v == var),
                "{h} must remove {var}"
            );
        }
    }
}

#[test]
fn test_claude_uses_strict_mcp_config_with_only_role_servers() {
    let t = tempdir().unwrap();
    project(t.path());
    let plan = SpawnIsolation::plan(t.path(), "claude", "developer").unwrap();
    let pos = plan
        .args
        .iter()
        .position(|a| a == "--mcp-config")
        .expect("--mcp-config");
    assert!(plan.args.iter().any(|a| a == "--strict-mcp-config"));
    let cfg = fs::read_to_string(&plan.args[pos + 1]).unwrap();
    assert!(cfg.contains("dev-mcp") && !cfg.contains("val-mcp") && !cfg.contains("github"));
    assert_eq!(plan.level, IsolationLevel::Partial);
}

#[test]
fn test_unsupported_harnesses_are_reported_not_silently_trusted_and_strict_mode_refuses() {
    let t = tempdir().unwrap();
    project(t.path());
    let plan = SpawnIsolation::plan(t.path(), "codex", "developer").unwrap();
    assert_eq!(plan.level, IsolationLevel::None);
    assert!(
        plan.notes.iter().any(|n| n.contains("not isolated")),
        "{:?}",
        plan.notes
    );
    assert!(plan.require_full().is_err());
    let full = SpawnIsolation::plan(t.path(), "opencode", "developer").unwrap();
    assert!(full.require_full().is_ok());
}

#[test]
fn test_missing_role_profile_denies_all_project_mcps_by_default() {
    let t = tempdir().unwrap();
    fs::write(
        t.path().join("opencode.json"),
        r#"{"mcp":{"github":{"type":"local","command":["x"]}}}"#,
    )
    .unwrap();
    let plan = SpawnIsolation::plan(t.path(), "opencode", "developer").unwrap();
    let v: serde_json::Value =
        serde_json::from_str(get(&plan, "OPENCODE_CONFIG_CONTENT").unwrap()).unwrap();
    assert_eq!(v["mcp"]["github"]["enabled"], false);
}
