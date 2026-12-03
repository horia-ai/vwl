use tempfile::tempdir;
use vwl_core::factory::{
    pick_action, round_robin_order, Action, FactoryState, FactoryStatus, FactoryStore, Role,
};

#[test]
fn pick_action_prefers_developer_resume_then_first_ready_task() {
    let ready = vec!["T-claimed".to_string(), "T-next".to_string()];

    assert_eq!(
        pick_action(Role::Developer, &ready, &[], "N101", true),
        Action::Develop("T-claimed".to_string())
    );
    assert_eq!(
        pick_action(Role::Developer, &ready[1..], &[], "N101", false),
        Action::Develop("T-next".to_string())
    );
}

#[test]
fn pick_action_validator_never_picks_its_own_work() {
    let undecided = vec![
        ("T-1".to_string(), "N101".to_string()),
        ("T-2".to_string(), "N201".to_string()),
    ];

    assert_eq!(
        pick_action(Role::Validator, &[], &undecided, "N101", false),
        Action::Validate("T-2".to_string())
    );
    assert_eq!(
        pick_action(Role::Validator, &[], &undecided, "N201", false),
        Action::Validate("T-1".to_string())
    );
    assert_eq!(
        pick_action(
            Role::Validator,
            &[],
            &[("T-2".to_string(), "N201".to_string())],
            "N201",
            false,
        ),
        Action::Idle("no candidate it may validate".to_string())
    );
}

#[test]
fn pick_action_spec_writer_is_always_idle() {
    assert_eq!(
        pick_action(
            Role::SpecWriter,
            &["T-1".to_string()],
            &[("T-2".to_string(), "N101".to_string())],
            "N301",
            false,
        ),
        Action::Idle("spec writer acts on new issues".to_string())
    );
}

#[test]
fn round_robin_rotation_advances_the_starting_index() {
    let nodes = vec!["N101".to_string(), "N201".to_string(), "N301".to_string()];

    assert_eq!(
        round_robin_order(&nodes, 0),
        vec!["N101".to_string(), "N201".to_string(), "N301".to_string(),]
    );
    assert_eq!(
        round_robin_order(&nodes, 1),
        vec!["N201".to_string(), "N301".to_string(), "N101".to_string(),]
    );
    assert_eq!(
        round_robin_order(&nodes, 2),
        vec!["N301".to_string(), "N101".to_string(), "N201".to_string(),]
    );
}

#[test]
fn factory_state_persists_and_status_transitions_are_atomic() {
    let temp = tempdir().unwrap();
    let store = FactoryStore::new(temp.path());

    let initial = store.load().unwrap();
    assert_eq!(initial.status, FactoryStatus::Stopped);
    assert_eq!(initial.iterations, 0);

    let mut running = store
        .set_status(FactoryStatus::Running, 1_700_000_100)
        .unwrap();
    running.iterations = 3;
    running.last_tick = 1_700_000_101;
    running
        .per_node
        .entry("N101".to_string())
        .or_default()
        .last_action = "develop:T-1".to_string();
    store.save(&running).unwrap();

    let loaded = store.load().unwrap();
    assert_eq!(loaded.status, FactoryStatus::Running);
    assert_eq!(loaded.started_at, 1_700_000_100);
    assert_eq!(loaded.updated_at, 1_700_000_100);
    assert_eq!(loaded.last_tick, 1_700_000_101);
    assert_eq!(loaded.iterations, 3);
    assert_eq!(
        loaded.per_node.get("N101").unwrap().last_action,
        "develop:T-1"
    );

    let paused = store
        .set_status(FactoryStatus::Paused, 1_700_000_102)
        .unwrap();
    assert_eq!(paused.status, FactoryStatus::Paused);
    assert_eq!(paused.started_at, 1_700_000_100);
    assert_eq!(paused.updated_at, 1_700_000_102);
    assert_eq!(paused.iterations, 3);

    let state_path = temp.path().join(".vwl/factory/state.yaml");
    assert!(state_path.exists());
    let state: FactoryState =
        serde_yaml::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(state.status, FactoryStatus::Paused);

    let parent = state_path.parent().unwrap();
    let leftovers: Vec<String> = std::fs::read_dir(parent)
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().to_string_lossy().to_string();
            name.contains("writing").then_some(name)
        })
        .collect();
    assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
}
