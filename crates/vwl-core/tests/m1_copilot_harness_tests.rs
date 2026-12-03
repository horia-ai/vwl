use serde_json::Value;
use std::fs;
use tempfile::tempdir;
use vwl_core::provenance::HarnessCapabilityMatrix;
use vwl_core::{HarnessRefreshEngine, HarnessRefreshOptions};

#[test]
fn test_copilot_refresh_is_fenced_idempotent_and_wires_vscode_mcp() {
    let temp = tempdir().unwrap();
    fs::create_dir_all(temp.path().join(".github")).unwrap();
    fs::write(
        temp.path().join(".github/copilot-instructions.md"),
        "# Custom Repo Instructions\nPreserve all customer build steps.\n",
    )
    .unwrap();

    fs::create_dir_all(temp.path().join(".vscode")).unwrap();
    fs::write(
        temp.path().join(".vscode/mcp.json"),
        r#"{ "servers": { "existing-server": { "command": "echo" } } }"#,
    )
    .unwrap();

    let opts = HarnessRefreshOptions {
        harness: "copilot".to_string(),
        include_git_hook: false,
        ..Default::default()
    };
    HarnessRefreshEngine::refresh(temp.path(), &opts).unwrap();
    HarnessRefreshEngine::refresh(temp.path(), &opts).unwrap();

    let doc = fs::read_to_string(temp.path().join(".github/copilot-instructions.md")).unwrap();
    assert!(doc.contains("Preserve all customer build steps."));
    assert_eq!(doc.matches("## Skill: tdd-mutation-testing").count(), 1);
    assert_eq!(doc.matches("<!-- VWL:HARNESS-REFRESH:START -->").count(), 1);

    assert!(temp
        .path()
        .join(".github/instructions/vwl-developer.instructions.md")
        .exists());
    assert!(temp
        .path()
        .join(".github/agents/vwl-validator.agent.md")
        .exists());

    let mcp: Value =
        serde_json::from_str(&fs::read_to_string(temp.path().join(".vscode/mcp.json")).unwrap())
            .unwrap();
    assert!(mcp["servers"].get("existing-server").is_some());
    assert!(mcp["servers"].get("github").is_some());

    let caps = HarnessCapabilityMatrix::for_harness("copilot");
    assert_eq!(caps.harness, "copilot");
    assert!(caps.supports_sandbox_env);
}
