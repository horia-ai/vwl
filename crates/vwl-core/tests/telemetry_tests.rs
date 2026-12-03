use tempfile::tempdir;
use vwl_core::telemetry::{
    sanitize_telemetry_arg, AssociationRelation, CapabilityKind, CapabilityOutcome, CapabilityUse,
    CostValue, ExecutionRecipe, McpUseRecord, SkillUseRecord, TelemetryProjector, TelemetryScope,
    TelemetryStore, TelemetryValue, ToolUseRecord,
};
use vwl_core::{ModelProvenance, ProviderProvenance, ReasoningProvenance};

fn sample_recipe(
    recipe_id: &str,
    exec_id: &str,
    wu_id: &str,
    node_id: &str,
    cost: CostValue,
    tokens_in: TelemetryValue,
    tokens_out: TelemetryValue,
) -> ExecutionRecipe {
    ExecutionRecipe::new(
        recipe_id,
        exec_id,
        wu_id,
        node_id,
        "vwl.developer/v1",
        "sha256:plan-dev-v1",
        "opencode",
        ProviderProvenance::new("anthropic", Some("anthropic".to_string())),
        ModelProvenance::new(
            "claude-sonnet-4",
            Some("claude-sonnet-4-20250514".to_string()),
            Some("claude".to_string()),
        ),
        ReasoningProvenance::new(Some("high".to_string()), Some("high".to_string()), None),
        vec![SkillUseRecord {
            skill_id: "tdd-mutation-testing".to_string(),
            version: "1.0.0".to_string(),
            content_digest: "sha256:skill-tdd".to_string(),
            invocations: 1,
        }],
        vec![McpUseRecord {
            server_name: "github-public".to_string(),
            tool_name: "get_issue".to_string(),
            schema_digest: "sha256:mcp-gh".to_string(),
            invocations: 2,
        }],
        vec![ToolUseRecord {
            tool_id: "cargo-test".to_string(),
            version: "1.82.0".to_string(),
            command_class: "test".to_string(),
            invocations: 3,
        }],
        1450,
        tokens_in,
        tokens_out,
        cost,
        Some(true),
        1_735_000_100,
    )
    .expect("construct ExecutionRecipe")
}

#[test]
fn test_execution_recipe_unknown_tokens_cost_and_secret_safe_capability_use() {
    let temp = tempdir().unwrap();
    let store = TelemetryStore::new(temp.path());

    // 1. Recipe with unavailable provider cost/tokens MUST stay Unknown ("unknown"), never invented 0
    let unknown_recipe = sample_recipe(
        "RCPT-001",
        "exec-1",
        "WU-1",
        "node-dev-1",
        CostValue::Unknown,
        TelemetryValue::Unknown,
        TelemetryValue::Unknown,
    );
    assert_eq!(
        serde_json::to_value(unknown_recipe.cost).unwrap(),
        serde_json::json!("unknown")
    );
    assert_eq!(
        serde_json::to_value(unknown_recipe.input_tokens).unwrap(),
        serde_json::json!("unknown")
    );
    assert!(
        unknown_recipe.recipe_digest.starts_with("sha256:")
            || unknown_recipe.recipe_digest.len() == 64
    );

    store.save_recipe(&unknown_recipe).expect("save recipe");

    // 2. Known cost & token recipe for aggregation check
    let known_recipe = sample_recipe(
        "RCPT-002",
        "exec-2",
        "WU-2",
        "node-dev-1",
        CostValue::UsdMicros(25_000),
        TelemetryValue::Known(1200),
        TelemetryValue::Known(450),
    );
    store.save_recipe(&known_recipe).expect("save known recipe");

    // 3. Secret-safe CapabilityUse redaction + idempotency
    let raw_args = vec![
        "cargo test".to_string(),
        "--api-key=sk-live-supersecretvalue123456789".to_string(),
        "GITHUB_TOKEN=ghp_1234567890abcdefghijklmnopqrstuv".to_string(),
        "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig".to_string(),
    ];
    let use_event = CapabilityUse::new_redacted(
        "CAP-001",
        "exec-1",
        "WU-1",
        "node-dev-1",
        "vwl.developer/v1",
        CapabilityKind::Tool,
        "cargo-test",
        "1.82.0",
        "sha256:tool-cargo",
        Some("test".to_string()),
        &raw_args,
        420,
        CapabilityOutcome::Succeeded,
        1_735_000_110,
    )
    .expect("create CapabilityUse");

    let serialized = serde_yaml::to_string(&use_event).unwrap();
    assert!(!serialized.contains("sk-live-supersecretvalue123456789"));
    assert!(!serialized.contains("ghp_1234567890"));
    assert!(!serialized.contains("eyJhbGciOiJIUzI1NiJ9"));
    assert!(serialized.contains("[REDACTED]"));
    assert_eq!(
        sanitize_telemetry_arg("PASSWORD=hunter2"),
        "PASSWORD=[REDACTED]"
    );

    // First write -> true; identical replay -> Ok(false) (idempotent); conflicting payload -> Err
    assert!(store.record_use(&use_event).expect("first record"));
    assert!(!store.record_use(&use_event).expect("idempotent replay"));

    let mut conflicting = use_event.clone();
    conflicting.duration_ms = 9999;
    assert!(store.record_use(&conflicting).is_err());

    // 4. Reject saving unredacted raw secret manually injected into sanitized_args
    let mut poisoned = use_event.clone();
    poisoned.event_id = "CAP-POISON".to_string();
    poisoned.sanitized_args = vec!["AWS_SECRET=AKIAIOSFODNN7EXAMPLE".to_string()];
    assert!(store.record_use(&poisoned).is_err());
}

#[test]
fn test_telemetry_projector_zero_backend_metrics_and_association_not_causation() {
    let temp = tempdir().unwrap();
    let store = TelemetryStore::new(temp.path());

    store
        .save_recipe(&sample_recipe(
            "RCPT-A",
            "exec-a",
            "WU-10",
            "node-dev-1",
            CostValue::UsdMicros(15_000),
            TelemetryValue::Known(1000),
            TelemetryValue::Known(300),
        ))
        .unwrap();
    store
        .save_recipe(&sample_recipe(
            "RCPT-B",
            "exec-b",
            "WU-11",
            "node-dev-2",
            CostValue::Unknown,
            TelemetryValue::Unknown,
            TelemetryValue::Known(200),
        ))
        .unwrap();

    let cap_skill = CapabilityUse::new_redacted(
        "CAP-SKILL-1",
        "exec-a",
        "WU-10",
        "node-dev-1",
        "vwl.developer/v1",
        CapabilityKind::Skill,
        "tdd-mutation-testing",
        "1.0.0",
        "sha256:skill-tdd",
        None,
        &["check".to_string()],
        120,
        CapabilityOutcome::Succeeded,
        1_735_000_200,
    )
    .unwrap();
    store.record_use(&cap_skill).unwrap();

    let summary = TelemetryProjector::project(temp.path()).expect("project metrics");
    assert_eq!(summary.total_recipes, 2);
    assert_eq!(summary.total_capability_uses, 1);
    assert_eq!(summary.known_cost_micros, 15_000);
    assert_eq!(summary.unknown_cost_recipes, 1);
    assert_eq!(summary.unknown_token_recipes, 1);

    // Dimensions covered cleanly
    assert_eq!(summary.by_node.len(), 2);
    assert_eq!(summary.by_wu.len(), 2);
    assert_eq!(summary.by_skill.len(), 1);
    assert_eq!(summary.by_mcp.len(), 1);
    assert_eq!(summary.by_tool.len(), 1);
    assert_eq!(summary.by_model.len(), 1);
    assert_eq!(summary.by_roleplan.len(), 1);

    // Association guardrail: strictly USED_IN / ASSOCIATED_WITH, never CAUSED
    for dim in summary
        .by_node
        .iter()
        .chain(summary.by_skill.iter())
        .chain(summary.by_model.iter())
    {
        assert!(matches!(
            dim.relation,
            AssociationRelation::UsedIn | AssociationRelation::AssociatedWith
        ));
        assert_eq!(dim.disclaimer, "ASSOCIATION_ONLY_NOT_CAUSATION");
    }

    let node_filtered =
        TelemetryProjector::filter(temp.path(), TelemetryScope::Node, Some("node-dev-2")).unwrap();
    assert_eq!(node_filtered.len(), 1);
    assert_eq!(node_filtered[0].unknown_cost_count, 1);
    assert_eq!(node_filtered[0].unknown_token_count, 1);
}
