use serde_json::Value;
use std::fs;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::{HarnessRefreshEngine, HarnessRefreshOptions};

#[test]
fn test_harness_refresh_all_is_idempotent_and_preserves_user_hooks_and_mcp() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Pre-existing user hooks & MCP configs that MUST NOT be clobbered
    fs::create_dir_all(temp.path().join(".agents")).unwrap();
    fs::write(
        temp.path().join(".agents/hooks.json"),
        r#"{
  "my-custom-hook": {
    "PreToolUse": [{ "type": "command", "command": "echo keep-me" }]
  }
}"#,
    )
    .unwrap();

    fs::write(
        temp.path().join(".git/hooks/pre-commit"),
        "#!/bin/sh\necho user-custom-lint\n",
    )
    .unwrap();

    fs::write(
        temp.path().join(".mcp.json"),
        r#"{
  "mcpServers": {
    "my-postgres": { "command": "npx", "args": ["pg-mcp"] }
  }
}"#,
    )
    .unwrap();

    fs::write(
        temp.path().join("opencode.json"),
        r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "my-docs": { "type": "local", "command": ["echo", "docs"] }
  }
}"#,
    )
    .unwrap();

    let first = HarnessRefreshEngine::refresh(temp.path(), &HarnessRefreshOptions::default())
        .expect("initial harness refresh should succeed");
    assert_eq!(first.harnesses.len(), 6);
    assert_eq!(first.roles, vec!["spec-writer", "developer", "validator"]);
    assert!(first.secret_isolation_enforced);

    // Custom hook & VWL readiness hook coexist
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(temp.path().join(".agents/hooks.json")).unwrap())
            .unwrap();
    assert!(hooks.get("my-custom-hook").is_some());
    assert!(hooks.get("vwl-readiness-check").is_some());

    // Custom git pre-commit script & VWL fenced pre-commit check coexist
    let precommit = fs::read_to_string(temp.path().join(".git/hooks/pre-commit")).unwrap();
    assert!(precommit.contains("user-custom-lint"));
    assert!(precommit.contains("vwl verify precommit"));

    // Slash commands & isolated subagents installed
    assert!(temp.path().join(".claude/commands/spec.md").exists());
    assert!(temp.path().join(".claude/agents/vwl-validator.md").exists());
    assert!(temp.path().join(".opencode/command/triage.md").exists());
    assert!(temp
        .path()
        .join(".opencode/agent/vwl-developer.md")
        .exists());
    assert!(temp
        .path()
        .join(".gemini/commands/vwl-doctor.toml")
        .exists());
    assert!(temp.path().join(".agents/commands/promote.md").exists());

    // Role-scoped MCP secret isolation: developer & validator NEVER receive vwl-stripe
    let dev_mcp = fs::read_to_string(temp.path().join(".vwl/mcp/developer.json")).unwrap();
    let val_mcp = fs::read_to_string(temp.path().join(".vwl/mcp/validator.json")).unwrap();
    let op_mcp = fs::read_to_string(temp.path().join(".vwl/mcp/operator-treasury.json")).unwrap();
    assert!(!dev_mcp.contains("STRIPE_SECRET_KEY"));
    assert!(!val_mcp.contains("STRIPE_SECRET_KEY"));
    assert!(op_mcp.contains("vwl-stripe"));
    assert!(op_mcp.contains("${STRIPE_SECRET_KEY}"));

    // Non-destructive MCP config preservation
    let claude_mcp: Value =
        serde_json::from_str(&fs::read_to_string(temp.path().join(".mcp.json")).unwrap()).unwrap();
    assert!(claude_mcp["mcpServers"].get("my-postgres").is_some());
    assert!(claude_mcp["mcpServers"].get("github").is_some());

    let oc_mcp: Value =
        serde_json::from_str(&fs::read_to_string(temp.path().join("opencode.json")).unwrap())
            .unwrap();
    assert_eq!(oc_mcp["$schema"], "https://opencode.ai/config.json");
    assert!(oc_mcp["mcp"].get("my-docs").is_some());
    assert!(oc_mcp["mcp"].get("github").is_some());

    // Repeat run is idempotent (no duplicate pre-commit fences)
    let _second = HarnessRefreshEngine::refresh(temp.path(), &HarnessRefreshOptions::default())
        .expect("second refresh should succeed");
    let precommit_after = fs::read_to_string(temp.path().join(".git/hooks/pre-commit")).unwrap();
    assert_eq!(precommit_after.matches("# VWL:PRECOMMIT:START").count(), 1);
}

#[test]
fn test_harness_refresh_refuses_to_clobber_malformed_hooks_json() {
    let temp = tempdir().unwrap();
    fs::create_dir_all(temp.path().join(".agents")).unwrap();
    fs::write(temp.path().join(".agents/hooks.json"), "{ not valid json").unwrap();

    let err = HarnessRefreshEngine::refresh(temp.path(), &HarnessRefreshOptions::default())
        .expect_err("malformed hooks.json must fail cleanly");
    assert!(err.to_string().contains("malformed .agents/hooks.json"));
    assert_eq!(
        fs::read_to_string(temp.path().join(".agents/hooks.json")).unwrap(),
        "{ not valid json"
    );
}
