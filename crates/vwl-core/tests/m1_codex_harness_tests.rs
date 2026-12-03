use std::fs;
use tempfile::tempdir;
use vwl_core::provenance::HarnessCapabilityMatrix;
use vwl_core::{HarnessRefreshEngine, HarnessRefreshOptions};

#[test]
fn test_codex_capability_matrix_and_idempotent_refresh() {
    let caps = HarnessCapabilityMatrix::for_harness("codex");
    assert_eq!(caps.harness, "codex");
    assert!(caps.supports_model_selection);
    assert!(caps.supports_effort_control);
    assert!(caps.supports_subagent_parent_id);
    assert!(caps.supports_sandbox_env);

    let temp = tempdir().unwrap();
    fs::write(
        temp.path().join("AGENTS.md"),
        "# Custom Repository Rules\nKeep manual coding conventions.\n",
    )
    .unwrap();
    fs::create_dir_all(temp.path().join(".codex")).unwrap();
    fs::write(
        temp.path().join(".codex/config.toml"),
        "model = \"gpt-5-codex\"\n",
    )
    .unwrap();

    let opts = HarnessRefreshOptions {
        harness: "codex".to_string(),
        include_git_hook: false,
        ..Default::default()
    };
    HarnessRefreshEngine::refresh(temp.path(), &opts).unwrap();
    HarnessRefreshEngine::refresh(temp.path(), &opts).unwrap();

    assert!(temp
        .path()
        .join(".agents/skills/tdd-mutation-testing/SKILL.md")
        .exists());
    assert!(temp.path().join(".agents/prompts/spec-writer.md").exists());
    assert!(temp.path().join(".agents/commands/spec.md").exists());

    let agents_md = fs::read_to_string(temp.path().join("AGENTS.md")).unwrap();
    assert!(agents_md.contains("Keep manual coding conventions."));
    assert_eq!(agents_md.matches("<!-- VWL:CODEX:START -->").count(), 1);

    let codex_toml = fs::read_to_string(temp.path().join(".codex/config.toml")).unwrap();
    assert!(codex_toml.contains("model = \"gpt-5-codex\""));
    assert!(codex_toml.contains("[mcp_servers.github]"));
    assert_eq!(codex_toml.matches("# VWL:MCP:START").count(), 1);
}
