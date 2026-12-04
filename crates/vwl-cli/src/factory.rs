use crate::loop_cmds;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;
use vwl_core::factory::Role;
use vwl_core::handoff::{HandoffStore, InterruptionClass};
use vwl_core::taxonomy::{Mode, NodeRegistryStore};
use vwl_core::{
    validation_slot_status, Action, AssuranceLevel, DecisionOutcome, FactoryState, FactoryStatus,
    FactoryStore, IntakeStore, Lineage, LocalLedger, NewAutonomousClaims, Result, ScopeSelector,
    ScopeState, ScopeStore, ValidationSlotSet, ValidationVerdict, VwlError,
};

const SAME_HOST_ASSURANCE_LINE: &str = "assurance: SAME_HOST_INDEPENDENT_NODE - validators are distinct Nodes but share this host; this is not independent of the machine";

#[derive(clap::Subcommand, Debug)]
pub enum FactoryCommands {
    /// Start a factory scope and/or the autonomous node loop.
    ///
    /// `vwl factory start [issue <n> | milestone <m> | project [<p>] | wu <WU>]`
    /// starts (idempotently) a ScopeStore scope. Omitting the selector uses
    /// ScopeStore::resolve_default (or a clear error). Passing any loop flag
    /// (`--once`, `--max-iterations`, `--interval-secs`, `--runtime`, `--drain`)
    /// also starts the autonomous node loop, and with no explicit selector a
    /// default project scope is started so autonomous claims are admitted.
    Start {
        /// Optional scope selector: issue <n> | milestone <m> | project [<p>] | wu <WU>
        #[arg(value_name = "SCOPE", num_args = 0..)]
        scope: Vec<String>,
        #[arg(long)]
        once: bool,
        #[arg(long)]
        max_iterations: Option<u64>,
        #[arg(long)]
        interval_secs: Option<u64>,
        #[arg(long)]
        runtime: Option<String>,
        #[arg(long)]
        drain: bool,
    },
    /// Pause a factory scope (ScopeStore::pause) and the factory loop at the next node boundary.
    ///
    /// `vwl factory pause [issue <n> | milestone <m> | project [<p>] | wu <WU>]`
    Pause {
        /// Optional scope selector: issue <n> | milestone <m> | project [<p>] | wu <WU>
        #[arg(value_name = "SCOPE", num_args = 0..)]
        scope: Vec<String>,
    },
    /// Resume a paused factory scope (ScopeStore::resume) and the paused factory loop.
    ///
    /// `vwl factory resume [issue <n> | milestone <m> | project [<p>] | wu <WU>]`
    Resume {
        /// Optional scope selector: issue <n> | milestone <m> | project [<p>] | wu <WU>
        #[arg(value_name = "SCOPE", num_args = 0..)]
        scope: Vec<String>,
    },
    /// Show factory state. `vwl factory status [<selector>]` prints scope state;
    /// `--json` (no selector) prints the autonomous loop status as JSON.
    Status {
        /// Optional scope selector: issue <n> | milestone <m> | project [<p>] | wu <WU>
        #[arg(value_name = "SCOPE", num_args = 0..)]
        scope: Vec<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeMode {
    Scripted,
    Harness,
}

impl RuntimeMode {
    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "scripted" => Ok(Self::Scripted),
            "harness" => Ok(Self::Harness),
            other => Err(VwlError::InvalidTask(format!(
                "Unknown factory runtime '{other}'. Expected scripted or harness."
            ))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FactoryStatusReport {
    pub state: FactoryState,
    pub ready_count: usize,
    pub undecided_count: usize,
    pub assurance_line: String,
}

#[derive(Debug, Clone)]
struct NodeRuntimeInfo {
    alias: String,
    role: Role,
}

#[derive(Debug, Clone)]
struct CandidateInfo {
    task_id: String,
    developer_alias: String,
    candidate_sha: String,
}

#[derive(Debug, Clone)]
struct IterationSummary {
    active: bool,
    paused: bool,
    drained: bool,
}

pub fn run(repo_root: &Path, cmd: FactoryCommands) -> Result<()> {
    let actor = crate::dev_session::resolve_actor(repo_root, None, "factory");
    match cmd {
        FactoryCommands::Start {
            scope,
            once,
            max_iterations,
            interval_secs,
            runtime,
            drain,
        } => {
            let scope_store = ScopeStore::new(repo_root);
            // Unknown selector keywords are a human-readable error, never a stack trace.
            let explicit = parse_scope_words(repo_root, &scope)?;
            let has_scope = explicit.is_some();
            let has_loop_flag = once
                || max_iterations.is_some()
                || interval_secs.is_some()
                || runtime.is_some()
                || drain;

            // Start the scope (idempotently) when asked for explicitly...
            if let Some(selector) = &explicit {
                let record = scope_store.start(selector, &actor)?;
                println!(
                    "factory scope {} {}",
                    record.scope_key,
                    scope_state_label(record.state)
                );
            }

            if has_scope && !has_loop_flag {
                // scope-only `vwl factory start [<selector>]`
                return Ok(());
            }

            if !has_scope && !has_loop_flag {
                // bare `vwl factory start` -> scope start with default resolution
                let selector = resolve_default_scope(repo_root)?;
                let record = scope_store.start(&selector, &actor)?;
                println!(
                    "factory scope {} {}",
                    record.scope_key,
                    scope_state_label(record.state)
                );
                return Ok(());
            }

            // ...and when starting the autonomous loop with no explicit selector,
            // start a default project scope (best-effort) so autonomous claims are admitted.
            if !has_scope {
                let _ = scope_store.start(&default_project_scope(repo_root), &actor);
            }

            start(
                repo_root,
                once,
                max_iterations,
                interval_secs.unwrap_or(3),
                runtime.as_deref().unwrap_or("harness"),
                drain,
            )
        }
        FactoryCommands::Pause { scope } => {
            // validate + pause a factory scope first (unknown selector / unknown scope -> clear error)
            match parse_scope_words(repo_root, &scope)? {
                Some(selector) => {
                    let record = ScopeStore::new(repo_root).pause(&selector, &actor)?;
                    println!(
                        "factory scope {} {}",
                        record.scope_key,
                        scope_state_label(record.state)
                    );
                }
                None => {
                    // no explicit selector: pause the default scope if one resolves
                    if let Ok(selector) = ScopeStore::resolve_default(repo_root) {
                        if let Ok(record) = ScopeStore::new(repo_root).pause(&selector, &actor) {
                            println!(
                                "factory scope {} {}",
                                record.scope_key,
                                scope_state_label(record.state)
                            );
                        }
                    }
                }
            }
            // pause the autonomous loop at the next node boundary (existing behavior)
            FactoryStore::new(repo_root)
                .set_status(FactoryStatus::Paused, crate::get_now_secs())?;
            println!("factory paused");
            Ok(())
        }
        FactoryCommands::Resume { scope } => {
            // resume a paused factory scope...
            match parse_scope_words(repo_root, &scope)? {
                Some(selector) => {
                    let record = ScopeStore::new(repo_root).resume(&selector, &actor)?;
                    println!(
                        "factory scope {} {}",
                        record.scope_key,
                        scope_state_label(record.state)
                    );
                }
                None => {
                    // no explicit selector: resume the default scope if one resolves
                    if let Ok(selector) = ScopeStore::resolve_default(repo_root) {
                        if let Ok(record) = ScopeStore::new(repo_root).resume(&selector, &actor) {
                            println!(
                                "factory scope {} {}",
                                record.scope_key,
                                scope_state_label(record.state)
                            );
                        }
                    }
                }
            }
            // ...and resume the paused factory loop
            FactoryStore::new(repo_root)
                .set_status(FactoryStatus::Running, crate::get_now_secs())?;
            println!("factory resumed");
            Ok(())
        }
        FactoryCommands::Status { scope, json } => {
            if scope.is_empty() && json {
                // existing autonomous-loop status JSON
                return status_cmd(repo_root, json);
            }
            match parse_scope_words(repo_root, &scope)? {
                Some(selector) => print_scope_status(repo_root, &selector),
                None => {
                    if scope.is_empty() && !json {
                        // bare `vwl factory status`: scope status with default resolution
                        // (ScopeStore::resolve_default, or a clear error)
                        let selector = resolve_default_scope(repo_root)?;
                        print_scope_status(repo_root, &selector)
                    } else {
                        status_cmd(repo_root, json)
                    }
                }
            }
        }
    }
}

/// Lower-case stable label for a scope state.
fn scope_state_label(state: ScopeState) -> &'static str {
    match state {
        ScopeState::Active => "Active",
        ScopeState::Paused => "Paused",
        ScopeState::Completed => "Completed",
        ScopeState::Unknown => "Unknown",
    }
}

/// `factory status [<selector>]`: stable, JSON-free text.
fn print_scope_status(repo_root: &Path, selector: &ScopeSelector) -> Result<()> {
    let store = ScopeStore::new(repo_root);
    let status = store.status(selector)?;
    let key = selector.canonical_key();

    println!("scope: {key}");
    println!("state: {}", status.state);
    let claims = match status.new_autonomous_claims {
        NewAutonomousClaims::Open => "open",
        NewAutonomousClaims::Closed => "closed",
    };
    println!("new autonomous Claims through this scope: {claims}");

    let in_flight = status.in_flight;
    println!("in-flight slots: {}", in_flight.len());
    if in_flight.is_empty() {
        println!("in-flight: (none)");
    } else {
        println!("in-flight: {}", in_flight.join(", "));
    }

    // other active scopes that could still admit new autonomous claims
    let mut others: Vec<String> = store
        .list()?
        .into_iter()
        .filter(|record| record.state == ScopeState::Active && record.scope_key != key)
        .map(|record| record.scope_key)
        .collect();
    others.sort();
    println!(
        "other active scopes that could still admit: {}",
        others.len()
    );
    if others.is_empty() {
        println!("  (none)");
    } else {
        for other in others {
            println!("  - {other}");
        }
    }
    Ok(())
}

/// Resolve an omitted selector to ScopeStore::resolve_default, with a clear human-readable error.
fn resolve_default_scope(repo_root: &Path) -> Result<ScopeSelector> {
    ScopeStore::resolve_default(repo_root).map_err(|err| match err {
        VwlError::LedgerError(msg) if msg.contains("SCOPE_DEFAULT_MISSING") => VwlError::LedgerError(
            "No factory scope selector given and no default scope is configured. Pass a selector (issue <n>, milestone <m>, project [<p>], wu <WU>) or set default_scope in .vwl/factory/config.yaml.".to_string(),
        ),
        other => other,
    })
}

/// Default project scope for autonomous loop admission.
fn default_project_scope(repo_root: &Path) -> ScopeSelector {
    ScopeSelector::Project(project_name(repo_root))
}

/// Project name for the repo (`.vwl/project.yaml` `name`, else repo directory name).
fn project_name(repo_root: &Path) -> String {
    if let Ok(raw) = std::fs::read_to_string(repo_root.join(".vwl").join("project.yaml")) {
        if let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(&raw) {
            if let Some(name) = value.get("name").and_then(|n| n.as_str()) {
                if !name.trim().is_empty() {
                    return name.trim().to_string();
                }
            }
        }
    }
    repo_root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "default".to_string())
}

/// Build the factory-scope [`Lineage`] (only source for scope membership).
pub(crate) fn build_lineage(repo_root: &Path) -> Lineage {
    IntakeStore::lineage(repo_root, &project_name(repo_root)).unwrap_or_default()
}

/// Parse optional scope words `[issue <n> | milestone <m> | project [<p>] | wu <WU>]`.
///
/// Empty -> `Ok(None)`. Unknown keyword / malformed value -> human-readable error.
fn parse_scope_words(repo_root: &Path, words: &[String]) -> Result<Option<ScopeSelector>> {
    let words: Vec<String> = words
        .iter()
        .map(|w| w.trim().to_string())
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return Ok(None);
    }

    let first = words[0].trim();
    // support both `keyword <value>` and `keyword:value` forms
    let (kw, inline_value) = match first.split_once(':') {
        Some((head, tail)) => (head.trim().to_ascii_lowercase(), tail.trim().to_string()),
        None => (first.to_ascii_lowercase(), String::new()),
    };
    let keyword = kw;
    let value_at = |idx: usize| -> Option<String> {
        words
            .get(idx)
            .map(|v| v.trim().trim_start_matches('#').to_string())
            .filter(|v| !v.is_empty())
    };
    let inline_value = inline_value.trim_start_matches('#').to_string();
    let unknown = || {
        VwlError::InvalidTask(format!(
            "Unknown scope selector '{}'. Use issue <n>, milestone <m>, project [<p>], or wu <WU>.",
            words.join(" ")
        ))
    };

    let inline_or_next = |idx: usize| -> Option<String> {
        if !inline_value.is_empty() {
            Some(inline_value.clone())
        } else {
            value_at(idx)
        }
    };

    match keyword.as_str() {
        "issue" => {
            let raw = inline_or_next(1).ok_or_else(unknown)?;
            let issue = raw.parse::<u64>().map_err(|_| unknown())?;
            Ok(Some(ScopeSelector::Issue(issue)))
        }
        "milestone" => {
            let value = inline_or_next(1).ok_or_else(unknown)?;
            Ok(Some(ScopeSelector::Milestone(value)))
        }
        "project" => {
            let value = inline_or_next(1).unwrap_or_else(|| project_name(repo_root));
            Ok(Some(ScopeSelector::Project(value)))
        }
        "wu" | "workunit" | "work-unit" => {
            let value = inline_or_next(1).ok_or_else(unknown)?;
            Ok(Some(ScopeSelector::WorkUnit(value)))
        }
        _ => Err(unknown()),
    }
}

fn start(
    repo_root: &Path,
    once: bool,
    max_iterations: Option<u64>,
    interval_secs: u64,
    runtime: &str,
    drain: bool,
) -> Result<()> {
    let runtime = RuntimeMode::parse(runtime)?;
    let store = FactoryStore::new(repo_root);
    let now = crate::get_now_secs();
    let initial = store.load()?;
    if matches!(initial.status, FactoryStatus::Paused) {
        let mut paused = initial;
        if paused.started_at == 0 {
            paused.started_at = now;
            paused.updated_at = now;
            store.save(&paused)?;
        }
    } else {
        store.set_status(
            if drain {
                FactoryStatus::Draining
            } else {
                FactoryStatus::Running
            },
            now,
        )?;
    }

    let nodes = local_nodes(repo_root)?;
    if nodes.is_empty() {
        return Err(VwlError::InvalidTask(
            "No local nodes are registered for factory work".to_string(),
        ));
    }

    loop {
        let state = store.load()?;
        match state.status {
            FactoryStatus::Paused => {
                thread::sleep(pause_poll_interval(interval_secs));
                continue;
            }
            FactoryStatus::Stopped => break,
            FactoryStatus::Running | FactoryStatus::Draining => {}
        }
        if matches!(state.status, FactoryStatus::Stopped) {
            break;
        }
        if once && state.iterations >= 1 {
            let _ = store.set_status(FactoryStatus::Stopped, crate::get_now_secs())?;
            break;
        }
        if let Some(limit) = max_iterations {
            if state.iterations >= limit {
                let _ = store.set_status(FactoryStatus::Stopped, crate::get_now_secs())?;
                break;
            }
        }

        let summary = run_iteration(repo_root, &store, runtime, &nodes)?;
        if summary.paused {
            thread::sleep(pause_poll_interval(interval_secs));
            continue;
        }
        let state = store.load()?;

        let should_stop = summary.drained
            || once
            || max_iterations.is_some_and(|limit| state.iterations >= limit)
            || !summary.active;

        if should_stop {
            let _ = store.set_status(FactoryStatus::Stopped, crate::get_now_secs())?;
            break;
        }

        if interval_secs > 0 {
            thread::sleep(Duration::from_secs(interval_secs));
        }
    }

    let report = collect_status(repo_root)?;
    println!(
        "factory stopped after {} iteration(s); ready={}, undecided={}",
        report.state.iterations, report.ready_count, report.undecided_count
    );
    println!("{}", report.assurance_line);
    Ok(())
}

fn status_cmd(repo_root: &Path, json: bool) -> Result<()> {
    let report = collect_status(repo_root)?;
    if json {
        let payload = serde_json::json!({
            "status": report.state.status,
            "started_at": report.state.started_at,
            "updated_at": report.state.updated_at,
            "last_tick": report.state.last_tick,
            "iterations": report.state.iterations,
            "ready_count": report.ready_count,
            "undecided_count": report.undecided_count,
            "per_node": report.state.per_node,
            "assurance": report.assurance_line,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload)
                .map_err(|err| VwlError::SerializationError(err.to_string()))?
        );
    } else {
        println!("status: {:?}", report.state.status);
        println!("iterations: {}", report.state.iterations);
        println!("ready: {}", report.ready_count);
        println!("undecided: {}", report.undecided_count);
        println!("{}", report.assurance_line);
        for (alias, activity) in &report.state.per_node {
            println!(
                "node {}: action={} task={} idle_ticks={} actions={}",
                alias,
                activity.last_action,
                activity.last_task.as_deref().unwrap_or("-"),
                activity.idle_ticks,
                activity.actions
            );
        }
    }
    Ok(())
}

fn collect_status(repo_root: &Path) -> Result<FactoryStatusReport> {
    let store = FactoryStore::new(repo_root);
    let state = store.load()?;
    let ready_count = ready_task_ids(repo_root)?.len();
    let candidates = undecided_candidates(repo_root)?;
    let assurance_line = assurance_line_for(repo_root, &candidates)?;
    Ok(FactoryStatusReport {
        state,
        ready_count,
        undecided_count: candidates.len(),
        assurance_line,
    })
}

fn run_iteration(
    repo_root: &Path,
    store: &FactoryStore,
    runtime: RuntimeMode,
    nodes: &[NodeRuntimeInfo],
) -> Result<IterationSummary> {
    let mut state = store.load()?;
    let order = vwl_core::factory::round_robin_order(
        &nodes
            .iter()
            .map(|node| node.alias.clone())
            .collect::<Vec<_>>(),
        state.iterations as usize,
    );
    let mut any_active = false;
    let mut paused = false;
    let mut drained = false;

    for alias in order {
        state = store.load()?;
        match state.status {
            FactoryStatus::Paused => {
                paused = true;
                break;
            }
            FactoryStatus::Stopped => {
                drained = true;
                break;
            }
            FactoryStatus::Running | FactoryStatus::Draining => {}
        }

        let Some(node) = nodes.iter().find(|node| node.alias == alias) else {
            continue;
        };

        let ready = ready_tasks_for_node(repo_root, &node.alias)?;
        let undecided = undecided_pairs(repo_root)?;
        let action = vwl_core::factory::pick_action(
            node.role,
            &ready,
            &undecided,
            &node.alias,
            has_active_claim(repo_root, &node.alias)?,
        );

        let did_work = execute_action(repo_root, runtime, node, action.clone(), &mut state)?;
        if did_work {
            any_active = true;
        }

        state.last_tick = crate::get_now_secs();
        state.updated_at = state.last_tick;
        store.save(&state)?;

        if matches!(state.status, FactoryStatus::Draining) && did_work {
            drained = true;
            break;
        }
    }

    if !paused {
        state.iterations = state.iterations.saturating_add(1);
        // Disk hygiene (M0-DISK-001): reclaim target/ of Confirmed worktrees every 5 iterations.
        if state.iterations % 5 == 0 {
            crate::disk::auto_sweep(repo_root, "factory loop", None);
        }
        state.last_tick = crate::get_now_secs();
        state.updated_at = state.last_tick;
        store.save(&state)?;
    }

    Ok(IterationSummary {
        active: any_active,
        paused,
        drained,
    })
}

fn execute_action(
    repo_root: &Path,
    runtime: RuntimeMode,
    node: &NodeRuntimeInfo,
    action: Action,
    state: &mut FactoryState,
) -> Result<bool> {
    let entry = state.per_node.entry(node.alias.clone()).or_default();
    match action {
        Action::Idle(reason) => {
            entry.last_action = format!("idle:{reason}");
            entry.last_task = None;
            entry.idle_ticks = entry.idle_ticks.saturating_add(1);
            Ok(false)
        }
        Action::Develop(task_id) => {
            entry.last_task = Some(task_id.clone());
            entry.actions = entry.actions.saturating_add(1);
            entry.idle_ticks = 0;

            match develop_task(repo_root, runtime, &node.alias, &task_id) {
                Ok(()) => {
                    entry.last_action = format!("develop:{task_id}");
                    Ok(true)
                }
                Err(err) if is_lost_claim(&err) => {
                    entry.last_action = format!("lost-claim:{task_id}");
                    Ok(false)
                }
                Err(err) => {
                    let msg = format!("error: {}", err.to_string().replace('\n', " "));
                    // print a refusal once, not on every iteration
                    if entry.last_action != msg {
                        eprintln!(
                            "factory: node {} could not take {task_id}: {}",
                            node.alias,
                            err.to_string().replace('\n', " ")
                        );
                    }
                    entry.last_action = msg;
                    Ok(false)
                }
            }
        }
        Action::Validate(task_id) => {
            entry.last_task = Some(task_id.clone());
            entry.actions = entry.actions.saturating_add(1);
            entry.idle_ticks = 0;

            match validate_task(repo_root, &node.alias, &task_id) {
                Ok(()) => {
                    entry.last_action = format!("validate:{task_id}");
                    Ok(true)
                }
                Err(err) if is_lost_claim(&err) => {
                    entry.last_action = format!("lost-claim:{task_id}");
                    Ok(false)
                }
                Err(err) => {
                    entry.last_action = format!("error: {}", err.to_string().replace('\n', " "));
                    Ok(false)
                }
            }
        }
    }
}

fn develop_task(
    repo_root: &Path,
    runtime: RuntimeMode,
    node_alias: &str,
    task_id: &str,
) -> Result<()> {
    loop_cmds::take(
        repo_root,
        Some(task_id.to_string()),
        Some(node_alias.to_string()),
        "factory",
        true, // autonomous: Node autonomy gate + ScopeStore::admit_claim inside the atomic claim
    )?;
    let task = LocalLedger::new(repo_root)?
        .get_tasks()?
        .into_iter()
        .find(|task| task.id == task_id)
        .ok_or_else(|| VwlError::InvalidTask(format!("Task '{task_id}' not found in ledger")))?;
    let worktree = crate::prepare_task_worktree(repo_root, &task)?;

    match runtime {
        RuntimeMode::Scripted => run_scripted_dev(repo_root, &worktree)?,
        RuntimeMode::Harness => run_harness_dev(repo_root, &task, &worktree)?,
    }

    loop_cmds::finish(&worktree, Some(task_id.to_string()), false)?;
    Ok(())
}

fn validate_task(repo_root: &Path, node_alias: &str, task_id: &str) -> Result<()> {
    let decision = with_scrubbed_factory_env(|| {
        loop_cmds::validate(
            repo_root,
            Some(task_id.to_string()),
            Some(node_alias.to_string()),
            "node",
        )
    })?;

    let candidate = if decision.subject.is_empty() {
        let Some(candidate) = latest_candidate_for_task(repo_root, task_id)? else {
            return Ok(());
        };
        candidate
    } else {
        decision.subject.clone()
    };

    let developer = latest_developer_alias_for_task(repo_root, task_id)?.ok_or_else(|| {
        VwlError::InvalidTask(format!("No developer lineage found for '{task_id}'"))
    })?;
    let registry = NodeRegistryStore::new(repo_root);
    let developer_info = registry.node_host_info_for_actor(&developer)?;
    let validator_info = registry.node_host_info(node_alias)?;
    let slots = ValidationSlotSet::create(repo_root, &candidate, task_id, 1)?;
    let claim = ValidationSlotSet::claim(
        repo_root,
        &slots[0],
        &validator_info,
        &developer_info,
        vwl_core::IndependencePolicy::Node,
        None,
        crate::get_now_secs(),
    )?;
    let verdict = match decision.outcome {
        DecisionOutcome::Confirmed => ValidationVerdict::Confirmed,
        DecisionOutcome::Rejected => ValidationVerdict::Rejected,
        DecisionOutcome::Pending => return Ok(()),
    };
    vwl_core::submit_validation_slot(
        repo_root,
        &claim.slot_id,
        &claim.node_id,
        claim.fence,
        verdict,
        crate::get_now_secs(),
    )?;
    Ok(())
}

fn run_scripted_dev(repo_root: &Path, worktree: &Path) -> Result<()> {
    let command = std::env::var("VWL_FACTORY_DEV_CMD").map_err(|_| {
        VwlError::InvalidTask("VWL_FACTORY_DEV_CMD is required for --runtime scripted".to_string())
    })?;
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command).current_dir(worktree);
    scrub_nested_env(&mut cmd);
    cmd.env("PWD", worktree);
    if !crate::head_sha(repo_root)?.is_empty() {
        cmd.env(
            "VWL_FACTORY_REPO_ROOT",
            repo_root.to_string_lossy().to_string(),
        );
    }
    let status = cmd.status()?;
    if !status.success() {
        return Err(VwlError::VerificationFailed(format!(
            "Factory scripted runtime exited with status {status}"
        )));
    }
    Ok(())
}

fn run_harness_dev(repo_root: &Path, task: &vwl_core::Task, worktree: &Path) -> Result<()> {
    with_scrubbed_factory_env(|| {
        crate::spawn_developer_harness(task, "opencode", worktree, false, &[])?;
        crate::auto_commit_developer_changes(repo_root, task, "opencode", worktree)
    })
}

fn scrub_nested_env(cmd: &mut Command) {
    for var in scrubbed_env_var_names() {
        cmd.env_remove(var);
    }
    vwl_core::git_env::scrub_git_env(cmd);
}

fn scrubbed_env_var_names() -> Vec<String> {
    let mut vars = vec!["VWL_STRICT_ISOLATION".to_string(), "VWL_NODE".to_string()];
    vars.extend(
        std::env::vars_os()
            .filter_map(|(key, _)| key.into_string().ok())
            .filter(|key| key.starts_with("VWL_VERIFY_")),
    );
    vars.sort();
    vars.dedup();
    vars
}

fn with_scrubbed_factory_env<F, T>(f: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    let names = scrubbed_env_var_names();
    let saved = names
        .iter()
        .map(|name| (name.clone(), std::env::var_os(name)))
        .collect::<Vec<_>>();
    for name in &names {
        std::env::remove_var(name);
    }
    let result = f();
    restore_env(saved);
    result
}

fn restore_env(saved: Vec<(String, Option<OsString>)>) {
    for (name, value) in saved {
        if let Some(value) = value {
            std::env::set_var(name, value);
        } else {
            std::env::remove_var(name);
        }
    }
}

fn pause_poll_interval(interval_secs: u64) -> Duration {
    if interval_secs == 0 {
        Duration::from_millis(100)
    } else {
        Duration::from_secs(interval_secs)
    }
}

fn local_nodes(repo_root: &Path) -> Result<Vec<NodeRuntimeInfo>> {
    let registry = NodeRegistryStore::new(repo_root);
    let nodes = registry.list_nodes()?;
    Ok(nodes
        .into_iter()
        .map(|node| NodeRuntimeInfo {
            alias: node.alias,
            role: match node.mode {
                Mode::SpecWriter => Role::SpecWriter,
                Mode::Developer => Role::Developer,
                Mode::Validator => Role::Validator,
            },
        })
        .collect())
}

fn ready_task_ids(repo_root: &Path) -> Result<Vec<String>> {
    let registry = NodeRegistryStore::new(repo_root);
    let actor = registry
        .list_nodes()?
        .into_iter()
        .find(|node| node.mode == Mode::Developer)
        .map(|node| node.alias)
        .unwrap_or_else(|| "developer".to_string());
    let (_, ready) = loop_cmds::ready_tasks(repo_root, &actor)?;
    Ok(ready
        .into_iter()
        .map(|task| task.id)
        .filter(|id| admitted_by_active_scope(repo_root, id))
        .collect())
}

/// Does any active scope admit this task? (same lineage predicate as the atomic Claim, M0-SCOPEFIX-002)
fn admitted_by_active_scope(repo_root: &Path, task_id: &str) -> bool {
    let lineage = build_lineage(repo_root);
    vwl_core::ScopeStore::admit_claim(repo_root, task_id, &lineage, crate::get_now_secs()).is_ok()
}

fn ready_tasks_for_node(repo_root: &Path, node_alias: &str) -> Result<Vec<String>> {
    let (mine, ready) = loop_cmds::ready_tasks(repo_root, node_alias)?;
    // Tasks this Node already holds stay resumable whatever the scope state (in-flight claims drain);
    // new work is offered only when an active scope admits it.
    let lineage = build_lineage(repo_root);
    let mut ids = mine
        .into_iter()
        .map(|task| task.id)
        // a stale claim no scope admits (active or draining) is skipped, not resumed
        .filter(|id| vwl_core::ScopeStore::admits_active_or_paused(repo_root, id, &lineage))
        .collect::<Vec<_>>();
    ids.extend(
        ready
            .into_iter()
            .map(|task| task.id)
            .filter(|id| admitted_by_active_scope(repo_root, id)),
    );
    Ok(ids)
}

fn has_active_claim(repo_root: &Path, node_alias: &str) -> Result<bool> {
    let (mine, _) = loop_cmds::ready_tasks(repo_root, node_alias)?;
    let lineage = build_lineage(repo_root);
    Ok(mine
        .iter()
        .any(|task| vwl_core::ScopeStore::admits_active_or_paused(repo_root, &task.id, &lineage)))
}

/// The task's newest candidate by LEDGER (chain) order, never by commit-sha string order (#498).
fn latest_candidate_for_task(repo_root: &Path, task_id: &str) -> Result<Option<String>> {
    let work_units = LocalLedger::new(repo_root)?.get_work_units()?;
    let pos = loop_cmds::chain_positions(repo_root);
    let position = |wu: &vwl_core::WorkUnit| {
        pos.get(&wu.candidate)
            .or_else(|| pos.get(&wu.commit))
            .copied()
            .unwrap_or(0)
    };
    Ok(work_units
        .into_iter()
        .filter(|wu| wu.task == task_id && !wu.candidate.is_empty())
        .max_by_key(|wu| position(wu))
        .map(|wu| wu.candidate))
}

fn latest_developer_alias_for_task(repo_root: &Path, task_id: &str) -> Result<Option<String>> {
    Ok(HandoffStore::new(repo_root)
        .latest(task_id)?
        .map(|checkpoint| checkpoint.node_id))
}

fn undecided_candidates(repo_root: &Path) -> Result<Vec<CandidateInfo>> {
    let ledger = LocalLedger::new(repo_root)?;
    // Only work the active scopes admit, only the latest candidate of a task, never an already
    // Confirmed task (M0-SCOPEFIX-001): historical/superseded candidates must not be re-judged.
    let lineage = build_lineage(repo_root);
    let now = crate::get_now_secs();
    let work_units: Vec<_> = loop_cmds::validation_candidates(repo_root)?
        .into_iter()
        .filter(|wu| vwl_core::ScopeStore::admit_claim(repo_root, &wu.task, &lineage, now).is_ok())
        .collect();
    let lineage_store = HandoffStore::new(repo_root);
    let mut out = Vec::new();
    for wu in work_units {
        let developer_alias = lineage_store
            .latest(&wu.task)?
            .map(|checkpoint| checkpoint.node_id)
            .unwrap_or_else(|| "unknown".to_string());
        out.push(CandidateInfo {
            task_id: wu.task,
            developer_alias,
            candidate_sha: if wu.candidate.is_empty() {
                wu.commit
            } else {
                wu.candidate
            },
        });
    }
    let _ = ledger;
    Ok(out)
}

fn undecided_pairs(repo_root: &Path) -> Result<Vec<(String, String)>> {
    Ok(undecided_candidates(repo_root)?
        .into_iter()
        .map(|candidate| (candidate.task_id, candidate.developer_alias))
        .collect())
}

fn assurance_line_for(repo_root: &Path, candidates: &[CandidateInfo]) -> Result<String> {
    let mut same_host_seen = false;
    let mut independent_seen = false;

    for candidate in candidates {
        if let Ok(status) = validation_slot_status(repo_root, &candidate.candidate_sha) {
            match status.assurance {
                AssuranceLevel::SameHostIndependentNode => same_host_seen = true,
                AssuranceLevel::Independent => independent_seen = true,
                _ => {}
            }
        }
    }

    if same_host_seen || !independent_seen {
        Ok(SAME_HOST_ASSURANCE_LINE.to_string())
    } else {
        Ok(
            "assurance: INDEPENDENT - candidate has validation from a distinct host/account/domain"
                .to_string(),
        )
    }
}

fn is_lost_claim(err: &VwlError) -> bool {
    let text = err.to_string();
    text.contains("CLAIM_CONFLICT") || text.contains("STALE_FENCE") || text.contains("SLOT_CLAIMED")
}

#[allow(dead_code)]
fn _debug_snapshot(repo_root: &Path) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for candidate in undecided_candidates(repo_root)? {
        map.insert(candidate.task_id, candidate.candidate_sha);
    }
    Ok(map)
}

#[allow(dead_code)]
fn interrupt_active_session(repo_root: &Path, task_id: &str) -> Result<()> {
    if let Some(current) = HandoffStore::new(repo_root).latest(task_id)? {
        if current.interruption.is_none() {
            let _ = HandoffStore::new(repo_root)
                .interrupt(current, InterruptionClass::HarnessExited)?;
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn task_worktree(repo_root: &Path, task_id: &str) -> PathBuf {
    repo_root.join(".vwl").join("worktrees").join(task_id)
}
