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

    // 1. Assert exact numeric accumulation across recipes & uses (kills +=/*=/-= and observe_use mutants)
    let skill_filtered = TelemetryProjector::filter(
        temp.path(),
        TelemetryScope::Skill,
        Some("tdd-mutation-testing"),
    )
    .unwrap();
    assert_eq!(skill_filtered.len(), 1);
    assert_eq!(skill_filtered[0].recipes_count, 2);
    assert_eq!(skill_filtered[0].invocations, 3); // 1 from RCPT-A + 1 from RCPT-B + 1 CAP-SKILL-1
    assert_eq!(skill_filtered[0].confirmed_count, 2);
    assert_eq!(skill_filtered[0].failed_count, 0);
    assert_eq!(skill_filtered[0].total_duration_ms, 1450 * 2 + 120);
    assert_eq!(skill_filtered[0].known_cost_micros, 15_000);
    assert_eq!(skill_filtered[0].unknown_cost_count, 1);
    assert_eq!(skill_filtered[0].unknown_token_count, 1);

    // Failed recipe + failed CapabilityUse accumulation
    store
        .save_recipe(&sample_recipe(
            "RCPT-C",
            "exec-c",
            "WU-12",
            "node-dev-1",
            CostValue::UsdMicros(5_000),
            TelemetryValue::Known(10),
            TelemetryValue::Known(20),
        ))
        .unwrap();
    let mut failed_recipe = sample_recipe(
        "RCPT-D",
        "exec-d",
        "WU-13",
        "node-dev-1",
        CostValue::UsdMicros(2_000),
        TelemetryValue::Known(15),
        TelemetryValue::Known(25),
    );
    failed_recipe.confirmed = Some(false);
    failed_recipe.recipe_digest = failed_recipe.compute_digest();
    store.save_recipe(&failed_recipe).unwrap();

    let cap_fail = CapabilityUse::new_redacted(
        "CAP-SKILL-FAIL",
        "exec-d",
        "WU-13",
        "node-dev-1",
        "vwl.developer/v1",
        CapabilityKind::Skill,
        "tdd-mutation-testing",
        "1.0.0",
        "sha256:skill-tdd",
        None,
        &["check-fail".to_string()],
        80,
        CapabilityOutcome::Failed,
        1_735_000_250,
    )
    .unwrap();
    store.record_use(&cap_fail).unwrap();

    let skill_after = TelemetryProjector::filter(
        temp.path(),
        TelemetryScope::Skill,
        Some("tdd-mutation-testing"),
    )
    .unwrap();
    assert_eq!(skill_after[0].failed_count, 2); // 1 failed recipe + 1 failed use
    assert_eq!(skill_after[0].invocations, 6);
    assert_eq!(skill_after[0].known_cost_micros, 22_000);

    let node1_after =
        TelemetryProjector::filter(temp.path(), TelemetryScope::Node, Some("node-dev-1")).unwrap();
    assert_eq!(node1_after[0].confirmed_count, 2);
    assert_eq!(node1_after[0].failed_count, 1);
    assert_eq!(node1_after[0].known_cost_micros, 22_000);
}

#[test]
fn test_telemetry_validation_deserialization_and_secret_rejection_edges() {
    let temp = tempdir().unwrap();
    let store = TelemetryStore::new(temp.path());

    // CostValue::is_unknown & TelemetryValue roundtrip + invalid values
    assert!(CostValue::Unknown.is_unknown());
    assert!(!CostValue::UsdMicros(100).is_unknown());
    assert!(serde_json::from_str::<CostValue>("\"unknown\"")
        .unwrap()
        .is_unknown());
    assert_eq!(
        serde_json::from_str::<CostValue>("500").unwrap(),
        CostValue::UsdMicros(500)
    );
    assert!(serde_json::from_str::<CostValue>("-1").is_err());
    assert!(serde_json::from_str::<CostValue>("\"invalid\"").is_err());
    assert!(serde_json::from_str::<TelemetryValue>("\"unknown\"")
        .unwrap()
        .is_unknown());
    assert!(serde_json::from_str::<TelemetryValue>("-5").is_err());
    assert!(serde_json::from_str::<TelemetryValue>("\"bad\"").is_err());

    // CapabilityUse::new_redacted rejects empty identifiers individually
    for case in [
        ("", "e", "w", "n", "c"),
        ("id", "", "w", "n", "c"),
        ("id", "e", "", "n", "c"),
        ("id", "e", "w", "", "c"),
        ("id", "e", "w", "n", ""),
    ] {
        assert!(CapabilityUse::new_redacted(
            case.0,
            case.1,
            case.2,
            case.3,
            "vwl.developer/v1",
            CapabilityKind::Tool,
            case.4,
            "1.0",
            "sha256:t",
            None,
            &[],
            1,
            CapabilityOutcome::Succeeded,
            100,
        )
        .is_err());
    }

    // save_recipe rejects raw secret in provider/model individually + colon secret markers
    let mut bad_prov = sample_recipe(
        "RCPT-SEC-P",
        "e1",
        "w1",
        "n1",
        CostValue::Unknown,
        TelemetryValue::Unknown,
        TelemetryValue::Unknown,
    );
    bad_prov.provider.requested = "sk-live-abc123456789".to_string();
    bad_prov.recipe_digest = bad_prov.compute_digest();
    assert!(store.save_recipe(&bad_prov).is_err());

    let mut bad_model = sample_recipe(
        "RCPT-SEC-M",
        "e2",
        "w2",
        "n2",
        CostValue::Unknown,
        TelemetryValue::Unknown,
        TelemetryValue::Unknown,
    );
    bad_model.model.requested = "API_KEY: supersecret".to_string();
    bad_model.recipe_digest = bad_model.compute_digest();
    assert!(store.save_recipe(&bad_model).is_err());

    assert_eq!(
        sanitize_telemetry_arg("Bearer: topsecretval"),
        "Bearer: [REDACTED]"
    );
    assert!(vwl_core::contains_raw_secret("TOKEN: mytokenval"));
    assert!(!vwl_core::contains_raw_secret("[REDACTED] safe-value"));
    assert!(vwl_core::contains_raw_secret("[REDACTED] ghp_leaked12345"));
}
