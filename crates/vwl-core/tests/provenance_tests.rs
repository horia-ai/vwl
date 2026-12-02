use tempfile::tempdir;
use vwl_core::provenance::{
    assert_independent_executions, AIExecutionProvenance, ExecutionProvenanceStore,
    HarnessCapabilityMatrix, HarnessInfo, ModelProvenance, ProviderProvenance, ReasoningProvenance,
    UNKNOWN_PROVENANCE,
};

#[test]
fn test_harness_capability_matrix_and_unknown_fallback_honesty() {
    let opencode_caps = HarnessCapabilityMatrix::for_harness("opencode");
    assert_eq!(opencode_caps.harness, "opencode");
    assert!(opencode_caps.supports_model_selection);
    assert!(opencode_caps.supports_subagent_parent_id);

    let gemini_caps = HarnessCapabilityMatrix::for_harness("gemini");
    assert_eq!(gemini_caps.harness, "gemini");
    assert!(gemini_caps.supports_model_selection);
    let claude_caps = HarnessCapabilityMatrix::for_harness("claude");
    assert!(claude_caps.supports_resolved_model_observation);
    let copilot_caps = HarnessCapabilityMatrix::for_harness("copilot");
    assert!(!copilot_caps.supports_model_selection);
    let custom_caps = HarnessCapabilityMatrix::for_harness("custom-runner");
    assert!(!custom_caps.supports_sandbox_env);

    let dir = tempdir().unwrap();
    let store = ExecutionProvenanceStore::new(dir.path());

    // When resolved fields are None/blank, provenance MUST record literal "UNKNOWN" (never fabricate)
    let prov = AIExecutionProvenance::new(
        "EX-PROV-101",
        None,
        HarnessInfo {
            name: "opencode".to_string(),
            version: "1.0.0".to_string(),
            adapter_version: "0.1.0".to_string(),
        },
        ProviderProvenance::new("google", None),
        ModelProvenance::new("gemini-2.5-pro", Some("   ".to_string()), None),
        ReasoningProvenance::new(Some("high".to_string()), None, None),
        "developer",
        "sha256:agent",
        "sha256:prompt",
        "sha256:skills",
        "sha256:tools",
        "sha256:ctx",
        "sha256:sbx",
    )
    .unwrap();

    assert_eq!(prov.provider.requested, "google");
    assert_eq!(prov.provider.resolved, UNKNOWN_PROVENANCE);
    assert_eq!(prov.model.requested, "gemini-2.5-pro");
    assert_eq!(prov.model.resolved, UNKNOWN_PROVENANCE);
    assert_eq!(prov.model.family, UNKNOWN_PROVENANCE);
    assert_eq!(prov.reasoning.requested_effort.as_deref(), Some("high"));
    assert_eq!(prov.reasoning.resolved_effort, UNKNOWN_PROVENANCE);

    store.save(&prov).unwrap();
    let loaded = store.get("EX-PROV-101").unwrap();
    assert_eq!(loaded, prov);
    assert_eq!(store.list().unwrap().len(), 1);
}

#[test]
fn test_same_provider_gemini_developer_vs_validator_independence_enforced() {
    let dev = AIExecutionProvenance::new(
        "EX-DEV-1",
        None,
        HarnessInfo {
            name: "opencode".to_string(),
            version: "1.0.0".to_string(),
            adapter_version: "0.1.0".to_string(),
        },
        ProviderProvenance::new("google", Some("google".to_string())),
        ModelProvenance::new(
            "gemini-2.5-flash",
            Some("gemini-2.5-flash".to_string()),
            Some("gemini-2.5".to_string()),
        ),
        ReasoningProvenance::new(
            Some("medium".to_string()),
            Some("medium".to_string()),
            Some("thinking_budget=medium".to_string()),
        ),
        "developer",
        "sha256:a1",
        "sha256:p1",
        "sha256:s1",
        "sha256:t1",
        "sha256:c1",
        "sha256:sbx1",
    )
    .unwrap();

    let val = AIExecutionProvenance::new(
        "EX-VAL-1",
        None,
        HarnessInfo {
            name: "opencode".to_string(),
            version: "1.0.0".to_string(),
            adapter_version: "0.1.0".to_string(),
        },
        ProviderProvenance::new("google", Some("google".to_string())),
        ModelProvenance::new(
            "gemini-2.5-pro",
            Some("gemini-2.5-pro".to_string()),
            Some("gemini-2.5".to_string()),
        ),
        ReasoningProvenance::new(
            Some("high".to_string()),
            Some("high".to_string()),
            Some("thinking_budget=high".to_string()),
        ),
        "validator:integration",
        "sha256:a2",
        "sha256:p2",
        "sha256:s2",
        "sha256:t2",
        "sha256:c2",
        "sha256:sbx2",
    )
    .unwrap();

    // Same provider (google) is permitted during B0-B5 when execution, role, and context differ
    assert_eq!(dev.provider.resolved, "google");
    assert_eq!(dev.model.resolved, "gemini-2.5-flash");
    assert_eq!(dev.reasoning.resolved_effort, "medium");
    assert!(assert_independent_executions(&dev, &val).is_ok());

    // Self-approval by identical execution_id or identical context/role must fail
    let mut same_ex = val.clone();
    same_ex.execution_id = dev.execution_id.clone();
    assert!(assert_independent_executions(&dev, &same_ex).is_err());

    let mut same_ctx = val.clone();
    same_ctx.context_manifest_digest = dev.context_manifest_digest.clone();
    assert!(assert_independent_executions(&dev, &same_ctx).is_err());

    let mut same_role = val.clone();
    same_role.role = dev.role.clone();
    assert!(assert_independent_executions(&dev, &same_role).is_err());

    assert!(AIExecutionProvenance::new(
        "",
        None,
        dev.harness.clone(),
        dev.provider.clone(),
        dev.model.clone(),
        dev.reasoning.clone(),
        "developer",
        "a",
        "p",
        "s",
        "t",
        "c",
        "sbx"
    )
    .is_err());
    assert!(AIExecutionProvenance::new(
        "EX-X",
        None,
        dev.harness.clone(),
        dev.provider.clone(),
        dev.model.clone(),
        dev.reasoning.clone(),
        "",
        "a",
        "p",
        "s",
        "t",
        "c",
        "sbx"
    )
    .is_err());

    let dir = tempdir().unwrap();
    let store = ExecutionProvenanceStore::new(dir.path());
    assert!(store.get("NONEXISTENT").is_err());
}
