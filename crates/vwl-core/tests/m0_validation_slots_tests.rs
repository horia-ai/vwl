use std::fs;

use tempfile::tempdir;
use vwl_core::validation_slots::{
    status, submit, AssuranceLevel, SlotState, ValidationSlotSet, ValidationVerdict,
};
use vwl_core::{HostProvenance, IndependencePolicy, NodeHostInfo};

fn host(host_id: &str, os_account: &str, trust_domain: &str) -> HostProvenance {
    HostProvenance::from_parts(host_id, os_account, trust_domain)
}

fn node(node_id: &str, host_id: &str, os_account: &str, trust_domain: &str) -> NodeHostInfo {
    NodeHostInfo {
        node_id: node_id.to_string(),
        host: Some(host(host_id, os_account, trust_domain)),
    }
}

#[test]
fn create_is_idempotent_and_persists_slot_ids() {
    let temp = tempdir().unwrap();
    let candidate_sha = "0123456789abcdef0123456789abcdef01234567";

    let first = ValidationSlotSet::create(temp.path(), candidate_sha, "M0-SLOTS-002", 2).unwrap();
    let second = ValidationSlotSet::create(temp.path(), candidate_sha, "M0-SLOTS-002", 5).unwrap();

    assert_eq!(
        first,
        vec![
            "VAL-0123456789ab-1".to_string(),
            "VAL-0123456789ab-2".to_string()
        ]
    );
    assert_eq!(
        second, first,
        "create must be idempotent for the same candidate"
    );

    let ledger_path = temp
        .path()
        .join(".vwl")
        .join("ledger")
        .join("validation_slots")
        .join(format!("{candidate_sha}.yaml"));
    assert!(ledger_path.exists(), "slot set ledger must be persisted");
    let persisted = fs::read_to_string(ledger_path).unwrap();
    assert!(persisted.contains("VAL-0123456789ab-1"));
    assert!(persisted.contains("VAL-0123456789ab-2"));
}

#[test]
fn developer_node_cannot_claim_its_own_candidate_slot() {
    let temp = tempdir().unwrap();
    let candidate_sha = "89abcdef0123456789abcdef0123456789abcdef";
    let slots = ValidationSlotSet::create(temp.path(), candidate_sha, "M0-SLOTS-002", 1).unwrap();
    let developer = node("N101", "host-dev", "alice", "domain-dev");

    let err = ValidationSlotSet::claim(
        temp.path(),
        &slots[0],
        &developer,
        &developer,
        IndependencePolicy::Node,
        Some(120),
        1_700_000_000,
    )
    .unwrap_err()
    .to_string();

    assert!(err.contains("INDEPENDENCE_UNAVAILABLE"), "{err}");
}

#[test]
fn active_slot_claim_conflict_allows_other_open_slot() {
    let temp = tempdir().unwrap();
    let candidate_sha = "fedcba9876543210fedcba9876543210fedcba98";
    let slots = ValidationSlotSet::create(temp.path(), candidate_sha, "M0-SLOTS-002", 2).unwrap();
    let developer = node("N101", "host-dev", "alice", "domain-dev");
    let same_host_validator = node("N201", "host-dev", "alice", "domain-dev");
    let external_validator = node("N918", "host-ext", "bob", "domain-ext");

    let first = ValidationSlotSet::claim(
        temp.path(),
        &slots[0],
        &external_validator,
        &developer,
        IndependencePolicy::Node,
        Some(120),
        1_700_000_010,
    )
    .unwrap();

    assert_eq!(first.slot_id, slots[0]);
    assert_eq!(first.node_id, "N918");
    assert_eq!(first.fence, 1);

    let claimed_err = ValidationSlotSet::claim(
        temp.path(),
        &slots[0],
        &same_host_validator,
        &developer,
        IndependencePolicy::Node,
        Some(120),
        1_700_000_011,
    )
    .unwrap_err()
    .to_string();
    assert!(claimed_err.contains("SLOT_CLAIMED"), "{claimed_err}");

    let second = ValidationSlotSet::claim(
        temp.path(),
        &slots[1],
        &same_host_validator,
        &developer,
        IndependencePolicy::Node,
        Some(120),
        1_700_000_012,
    )
    .unwrap();

    assert_eq!(second.slot_id, slots[1]);
    assert_eq!(second.node_id, "N201");
    assert_eq!(second.fence, 1);
}

#[test]
fn same_node_cannot_claim_two_slots_for_same_candidate() {
    let temp = tempdir().unwrap();
    let candidate_sha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let slots = ValidationSlotSet::create(temp.path(), candidate_sha, "M0-SLOTS-002", 2).unwrap();
    let developer = node("N101", "host-dev", "alice", "domain-dev");
    let same_host_validator = node("N201", "host-dev", "alice", "domain-dev");

    ValidationSlotSet::claim(
        temp.path(),
        &slots[0],
        &same_host_validator,
        &developer,
        IndependencePolicy::Node,
        Some(120),
        1_700_000_020,
    )
    .unwrap();

    let err = ValidationSlotSet::claim(
        temp.path(),
        &slots[1],
        &same_host_validator,
        &developer,
        IndependencePolicy::Node,
        Some(120),
        1_700_000_021,
    )
    .unwrap_err()
    .to_string();

    assert!(err.contains("SLOT_DUPLICATE_NODE"), "{err}");
}

#[test]
fn stale_submission_is_rejected_after_expiry_and_reclaim() {
    let temp = tempdir().unwrap();
    let candidate_sha = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let slots = ValidationSlotSet::create(temp.path(), candidate_sha, "M0-SLOTS-002", 1).unwrap();
    let developer = node("N101", "host-dev", "alice", "domain-dev");
    let same_host_validator = node("N201", "host-dev", "alice", "domain-dev");
    let external_validator = node("N918", "host-ext", "bob", "domain-ext");

    let first = ValidationSlotSet::claim(
        temp.path(),
        &slots[0],
        &same_host_validator,
        &developer,
        IndependencePolicy::Node,
        Some(5),
        1_700_000_030,
    )
    .unwrap();

    let second = ValidationSlotSet::claim(
        temp.path(),
        &slots[0],
        &external_validator,
        &developer,
        IndependencePolicy::Node,
        Some(120),
        1_700_000_035,
    )
    .unwrap();

    assert!(second.fence > first.fence, "reclaim must advance the fence");

    let stale_err = submit(
        temp.path(),
        &slots[0],
        "N201",
        first.fence,
        ValidationVerdict::Confirmed,
        1_700_000_036,
    )
    .unwrap_err()
    .to_string();
    assert!(stale_err.contains("STALE_FENCE"), "{stale_err}");

    submit(
        temp.path(),
        &slots[0],
        "N918",
        second.fence,
        ValidationVerdict::Confirmed,
        1_700_000_036,
    )
    .unwrap();
}

#[test]
fn assurance_transitions_and_descriptions_are_honest() {
    let temp = tempdir().unwrap();
    let candidate_sha = "cccccccccccccccccccccccccccccccccccccccc";
    let slots = ValidationSlotSet::create(temp.path(), candidate_sha, "M0-SLOTS-002", 2).unwrap();
    let developer = node("N101", "host-dev", "alice", "domain-dev");
    let same_host_validator = node("N201", "host-dev", "alice", "domain-dev");
    let external_validator = node("N918", "host-ext", "bob", "domain-ext");

    let initial = status(temp.path(), candidate_sha).unwrap();
    assert_eq!(initial.assurance, AssuranceLevel::Pending);
    assert_eq!(initial.slots[0].state, SlotState::Open);
    assert_eq!(initial.slots[1].state, SlotState::Open);

    let same_host_claim = ValidationSlotSet::claim(
        temp.path(),
        &slots[0],
        &same_host_validator,
        &developer,
        IndependencePolicy::Node,
        Some(120),
        1_700_000_040,
    )
    .unwrap();
    submit(
        temp.path(),
        &slots[0],
        "N201",
        same_host_claim.fence,
        ValidationVerdict::Confirmed,
        1_700_000_041,
    )
    .unwrap();

    let same_host_status = status(temp.path(), candidate_sha).unwrap();
    assert_eq!(
        same_host_status.assurance,
        AssuranceLevel::SameHostIndependentNode
    );
    assert_eq!(
        same_host_status.slots[0].state,
        SlotState::Submitted {
            node: "N201".to_string(),
            verdict: ValidationVerdict::Confirmed,
        }
    );
    assert_eq!(same_host_status.slots[1].state, SlotState::Open);

    let independent_claim = ValidationSlotSet::claim(
        temp.path(),
        &slots[1],
        &external_validator,
        &developer,
        IndependencePolicy::Node,
        Some(120),
        1_700_000_042,
    )
    .unwrap();
    submit(
        temp.path(),
        &slots[1],
        "N918",
        independent_claim.fence,
        ValidationVerdict::Confirmed,
        1_700_000_043,
    )
    .unwrap();

    let independent_status = status(temp.path(), candidate_sha).unwrap();
    assert_eq!(independent_status.assurance, AssuranceLevel::Independent);

    let self_validated = AssuranceLevel::SelfValidated.describe();
    assert!(
        self_validated.contains("does not have independent validation"),
        "{self_validated}"
    );

    let same_host = AssuranceLevel::SameHostIndependentNode.describe();
    assert!(
        same_host.contains("does not have independent validation"),
        "{same_host}"
    );
    assert!(
        same_host.contains("host")
            || same_host.contains("account")
            || same_host.contains("trust domain")
    );

    let independent = AssuranceLevel::Independent.describe();
    assert!(
        independent.contains("has independent validation"),
        "{independent}"
    );

    let pending = AssuranceLevel::Pending.describe();
    assert!(pending.contains("pending"), "{pending}");
}
