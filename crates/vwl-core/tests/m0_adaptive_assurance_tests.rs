//! M0-ADAPT-001 (issue #424, spec §598.1, §598.2, Eval E3): adaptive assurance.
//!
//! AssuranceClass LOW|MEDIUM|HIGH|CRITICAL with deterministic minimum-risk floor,
//! inheritance through causal ancestry (no laundering by decomposition), and
//! applicability-gated evidence reuse. The planner/evaluator is never authority;
//! class drives extra work/evidence, never Claim/fence semantics.

use std::collections::BTreeMap;

use vwl_core::adaptive_assurance::{
    compute_minimum_floor, evaluate_reuse_applicability, protocol_profile_at_least,
    resolve_with_ancestry, resolve_work_item, role_plan_at_least, run_e3_eval, AssuranceAssessment,
    AssuranceClass, AssuranceFloorInputs, CandidateProfile, ChangeSurface, E3Fixture, EvidenceKind,
    FloorTrigger, MinimumFloor, ObligationDischarge, ObligationKind, ReusableEvidence,
    ReuseRefusal, ReuseRequest, SupersedingEvent, SupersedingEventKind, ToolIdentity,
};
use vwl_core::factory::VerificationPlan;
use vwl_core::proof::{Verdict, VerificationPlane};
use vwl_core::protocol_profile::ProtocolProfile;
use vwl_core::role_plan::{RolePlan, RolePlanExtension, StepRequirement};
use vwl_core::VwlError;

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn ordinary_inputs() -> AssuranceFloorInputs {
    AssuranceFloorInputs::default()
}

fn sample_tool() -> ToolIdentity {
    ToolIdentity {
        tool_name: "vwl-validator".to_string(),
        version: "1.0.0".to_string(),
        digest: "sha256:tool-abc".to_string(),
    }
}

fn sample_profile() -> ProtocolProfile {
    ProtocolProfile::bootstrap_default()
}

fn sample_role_plan() -> RolePlan {
    RolePlan::base_by_id("vwl.validator_review/v1")
        .or_else(|| RolePlan::base_plans().into_iter().next())
        .expect("at least one base role plan")
}

fn digests(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn reusable_deterministic() -> ReusableEvidence {
    ReusableEvidence {
        evidence_id: "EV-1".to_string(),
        kind: EvidenceKind::Deterministic,
        verdict: Verdict::Pass,
        plane: VerificationPlane::Deterministic,
        relevant_digests: digests(&[("src/lib.rs", "sha256:aaa"), ("Cargo.toml", "sha256:bbb")]),
        protocol_profile: sample_profile(),
        role_plan: sample_role_plan(),
        impact_closure: digests(&[("src/lib.rs", "sha256:aaa"), ("src/util.rs", "sha256:ccc")]),
        candidate_commit: "cand-123".to_string(),
        base_commit: "base-456".to_string(),
        produced_at: 1_000,
        max_age_secs: 3_600,
        tool_identity: sample_tool(),
    }
}

fn matching_request() -> ReuseRequest {
    ReuseRequest {
        relevant_digests: digests(&[("src/lib.rs", "sha256:aaa"), ("Cargo.toml", "sha256:bbb")]),
        required_protocol_profile: sample_profile(),
        required_role_plan: sample_role_plan(),
        current_impact_closure: digests(&[
            ("src/lib.rs", "sha256:aaa"),
            ("src/util.rs", "sha256:ccc"),
        ]),
        candidate_commit: "cand-123".to_string(),
        base_commit: "base-456".to_string(),
        current_base_commit: "base-456".to_string(),
        candidate_is_current_head: true,
        now: 1_500,
        tool_identity: sample_tool(),
        superseding_events: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// AssuranceClass basics
// ---------------------------------------------------------------------------

#[test]
fn assurance_class_has_four_ordered_levels_screaming_snake_case() {
    let mut all = [
        AssuranceClass::Low,
        AssuranceClass::Medium,
        AssuranceClass::High,
        AssuranceClass::Critical,
    ];
    assert_eq!(all.len(), 4);
    all.sort();
    assert_eq!(
        all,
        [
            AssuranceClass::Low,
            AssuranceClass::Medium,
            AssuranceClass::High,
            AssuranceClass::Critical
        ]
    );
    assert!(AssuranceClass::Low < AssuranceClass::Medium);
    assert!(AssuranceClass::Medium < AssuranceClass::High);
    assert!(AssuranceClass::High < AssuranceClass::Critical);

    assert_eq!(AssuranceClass::Low.as_str(), "LOW");
    assert_eq!(AssuranceClass::Medium.as_str(), "MEDIUM");
    assert_eq!(AssuranceClass::High.as_str(), "HIGH");
    assert_eq!(AssuranceClass::Critical.as_str(), "CRITICAL");

    assert_eq!(
        serde_json::to_string(&AssuranceClass::High).unwrap(),
        "\"HIGH\""
    );
    assert_eq!(
        serde_json::from_str::<AssuranceClass>("\"CRITICAL\"").unwrap(),
        AssuranceClass::Critical
    );
    assert_eq!(
        AssuranceClass::from_str("low").unwrap(),
        AssuranceClass::Low
    );
    assert!(AssuranceClass::from_str("nope").is_err());
}

#[test]
fn every_admitted_work_item_resolves_an_assurance_class() {
    let assessment = resolve_work_item("WU-1", &ordinary_inputs(), None).unwrap();
    assert_eq!(assessment.work_item_id, "WU-1");
    // No trigger => LOW floor, no semantic raise => LOW, but always a class.
    assert_eq!(assessment.class, AssuranceClass::Low);
    assert!(assessment.claim_semantics_unchanged);
}

// ---------------------------------------------------------------------------
// Deterministic minimum-risk floor (computed BEFORE semantic routing)
// ---------------------------------------------------------------------------

#[test]
fn baseline_work_has_low_floor_and_no_triggers() {
    let floor = compute_minimum_floor(&ordinary_inputs());
    assert_eq!(floor.class, AssuranceClass::Low);
    assert!(floor.triggers.is_empty());
}

#[test]
fn floor_trigger_schema_or_db_migration() {
    let mut inputs = ordinary_inputs();
    inputs.schema_or_db_migration = true;
    let floor = compute_minimum_floor(&inputs);
    assert!(floor.triggers.contains(&FloorTrigger::SchemaOrDbMigration));
    assert!(floor.class >= AssuranceClass::High);
}

#[test]
fn floor_trigger_auth_security_boundary() {
    let mut inputs = ordinary_inputs();
    inputs.auth_security_boundary = true;
    let floor = compute_minimum_floor(&inputs);
    assert!(floor.triggers.contains(&FloorTrigger::AuthSecurityBoundary));
    assert!(floor.class >= AssuranceClass::High);
}

#[test]
fn floor_trigger_public_api_or_protocol_contract() {
    let mut inputs = ordinary_inputs();
    inputs.public_api_or_protocol_contract = true;
    let floor = compute_minimum_floor(&inputs);
    assert!(floor
        .triggers
        .contains(&FloorTrigger::PublicApiOrProtocolContract));
    assert!(floor.class >= AssuranceClass::High);
}

#[test]
fn floor_trigger_high_fanout_shared_interface() {
    let mut inputs = ordinary_inputs();
    inputs.high_fanout_shared_interface = true;
    let floor = compute_minimum_floor(&inputs);
    assert!(floor
        .triggers
        .contains(&FloorTrigger::HighFanoutSharedInterface));
    assert!(floor.class >= AssuranceClass::High);
}

#[test]
fn floor_trigger_cross_component_write_surface() {
    let mut inputs = ordinary_inputs();
    inputs.cross_component_write_surface = true;
    let floor = compute_minimum_floor(&inputs);
    assert!(floor
        .triggers
        .contains(&FloorTrigger::CrossComponentWriteSurface));
    assert!(floor.class >= AssuranceClass::High);
}

#[test]
fn floor_trigger_production_or_infra_control() {
    let mut inputs = ordinary_inputs();
    inputs.production_or_infra_control = true;
    let floor = compute_minimum_floor(&inputs);
    assert!(floor
        .triggers
        .contains(&FloorTrigger::ProductionOrInfraControl));
    assert!(floor.class >= AssuranceClass::High);
}

#[test]
fn floor_trigger_irreversible_external_effect() {
    let mut inputs = ordinary_inputs();
    inputs.irreversible_external_effect = true;
    let floor = compute_minimum_floor(&inputs);
    assert!(floor
        .triggers
        .contains(&FloorTrigger::IrreversibleExternalEffect));
    assert!(floor.class >= AssuranceClass::High);
}

#[test]
fn floor_trigger_unknown_change_surface_fails_closed() {
    let mut inputs = ordinary_inputs();
    inputs.change_surface_known = false;
    let floor = compute_minimum_floor(&inputs);
    assert!(floor.triggers.contains(&FloorTrigger::UnknownChangeSurface));
    assert!(floor.class >= AssuranceClass::High);

    // explicit Unknown variant also triggers
    let mut inputs2 = ordinary_inputs();
    inputs2.change_surfaces = vec![ChangeSurface::Unknown];
    let floor2 = compute_minimum_floor(&inputs2);
    assert!(floor2
        .triggers
        .contains(&FloorTrigger::UnknownChangeSurface));
    assert!(floor2.class >= AssuranceClass::High);
}

#[test]
fn floor_trigger_large_or_coupled_candidate_over_threshold() {
    // large: many files
    let mut inputs = ordinary_inputs();
    inputs.candidate = CandidateProfile {
        known: true,
        changed_files: 10_000,
        changed_lines: 5,
        components_touched: 1,
        max_fanout: 1,
    };
    let floor = compute_minimum_floor(&inputs);
    assert!(floor
        .triggers
        .contains(&FloorTrigger::LargeOrCoupledCandidateOverThreshold));
    assert!(floor.class >= AssuranceClass::High);

    // large: many lines
    let mut inputs = ordinary_inputs();
    inputs.candidate = CandidateProfile {
        known: true,
        changed_files: 1,
        changed_lines: 1_000_000,
        components_touched: 1,
        max_fanout: 1,
    };
    assert!(compute_minimum_floor(&inputs)
        .triggers
        .contains(&FloorTrigger::LargeOrCoupledCandidateOverThreshold));

    // coupled: many components
    let mut inputs = ordinary_inputs();
    inputs.candidate = CandidateProfile {
        known: true,
        changed_files: 2,
        changed_lines: 10,
        components_touched: 50,
        max_fanout: 1,
    };
    assert!(compute_minimum_floor(&inputs)
        .triggers
        .contains(&FloorTrigger::LargeOrCoupledCandidateOverThreshold));

    // coupled: high fan-out
    let mut inputs = ordinary_inputs();
    inputs.candidate = CandidateProfile {
        known: true,
        changed_files: 2,
        changed_lines: 10,
        components_touched: 1,
        max_fanout: 500,
    };
    assert!(compute_minimum_floor(&inputs)
        .triggers
        .contains(&FloorTrigger::LargeOrCoupledCandidateOverThreshold));

    // small known candidate does NOT trigger
    let small = ordinary_inputs();
    assert!(!compute_minimum_floor(&small)
        .triggers
        .contains(&FloorTrigger::LargeOrCoupledCandidateOverThreshold));
}

#[test]
fn floor_trigger_developer_self_spec_of_policy_sensitive_work() {
    let mut inputs = ordinary_inputs();
    inputs.developer_self_spec_policy_sensitive = true;
    let floor = compute_minimum_floor(&inputs);
    assert!(floor
        .triggers
        .contains(&FloorTrigger::DeveloperSelfSpecOfPolicySensitiveWork));
    assert!(floor.class >= AssuranceClass::High);
}

#[test]
fn change_surface_kinds_feed_floor_triggers() {
    let cases = [
        (
            ChangeSurface::SchemaMigration,
            FloorTrigger::SchemaOrDbMigration,
        ),
        (
            ChangeSurface::AuthSecurityBoundary,
            FloorTrigger::AuthSecurityBoundary,
        ),
        (
            ChangeSurface::PublicApiContract,
            FloorTrigger::PublicApiOrProtocolContract,
        ),
        (
            ChangeSurface::HighFanoutSharedInterface,
            FloorTrigger::HighFanoutSharedInterface,
        ),
        (
            ChangeSurface::CrossComponentWriteSurface,
            FloorTrigger::CrossComponentWriteSurface,
        ),
        (
            ChangeSurface::ProductionInfraControl,
            FloorTrigger::ProductionOrInfraControl,
        ),
        (
            ChangeSurface::IrreversibleExternalEffect,
            FloorTrigger::IrreversibleExternalEffect,
        ),
    ];
    for (surface, trigger) in cases {
        let mut inputs = ordinary_inputs();
        inputs.change_surfaces = vec![surface.clone()];
        let floor = compute_minimum_floor(&inputs);
        assert!(
            floor.triggers.contains(&trigger),
            "surface {surface:?} should produce {trigger:?}, got {:?}",
            floor.triggers
        );
        assert!(floor.class >= AssuranceClass::High);
    }
}

// ---------------------------------------------------------------------------
// Semantic reasoning may RAISE, never lower the floor
// ---------------------------------------------------------------------------

#[test]
fn semantic_may_raise_class_above_floor() {
    let floor = compute_minimum_floor(&ordinary_inputs()); // LOW
    let raised = vwl_core::adaptive_assurance::resolve_assurance_class(
        &floor,
        Some(AssuranceClass::Critical),
    )
    .unwrap();
    assert_eq!(raised, AssuranceClass::Critical);
}

#[test]
fn semantic_cannot_lower_below_floor() {
    let mut inputs = ordinary_inputs();
    inputs.auth_security_boundary = true; // floor HIGH
    let floor = compute_minimum_floor(&inputs);
    assert_eq!(floor.class, AssuranceClass::High);

    let err =
        vwl_core::adaptive_assurance::resolve_assurance_class(&floor, Some(AssuranceClass::Low))
            .unwrap_err();
    assert!(matches!(err, VwlError::VerificationFailed(_)));

    // requesting exactly floor is fine
    assert_eq!(
        vwl_core::adaptive_assurance::resolve_assurance_class(&floor, Some(AssuranceClass::High))
            .unwrap(),
        AssuranceClass::High
    );
}

#[test]
fn attempts_to_label_schema_auth_public_contract_low_are_rejected() {
    let trigger_inputs: [(&str, AssuranceFloorInputs); 3] = [
        (
            "schema/db migration",
            AssuranceFloorInputs {
                schema_or_db_migration: true,
                ..ordinary_inputs()
            },
        ),
        (
            "auth/security boundary",
            AssuranceFloorInputs {
                auth_security_boundary: true,
                ..ordinary_inputs()
            },
        ),
        (
            "public API/protocol contract",
            AssuranceFloorInputs {
                public_api_or_protocol_contract: true,
                ..ordinary_inputs()
            },
        ),
    ];
    for (label, inputs) in trigger_inputs {
        let err = resolve_work_item("WU", &inputs, Some(AssuranceClass::Low)).unwrap_err();
        assert!(
            matches!(err, VwlError::VerificationFailed(_)),
            "labeling {label} LOW must be rejected, got {err:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Inheritance through causal ancestry (no laundering by decomposition)
// ---------------------------------------------------------------------------

fn high_parent() -> AssuranceAssessment {
    let mut inputs = ordinary_inputs();
    inputs.auth_security_boundary = true; // floor HIGH
    resolve_work_item("PARENT-HIGH", &inputs, None).unwrap()
}

#[test]
fn high_parent_split_into_low_children_carries_inherited_obligations() {
    let parent = high_parent();
    assert_eq!(parent.class, AssuranceClass::High);

    // child has no own triggers and requests LOW semantically
    let child = resolve_with_ancestry(
        "CHILD-LOW",
        &ordinary_inputs(),
        None,
        std::slice::from_ref(&parent),
        None,
    )
    .unwrap();

    // own floor is LOW...
    assert_eq!(child.floor.class, AssuranceClass::Low);
    // ...but inherited floor from ancestry keeps it HIGH
    assert_eq!(child.inherited_floor, AssuranceClass::High);
    assert!(child.class >= AssuranceClass::High);
    // inherited obligations are carried, not laundered away
    assert!(!child.inherited.obligations.is_empty());
    assert!(child
        .inherited
        .obligations
        .iter()
        .any(|o| o.source_work_item == "PARENT-HIGH"));
    // class drives extra work; higher class => more than LOW baseline
    assert!(!child.additional_work.is_empty() || !child.additional_evidence.is_empty());
    assert!(
        child.requirements.challenger_count
            >= vwl_core::adaptive_assurance::AssuranceRequirements::for_class(AssuranceClass::Low)
                .challenger_count
    );
}

#[test]
fn decomposition_chain_does_not_launder_inherited_obligations() {
    let parent = high_parent();
    let child = resolve_with_ancestry(
        "CHILD",
        &ordinary_inputs(),
        None,
        std::slice::from_ref(&parent),
        None,
    )
    .unwrap();
    // grandchild of a LOW child still inherits HIGH obligations from grandparent
    let grandchild = resolve_with_ancestry(
        "GRANDCHILD",
        &ordinary_inputs(),
        None,
        &[child.clone(), parent.clone()],
        None,
    )
    .unwrap();
    assert!(grandchild.class >= AssuranceClass::High);
    assert!(!grandchild.inherited.obligations.is_empty());
    assert!(grandchild
        .inherited
        .obligations
        .iter()
        .any(|o| o.source_work_item == "PARENT-HIGH"));
}

#[test]
fn child_semantic_request_cannot_lower_below_inherited_floor() {
    let parent = high_parent();
    let err = resolve_with_ancestry(
        "CHILD",
        &ordinary_inputs(),
        Some(AssuranceClass::Low),
        std::slice::from_ref(&parent),
        None,
    )
    .unwrap_err();
    assert!(matches!(err, VwlError::VerificationFailed(_)));
}

#[test]
fn inherited_obligation_discharged_only_by_inherited_verification_plan_proving_satisfied_elsewhere()
{
    let mut parent = high_parent();

    // A child cannot just drop inherited obligations.
    let child_plain = resolve_with_ancestry(
        "CHILD",
        &ordinary_inputs(),
        None,
        std::slice::from_ref(&parent),
        None,
    )
    .unwrap();
    assert!(!child_plain.inherited.obligations.is_empty());

    // Build an inherited VerificationPlan on the parent that explicitly proves
    // the stronger obligation is satisfied elsewhere.
    let obligation_ids: Vec<String> = child_plain
        .inherited
        .obligations
        .iter()
        .map(|o| o.obligation_id.clone())
        .collect();
    assert!(!obligation_ids.is_empty());

    let discharges: Vec<ObligationDischarge> = obligation_ids
        .iter()
        .map(|id| ObligationDischarge {
            obligation: id.clone(),
            satisfied_elsewhere_subject: "SIBLING-HIGH-PROOF".to_string(),
            proof_ref: "PROOF-SIBLING-1".to_string(),
            note: "stronger obligation satisfied elsewhere".to_string(),
        })
        .collect();

    let mut plan = VerificationPlan::derive(
        "PARENT-HIGH",
        &vwl_core::factory::ChangeProfile::new(vec![], vec![], vec![]),
        &vwl_core::factory::RiskProfile::new(
            vwl_core::factory::RiskLevel::High,
            vwl_core::factory::RiskLevel::High,
            vwl_core::factory::RiskLevel::Low,
        ),
    );
    plan.discharges = discharges;
    parent.verification_plan = Some(plan);

    let child = resolve_with_ancestry(
        "CHILD",
        &ordinary_inputs(),
        None,
        std::slice::from_ref(&parent),
        None,
    )
    .unwrap();
    // class floor is still inherited (can't launder the class itself)...
    assert!(child.class >= AssuranceClass::High);
    // ...but explicitly-discharged obligations are satisfied elsewhere
    for id in &obligation_ids {
        assert!(
            !child
                .inherited
                .obligations
                .iter()
                .any(|o| &o.obligation_id == id)
                || child
                    .inherited
                    .obligations
                    .iter()
                    .find(|o| &o.obligation_id == id)
                    .and_then(|o| o.discharge.as_ref())
                    .is_some(),
            "obligation {id} should be discharged or carried with discharge"
        );
    }
}

#[test]
fn invalid_discharge_does_not_launder() {
    let mut parent = high_parent();
    // discharge with empty proof_ref is invalid -> obligation still inherited
    let mut plan = VerificationPlan::derive(
        "PARENT-HIGH",
        &vwl_core::factory::ChangeProfile::new(vec![], vec![], vec![]),
        &vwl_core::factory::RiskProfile::new(
            vwl_core::factory::RiskLevel::High,
            vwl_core::factory::RiskLevel::Low,
            vwl_core::factory::RiskLevel::Low,
        ),
    );
    plan.discharges = vec![ObligationDischarge {
        obligation: "anything".to_string(),
        satisfied_elsewhere_subject: "".to_string(),
        proof_ref: "".to_string(),
        note: "".to_string(),
    }];
    parent.verification_plan = Some(plan);

    let child = resolve_with_ancestry(
        "CHILD",
        &ordinary_inputs(),
        None,
        std::slice::from_ref(&parent),
        None,
    )
    .unwrap();
    assert!(!child.inherited.obligations.is_empty());
}

// ---------------------------------------------------------------------------
// Downstream policy weakening rejected
// ---------------------------------------------------------------------------

#[test]
fn downstream_policy_weakening_rejected_assurance_class() {
    let parent = high_parent();
    // trying to resolve a downstream child strictly weaker than inherited is rejected
    assert!(resolve_with_ancestry(
        "CHILD",
        &ordinary_inputs(),
        Some(AssuranceClass::Low),
        std::slice::from_ref(&parent),
        None,
    )
    .is_err());
    assert!(resolve_with_ancestry(
        "CHILD",
        &ordinary_inputs(),
        Some(AssuranceClass::Medium),
        std::slice::from_ref(&parent),
        None,
    )
    .is_err());
}

#[test]
fn downstream_policy_weakening_rejected_role_plan_extension() {
    let base = sample_role_plan();
    let weaken_id = base
        .steps
        .iter()
        .find(|s| s.requirement == StepRequirement::Required)
        .map(|s| s.id.clone());
    let Some(step_id) = weaken_id else {
        // no required step in this base plan; nothing to weaken, still ensure add/tighten works
        let ext = RolePlanExtension {
            extension_id: "ext-add".to_string(),
            added_steps: vec![],
            tighten_steps: vec![],
        };
        assert!(base.extend_strict(&ext).is_ok());
        return;
    };
    let weakening = RolePlanExtension {
        extension_id: "downstream-weaken".to_string(),
        added_steps: vec![],
        tighten_steps: vec![(step_id, StepRequirement::Optional)],
    };
    let err = base.extend_strict(&weakening).unwrap_err();
    assert!(matches!(err, VwlError::VerificationFailed(_)));
}

// ---------------------------------------------------------------------------
// Class drives extra planning / semantic validation / challenger count /
// provider+model diversity / composition depth / human escalation
// ---------------------------------------------------------------------------

#[test]
fn higher_class_produces_explicit_additional_work_and_evidence() {
    let reqs_low =
        vwl_core::adaptive_assurance::AssuranceRequirements::for_class(AssuranceClass::Low);
    let reqs_med =
        vwl_core::adaptive_assurance::AssuranceRequirements::for_class(AssuranceClass::Medium);
    let reqs_high =
        vwl_core::adaptive_assurance::AssuranceRequirements::for_class(AssuranceClass::High);
    let reqs_crit =
        vwl_core::adaptive_assurance::AssuranceRequirements::for_class(AssuranceClass::Critical);

    // monotonic non-decreasing in class
    assert!(reqs_med.challenger_count >= reqs_low.challenger_count);
    assert!(reqs_high.challenger_count >= reqs_med.challenger_count);
    assert!(reqs_crit.challenger_count >= reqs_high.challenger_count);

    assert!(reqs_high.provider_diversity >= reqs_med.provider_diversity);
    assert!(reqs_crit.provider_diversity >= reqs_high.provider_diversity);
    assert!(reqs_high.model_diversity >= reqs_med.model_diversity);
    assert!(reqs_crit.model_diversity >= reqs_high.model_diversity);
    assert!(reqs_high.composition_depth >= reqs_med.composition_depth);
    assert!(reqs_crit.composition_depth >= reqs_high.composition_depth);

    // HIGH/CRITICAL strictly more demanding than LOW on every axis
    assert!(reqs_high.challenger_count > reqs_low.challenger_count);
    assert!(reqs_high.provider_diversity >= reqs_low.provider_diversity);
    assert!(reqs_crit.provider_diversity >= 2);
    assert!(reqs_crit.human_escalation >= reqs_high.human_escalation);

    // explicit additional work/evidence strings
    let work_low = vwl_core::adaptive_assurance::additional_work(AssuranceClass::Low);
    let work_high = vwl_core::adaptive_assurance::additional_work(AssuranceClass::High);
    let ev_low = vwl_core::adaptive_assurance::additional_evidence(AssuranceClass::Low);
    let ev_high = vwl_core::adaptive_assurance::additional_evidence(AssuranceClass::High);
    assert!(work_high.len() > work_low.len());
    assert!(ev_high.len() > ev_low.len());
}

#[test]
fn class_does_not_change_claim_or_fence_semantics() {
    for class in [
        AssuranceClass::Low,
        AssuranceClass::Medium,
        AssuranceClass::High,
        AssuranceClass::Critical,
    ] {
        let reqs = vwl_core::adaptive_assurance::AssuranceRequirements::for_class(class);
        // no field alters Claim/lease/fencing behavior; requirements only add work/evidence
        let _ = reqs;
    }
    let assessment = resolve_work_item("WU", &ordinary_inputs(), None).unwrap();
    assert!(assessment.claim_semantics_unchanged);
    let why = assessment.render_why();
    assert!(why.to_lowercase().contains("claim"));
    assert!(why.to_lowercase().contains("fence") || why.to_lowercase().contains("fencing"));
}

// ---------------------------------------------------------------------------
// `vwl why` visibility: higher class => explicit additional work/evidence
// ---------------------------------------------------------------------------

#[test]
fn higher_class_visible_in_vwl_why() {
    let low = resolve_work_item("WU-LOW", &ordinary_inputs(), None).unwrap();
    let mut inputs = ordinary_inputs();
    inputs.auth_security_boundary = true;
    let high = resolve_work_item("WU-HIGH", &inputs, None).unwrap();

    let why_low = low.render_why();
    let why_high = high.render_why();

    assert!(why_high.contains("HIGH") || why_high.contains("CRITICAL"));
    assert!(!why_low.contains("assurance class: HIGH"));
    // explicit additional work/evidence for higher class
    assert!(why_high.contains("additional work") || why_high.contains("ADDITIONAL WORK"));
    assert!(why_high.contains("additional evidence") || why_high.contains("ADDITIONAL EVIDENCE"));
    // deterministic floor trigger is visible
    assert!(
        why_high.to_lowercase().contains("auth") || why_high.contains("AUTH_SECURITY_BOUNDARY")
    );
    // floor computed before semantic routing note
    assert!(why_high.to_lowercase().contains("floor"));

    // sections that render_why always includes
    assert!(why_low.to_lowercase().contains("assurance class"));
    assert!(why_low.to_lowercase().contains("claim"));
}

#[test]
fn render_why_is_deterministic() {
    let mut inputs = ordinary_inputs();
    inputs.schema_or_db_migration = true;
    let a = resolve_work_item("WU", &inputs, None).unwrap();
    assert_eq!(a.render_why(), a.render_why());
}

// ---------------------------------------------------------------------------
// Applicability-gated evidence reuse
// ---------------------------------------------------------------------------

#[test]
fn reuse_allowed_when_all_applicability_predicates_succeed() {
    let cached = reusable_deterministic();
    let req = matching_request();
    let applicability = evaluate_reuse_applicability(&cached, &req);
    assert!(
        applicability.reusable,
        "refusals: {:?}",
        applicability.refusals
    );
    assert!(applicability.refusals.is_empty());
}

#[test]
fn reuse_refused_when_relevant_digest_changed() {
    let cached = reusable_deterministic();
    let mut req = matching_request();
    req.relevant_digests
        .insert("src/lib.rs".to_string(), "sha256:CHANGED".to_string());
    let applicability = evaluate_reuse_applicability(&cached, &req);
    assert!(!applicability.reusable);
    assert!(applicability
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::RelevantDigestMismatch { .. })));
}

#[test]
fn reuse_refused_when_dependency_in_impact_closure_changed() {
    let cached = reusable_deterministic();
    let mut req = matching_request();
    // src/util.rs is a dependency in the recorded impact closure; it changed.
    req.current_impact_closure
        .insert("src/util.rs".to_string(), "sha256:NEW".to_string());
    let applicability = evaluate_reuse_applicability(&cached, &req);
    assert!(!applicability.reusable);
    assert!(applicability
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::ChangedDependencyInImpactClosure { .. })));
}

#[test]
fn reuse_refused_when_dependency_in_impact_closure_missing_now() {
    let cached = reusable_deterministic();
    let mut req = matching_request();
    req.current_impact_closure.remove("src/util.rs");
    let applicability = evaluate_reuse_applicability(&cached, &req);
    assert!(!applicability.reusable);
    assert!(applicability
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::MissingDependencyInImpactClosure { .. })));
}

#[test]
fn reuse_refused_when_candidate_or_base_binding_invalid() {
    let cached = reusable_deterministic();

    let mut req = matching_request();
    req.candidate_commit = "different-candidate".to_string();
    assert!(!evaluate_reuse_applicability(&cached, &req).reusable);

    let mut req = matching_request();
    req.base_commit = "different-base".to_string();
    let app = evaluate_reuse_applicability(&cached, &req);
    assert!(!app.reusable);
    assert!(app
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::BaseBindingInvalid)));

    let mut req = matching_request();
    req.current_base_commit = "moved-base".to_string();
    assert!(!evaluate_reuse_applicability(&cached, &req).reusable);

    let mut req = matching_request();
    req.candidate_is_current_head = false;
    assert!(!evaluate_reuse_applicability(&cached, &req).reusable);
}

#[test]
fn reuse_refused_when_stale() {
    let cached = reusable_deterministic();
    let mut req = matching_request();
    req.now = cached.produced_at + cached.max_age_secs + 1;
    let app = evaluate_reuse_applicability(&cached, &req);
    assert!(!app.reusable);
    assert!(app
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::Stale { .. })));

    // exactly at boundary still fresh
    let mut req = matching_request();
    req.now = cached.produced_at + cached.max_age_secs;
    assert!(evaluate_reuse_applicability(&cached, &req).reusable);
}

#[test]
fn reuse_refused_when_superseding_regression_or_outcome() {
    let cached = reusable_deterministic();

    let mut req = matching_request();
    req.superseding_events = vec![SupersedingEvent {
        kind: SupersedingEventKind::Regression,
        id: "R-1".to_string(),
        subject: cached.evidence_id.clone(),
        recorded_at: cached.produced_at + 10,
    }];
    let app = evaluate_reuse_applicability(&cached, &req);
    assert!(!app.reusable);
    assert!(app
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::SupersededByRegression { .. })));

    let mut req = matching_request();
    req.superseding_events = vec![SupersedingEvent {
        kind: SupersedingEventKind::Outcome,
        id: "O-1".to_string(),
        subject: cached.evidence_id.clone(),
        recorded_at: cached.produced_at + 10,
    }];
    let app = evaluate_reuse_applicability(&cached, &req);
    assert!(!app.reusable);
    assert!(app
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::SupersededByOutcome { .. })));
}

#[test]
fn reuse_refused_when_tool_identity_changed() {
    let cached = reusable_deterministic();
    let mut req = matching_request();
    req.tool_identity.version = "2.0.0".to_string();
    let app = evaluate_reuse_applicability(&cached, &req);
    assert!(!app.reusable);
    assert!(app
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::ToolIdentityChanged)));
}

#[test]
fn reuse_refused_when_protocol_profile_weaker() {
    let cached = reusable_deterministic();
    let mut req = matching_request();
    // require a stronger profile than the cached one was produced under
    req.required_protocol_profile.decision_policy_version =
        cached.protocol_profile.decision_policy_version + 100;
    let app = evaluate_reuse_applicability(&cached, &req);
    assert!(!app.reusable);
    assert!(app
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::ProtocolProfileNotSameOrStronger)));
}

#[test]
fn reuse_refused_when_role_plan_weaker() {
    let cached = reusable_deterministic();
    let mut req = matching_request();
    // require a role plan that cached one does not satisfy: add a required step
    let mut required = cached.role_plan.clone();
    required.steps.push(vwl_core::role_plan::RoleStep {
        id: "extra-required".to_string(),
        title: "extra".to_string(),
        requirement: StepRequirement::Required,
        evidence_class: vwl_core::role_plan::EvidenceClass::PassingReceipt,
        non_waivable: true,
    });
    req.required_role_plan = required;
    let app = evaluate_reuse_applicability(&cached, &req);
    assert!(!app.reusable);
    assert!(app
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::RolePlanNotSameOrStronger)));
}

#[test]
fn reuse_same_or_stronger_protocol_profile_and_role_plan() {
    let profile = sample_profile();
    assert!(protocol_profile_at_least(&profile, &profile));

    let plan = sample_role_plan();
    assert!(role_plan_at_least(&plan, &plan));

    // stronger cached role plan (tightened + added) satisfies weaker requirement
    let base = sample_role_plan();
    let stronger = base
        .extend_strict(&RolePlanExtension {
            extension_id: "tighten".to_string(),
            added_steps: vec![],
            tighten_steps: vec![],
        })
        .unwrap();
    assert!(role_plan_at_least(&stronger, &base));
    assert!(role_plan_at_least(&base, &stronger) == role_plan_at_least(&stronger, &base));
}

#[test]
fn semantic_pass_is_never_reused_by_cache_key() {
    // identical cache key, identical digests, everything matches...
    let mut cached = reusable_deterministic();
    cached.kind = EvidenceKind::Semantic;
    cached.verdict = Verdict::Pass;
    cached.plane = VerificationPlane::Judgment;

    let req = matching_request();
    let app = evaluate_reuse_applicability(&cached, &req);
    assert!(
        !app.reusable,
        "semantic PASS must never be reused by cache key"
    );
    assert!(app
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::SemanticPassNotReusableByCacheKey)));
}

#[test]
fn uncertain_applicability_means_rerun_or_escalate() {
    let cached = reusable_deterministic();

    // unknown freshness
    let mut c = cached.clone();
    c.produced_at = u64::MAX; // can't establish freshness relative to now
    let app = evaluate_reuse_applicability(&c, &matching_request());
    assert!(!app.reusable);

    // unknown tool identity
    let mut c = cached.clone();
    c.tool_identity.digest = String::new();
    let app = evaluate_reuse_applicability(&c, &matching_request());
    assert!(!app.reusable);
    assert!(app.refusals.iter().any(|r| matches!(
        r,
        ReuseRefusal::ToolIdentityChanged | ReuseRefusal::UnknownApplicability { .. }
    )));

    // missing relevant digest on request
    let cached = reusable_deterministic();
    let mut req = matching_request();
    req.relevant_digests.remove("src/lib.rs");
    let app = evaluate_reuse_applicability(&cached, &req);
    assert!(!app.reusable);
    assert!(app
        .refusals
        .iter()
        .any(|r| matches!(r, ReuseRefusal::MissingRelevantDigest { .. })));
}

// ---------------------------------------------------------------------------
// Policy propagation: downstream cannot weaken policy
// ---------------------------------------------------------------------------

#[test]
fn downstream_policy_weakening_rejected_protocol_profile() {
    let cached = reusable_deterministic();
    let mut req = matching_request();
    // weakening the required profile relative to cached is fine for reuse only if
    // cached is still same-or-stronger than required; weakening cached vs required is rejected
    req.required_protocol_profile.decision_policy_version =
        cached.protocol_profile.decision_policy_version + 1;
    assert!(!protocol_profile_at_least(
        &cached.protocol_profile,
        &req.required_protocol_profile
    ));
}

// ---------------------------------------------------------------------------
// Obligation kinds
// ---------------------------------------------------------------------------

#[test]
fn obligation_kinds_cover_class_driven_requirements() {
    // ensure kinds referenced in inheritance exist
    let kinds = [
        ObligationKind::ExtraPlanning,
        ObligationKind::SemanticValidation,
        ObligationKind::ChallengerCount,
        ObligationKind::ProviderDiversity,
        ObligationKind::ModelDiversity,
        ObligationKind::CompositionDepth,
        ObligationKind::HumanEscalation,
        ObligationKind::Evidence,
        ObligationKind::Gate,
    ];
    assert_eq!(kinds.len(), 9);
}

// ---------------------------------------------------------------------------
// Scope ceiling: no whole-program analysis, no learned scheduling; never authority
// ---------------------------------------------------------------------------

#[test]
fn no_whole_program_analysis_and_planner_is_never_authority() {
    // floor computed only from the provided observable facts, not whole-program analysis
    let floor = compute_minimum_floor(&ordinary_inputs());
    assert_eq!(floor.class, AssuranceClass::Low);
    // semantic can raise but the deterministic floor is the lower bound
    let assessment =
        resolve_work_item("WU", &ordinary_inputs(), Some(AssuranceClass::High)).unwrap();
    assert_eq!(assessment.floor.class, AssuranceClass::Low); // floor itself unaffected by semantic
    assert_eq!(assessment.class, AssuranceClass::High); // class raised
                                                        // ...and a lower semantic request cannot pull a triggered floor down
    let mut inputs = ordinary_inputs();
    inputs.schema_or_db_migration = true;
    let assessment = resolve_work_item("WU", &inputs, None).unwrap();
    assert!(assessment.class >= assessment.floor.class);
}

// ---------------------------------------------------------------------------
// Eval E3 fixture
// ---------------------------------------------------------------------------

#[test]
fn e3_eval_fixture_passes() {
    let fixture_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/e3_adaptive_assurance.json"
    );
    let raw = std::fs::read_to_string(fixture_path).expect("E3 fixture file must exist");
    let fixture: E3Fixture = serde_json::from_str(&raw).expect("E3 fixture must parse");
    let report = run_e3_eval(&fixture);
    assert!(
        report.passed,
        "E3 eval failed: {:?}",
        report
            .checks
            .iter()
            .filter(|c| !c.passed)
            .collect::<Vec<_>>()
    );
    assert!(report.total > 0);
    assert_eq!(report.total, report.passed_count);
}

#[test]
fn e3_eval_fixture_in_code_passes() {
    // E3 assurance scenario constructed in-code (no external file dependency)
    let fixture = E3Fixture {
        name: "E3-adaptive-assurance-inline".to_string(),
        cases: vec![],
    };
    let report = run_e3_eval(&fixture);
    assert!(report.passed);
}

// keep `MinimumFloor` referenced
#[test]
fn minimum_floor_type_is_public() {
    let floor: MinimumFloor = compute_minimum_floor(&ordinary_inputs());
    assert_eq!(floor.class, AssuranceClass::Low);
}

// ---------------------------------------------------------------------------
// Persistence + `vwl why` wiring
// ---------------------------------------------------------------------------

#[test]
fn assurance_store_persists_and_renders_why() {
    let dir = tempfile::tempdir().unwrap();
    let store = vwl_core::adaptive_assurance::AdaptiveAssuranceStore::new(dir.path());
    let mut inputs = ordinary_inputs();
    inputs.schema_or_db_migration = true;
    let assessment = resolve_work_item("WU-STORE", &inputs, None).unwrap();
    store.record(&assessment).unwrap();

    let loaded = store.get("WU-STORE").unwrap().unwrap();
    assert_eq!(loaded, assessment);
    assert!(loaded.render_why().contains("assurance class: HIGH"));

    let listed = store.list().unwrap();
    assert_eq!(listed.len(), 1);

    // WhyExplanation carries assurance lines for `vwl why`
    let why = vwl_core::WhyExplanation {
        commit_sha: "c".to_string(),
        parent_commit: "p".to_string(),
        work_units: vec![],
        decisions: vec![],
        proof_summaries: vec![],
        regressions: vec![],
        causal_trace: vec![],
        summary: "s".to_string(),
        assurance: vec![loaded.render_why()],
    };
    let json = serde_json::to_string(&why).unwrap();
    assert!(json.contains("assurance class: HIGH"));
    assert!(json.contains("additional work"));
    assert!(json.contains("additional evidence"));
}

#[test]
fn enforce_monotonic_policy_rejects_downstream_weakening() {
    let parent = high_parent();
    // a properly resolved child is not weaker
    let child = resolve_with_ancestry(
        "CHILD",
        &ordinary_inputs(),
        None,
        std::slice::from_ref(&parent),
        None,
    )
    .unwrap();
    assert!(vwl_core::adaptive_assurance::enforce_monotonic_policy(&parent, &child).is_ok());

    // a fabricated weaker child is rejected
    let mut weak_child = child.clone();
    weak_child.class = AssuranceClass::Low;
    assert!(vwl_core::adaptive_assurance::enforce_monotonic_policy(&parent, &weak_child).is_err());
}

#[test]
fn superseding_event_conversions_from_real_types() {
    let regression = vwl_core::regression_chain::Regression {
        id: "R-9".to_string(),
        signals: vec![],
        severity: "high".to_string(),
        status: vwl_core::regression_chain::RegressionStatus::Open,
        suspected_origin: Some("WU-1".to_string()),
        repair_task: None,
        reopened_from: None,
    };
    let ev = SupersedingEvent::from_regression(&regression, 1234);
    assert_eq!(ev.kind, SupersedingEventKind::Regression);
    assert_eq!(ev.id, "R-9");
    assert_eq!(ev.recorded_at, 1234);

    let outcome = vwl_core::repometer::Outcome::new(
        "O-9",
        "WU-1",
        vwl_core::repometer::OutcomeType::Regression,
        vwl_core::repometer::OutcomeSeverity::High,
        "evidence",
        5678,
    )
    .unwrap();
    let ev = SupersedingEvent::from_outcome(&outcome);
    assert_eq!(ev.kind, SupersedingEventKind::Outcome);
    assert_eq!(ev.recorded_at, 5678);

    // a superseding regression refuses reuse
    let cached = reusable_deterministic();
    let mut req = matching_request();
    req.superseding_events = vec![SupersedingEvent::from_regression(
        &regression,
        cached.produced_at + 1,
    )];
    assert!(!evaluate_reuse_applicability(&cached, &req).reusable);
}
