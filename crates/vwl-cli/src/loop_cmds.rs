//! Harness-first role loop: `vwl next | take | finish | validate`. One session in one harness
//! can play Spec Writer (`/spec`), Developer (`/dev`) or Validator (`/validate`) without juggling
//! terminals; every command is a thin, role-aware layer over the same ledger primitives
//! (claim lease, Execution lineage, WorkUnit, acceptance Proofs, Decision).

use crate::dev_session;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use vwl_core::error::{Result, VwlError};
use vwl_core::handoff::HandoffStore;
use vwl_core::taxonomy::{Mode, NodeRegistryStore};
use vwl_core::{
    Claim, ClaimLeaseStore, Decision, DecisionOutcome, GitInspector, LocalLedger, Task, WorkUnit,
};

fn now() -> u64 {
    crate::get_now_secs()
}

fn confirmed_or_rejected(ledger: &LocalLedger) -> Result<(HashSet<String>, HashSet<String>)> {
    let decisions = ledger.get_decisions()?;
    let mut confirmed = HashSet::new();
    let mut decided = HashSet::new();
    for wu in ledger.get_work_units()? {
        for d in decisions.iter().filter(|d| {
            d.subject == wu.commit || (!wu.candidate.is_empty() && d.subject == wu.candidate)
        }) {
            if matches!(
                d.outcome,
                DecisionOutcome::Confirmed | DecisionOutcome::Rejected
            ) {
                decided.insert(wu.candidate.clone());
                decided.insert(wu.commit.clone());
            }
            if d.outcome == DecisionOutcome::Confirmed {
                confirmed.insert(wu.task.clone());
            }
        }
    }
    Ok((confirmed, decided))
}

/// Tasks whose dependencies are met, not yet confirmed, and not actively held by another Node.
pub(crate) fn ready_tasks(repo_root: &Path, actor: &str) -> Result<(Vec<Task>, Vec<Task>)> {
    let ledger = LocalLedger::new(repo_root)?;
    let graph = ledger.get_task_graph()?;
    let (confirmed, _) = confirmed_or_rejected(&ledger)?;
    let leases = ClaimLeaseStore::new(repo_root);
    let mut mine = Vec::new();
    let mut ready = Vec::new();
    for t in graph.get_frontier(&confirmed) {
        if confirmed.contains(&t.id) {
            continue;
        }
        match leases.get_lease(&t.id)? {
            Some(l) if !l.released && l.owner_node_id == actor => mine.push(t),
            Some(l) if !l.released => continue,
            _ => ready.push(t),
        }
    }
    Ok((mine, ready))
}

/// Candidate WorkUnits that have no Confirmed/Rejected decision yet.
pub(crate) fn undecided(repo_root: &Path) -> Result<Vec<WorkUnit>> {
    let ledger = LocalLedger::new(repo_root)?;
    let (_, decided) = confirmed_or_rejected(&ledger)?;
    Ok(ledger
        .get_work_units()?
        .into_iter()
        .filter(|w| {
            !decided.contains(&w.candidate)
                && !decided.contains(&w.commit)
                && !w.candidate.is_empty()
        })
        .collect())
}

/// Position of each work unit in the ledger chain (later = newer). Used to find a task's latest candidate.
pub(crate) fn chain_positions(repo_root: &Path) -> std::collections::HashMap<String, usize> {
    let raw = std::fs::read_to_string(repo_root.join(".vwl").join("ledger").join("chain.jsonl"))
        .unwrap_or_default();
    let mut pos = std::collections::HashMap::new();
    for (i, line) in raw.lines().enumerate() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            if v["kind"] == "work_unit" {
                if let Some(id) = v["object_id"].as_str() {
                    pos.insert(id.to_string(), i);
                }
            }
        }
    }
    pos
}

/// Candidates the autonomous loop may validate (M0-SCOPEFIX-001): undecided, the LATEST candidate of
/// their task, for a task with no Confirmed decision yet. Scope admission is applied by the caller.
pub(crate) fn validation_candidates(repo_root: &Path) -> Result<Vec<WorkUnit>> {
    let ledger = LocalLedger::new(repo_root)?;
    let (confirmed, _) = confirmed_or_rejected(&ledger)?;
    let pos = chain_positions(repo_root);
    let newest = |w: &WorkUnit| {
        pos.get(&w.candidate)
            .or_else(|| pos.get(&w.commit))
            .copied()
            .unwrap_or(0)
    };
    let all = ledger.get_work_units()?;
    let mut latest: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for w in &all {
        let e = latest.entry(w.task.clone()).or_insert(0);
        *e = (*e).max(newest(w));
    }
    Ok(undecided(repo_root)?
        .into_iter()
        .filter(|w| !confirmed.contains(&w.task) && newest(w) == latest[&w.task])
        .collect())
}

fn node_mode(repo_root: &Path, alias: &str) -> Option<Mode> {
    NodeRegistryStore::new(repo_root)
        .list_nodes()
        .ok()?
        .into_iter()
        .find(|n| n.alias == alias || n.node_id == alias)
        .map(|n| n.mode)
}

/// Which Node is this session? `--node`, then `$VWL_NODE`, then `vwl node use` (`.vwl/active_node`),
/// then the only registered Node. `None` means "ambiguous: show every role".
pub fn resolve_node_alias(repo_root: &Path, explicit: Option<String>) -> Option<String> {
    let nodes = NodeRegistryStore::new(repo_root)
        .list_nodes()
        .unwrap_or_default();
    let canon = |wanted: &str| {
        nodes
            .iter()
            .find(|n| n.alias == wanted || n.node_id == wanted)
            .map(|n| n.alias.clone())
    };
    if let Some(e) = explicit {
        return Some(canon(&e).unwrap_or(e));
    }
    if let Ok(v) = std::env::var("VWL_NODE") {
        if let Some(a) = canon(v.trim()) {
            return Some(a);
        }
    }
    if let Ok(v) = std::fs::read_to_string(repo_root.join(".vwl").join("active_node")) {
        if let Some(a) = canon(v.trim()) {
            return Some(a);
        }
    }
    (nodes.len() == 1).then(|| nodes[0].alias.clone())
}

pub fn use_node(repo_root: &Path, alias: &str) -> Result<()> {
    let Some(a) = NodeRegistryStore::new(repo_root)
        .list_nodes()?
        .into_iter()
        .find(|n| n.alias == alias || n.node_id == alias)
        .map(|n| n.alias)
    else {
        return Err(VwlError::InvalidTask(format!(
            "Unknown node '{alias}'. Run `vwl node list`."
        )));
    };
    std::fs::write(repo_root.join(".vwl").join("active_node"), format!("{a}\n"))?;
    println!("This checkout now acts as {a}. (Per session, prefer VWL_NODE={a} when starting the harness.)");
    Ok(())
}

pub fn whoami(repo_root: &Path, node: Option<String>) -> Result<()> {
    match resolve_node_alias(repo_root, node) {
        Some(a) => {
            let mode = node_mode(repo_root, &a);
            let loop_hint = match mode {
                Some(Mode::Developer) => "developer -> /dev (vwl take, work, vwl finish)",
                Some(Mode::Validator) => "validator -> /validate (vwl validate)",
                Some(Mode::SpecWriter) => "spec writer -> /spec (vwl spec new)",
                None => "unknown mode",
            };
            println!("You are {a}: {loop_hint}");
        }
        None => println!(
            "No active node. Set one: `VWL_NODE=<alias>` when starting the harness, or `vwl node use <alias>`. See `vwl node list`."
        ),
    }
    Ok(())
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").chars().take(100).collect()
}

pub fn next(repo_root: &Path, node: Option<String>, role: Option<String>) -> Result<()> {
    let node = resolve_node_alias(repo_root, node);
    let actor = dev_session::resolve_actor(repo_root, node.as_deref(), "dev");
    let role = role.map(|r| r.to_ascii_lowercase()).or_else(|| {
        node.as_deref()
            .and_then(|n| node_mode(repo_root, n))
            .map(|m| match m {
                Mode::Developer => "developer".to_string(),
                Mode::Validator => "validator".to_string(),
                _ => "spec".to_string(),
            })
    });
    let show = |r: &str| {
        role.as_deref()
            .is_none_or(|x| x == r || (r == "spec" && x == "spec_writer"))
    };
    println!("=== [VWL NEXT] ===");
    if show("developer") {
        let (mine, ready) = ready_tasks(repo_root, &actor)?;
        println!("Developer ({actor}):");
        for t in &mine {
            println!(
                "  IN PROGRESS {}: work in .vwl/worktrees/{}, commit, then run `vwl finish`",
                t.id, t.id
            );
        }
        for t in &ready {
            println!("  READY {}: {}", t.id, first_line(&t.objective));
        }
        if let Some(t) = ready.first() {
            println!(
                "  -> start with: vwl take --task {}   (or just `vwl take`)",
                t.id
            );
        } else if mine.is_empty() {
            println!("  Nothing is ready. Ask the spec writer (/spec) to admit a task.");
        }
    }
    if show("validator") {
        let pending = undecided(repo_root)?;
        println!("Validator:");
        for w in &pending {
            println!(
                "  WAITING {} @ {}",
                w.task,
                &w.candidate[..w.candidate.len().min(12)]
            );
        }
        if let Some(w) = pending.first() {
            println!(
                "  -> verify with: vwl validate --task {} (use a Node different from the developer)",
                w.task
            );
        } else {
            println!("  Nothing is waiting for validation.");
        }
    }
    if show("spec") && role.is_some() {
        println!("Spec writer: describe the work; /spec admits tasks whose acceptance are runnable commands.");
    }
    Ok(())
}

pub fn take(
    repo_root: &Path,
    task: Option<String>,
    node: Option<String>,
    harness: &str,
    autonomous: bool,
) -> Result<()> {
    let node = resolve_node_alias(repo_root, node);
    let actor = dev_session::resolve_actor(repo_root, node.as_deref(), harness);

    // M0-CLI-002: an *autonomous* take requires the Node to be ACTIVE_AUTONOMOUS (not MANUAL_ONLY /
    // PAUSED_*). A *manual* take (no `--autonomous`) is unaffected.
    if autonomous {
        let alias = node.clone().unwrap_or_else(|| actor.clone());
        crate::node_wake::check_autonomous_take(repo_root, &alias, true)?;
    }
    let ledger = LocalLedger::new(repo_root)?;
    let task = match task {
        Some(id) => ledger
            .get_tasks()?
            .into_iter()
            .find(|t| t.id == id)
            .ok_or_else(|| VwlError::InvalidTask(format!("Task '{id}' not found in ledger")))?,
        None => {
            let (mine, ready) = ready_tasks(repo_root, &actor)?;
            mine.into_iter().chain(ready).next().ok_or_else(|| {
                VwlError::InvalidTask(
                    "Nothing is ready to take. Ask the spec writer (/spec) to admit a task."
                        .to_string(),
                )
            })?
        }
    };
    let t = now();
    if autonomous {
        // Autonomous admission: ScopeStore::admit_claim runs inside the atomic claim so a
        // paused/closed scope rejects the claim even when racing a pause. This never
        // auto-starts a scope; only the manual bounded path below runs without one.
        claim_autonomous(repo_root, &task, &actor, harness, t)?;
    } else {
        // Manual `vwl take` / `/dev`: separate bounded admission; does NOT auto-start a scope.
        dev_session::begin_session(repo_root, &task, &actor, harness, t)?;
        let _ = ledger.append_claim(&Claim::new(&task.id, &actor, t));
    }
    let wt = match crate::prepare_task_worktree(repo_root, &task) {
        Ok(p) => p,
        Err(e) => {
            dev_session::interrupt_session(repo_root, &task.id, &e.to_string());
            return Err(e);
        }
    };
    println!("Task: {}", task.id);
    println!("Objective: {}", task.objective);
    println!("Acceptance (must pass): {}", task.acceptance.join(" ; "));
    println!("Worktree: {}", wt.display());
    println!("You are {actor}. Work ONLY in the worktree (cd there), TDD, commit your work, then run `vwl finish`.");
    println!(
        "Full context (and any handoff notes): {}/TASK.md",
        wt.display()
    );
    Ok(())
}

/// Autonomous atomic claim: `ScopeStore::admit_claim` is called inside the atomic claim so a
/// paused/closed scope rejects the claim even when racing a pause. On a scope rejection the
/// freshly acquired claim lease is released and no worktree/session is started.
fn claim_autonomous(
    repo_root: &Path,
    task: &Task,
    actor: &str,
    harness: &str,
    now: u64,
) -> Result<()> {
    use vwl_core::{ClaimLeaseStore, ScopeStore};

    let lineage = crate::factory::build_lineage(repo_root);

    // Atomic scope admission check (holds ScopeStore's store lock, shared with pause/resume).
    ScopeStore::admit_claim(repo_root, &task.id, &lineage, now)?;

    let leases = ClaimLeaseStore::new(repo_root);
    // Atomic claim lease (CAS); then re-verify scope admission inside the held claim.
    dev_session::begin_session(repo_root, task, actor, harness, now)?;

    if let Err(err) = ScopeStore::admit_claim(repo_root, &task.id, &lineage, now) {
        // a pause racing the claim rejects it: release the claim and undo the session start
        let _ = leases.release_lease(&task.id, Some(actor), None);
        dev_session::interrupt_session(repo_root, &task.id, &err.to_string());
        return Err(err);
    }

    Ok(())
}

fn task_from_cwd(cwd: &Path) -> Option<String> {
    let comps: Vec<_> = cwd
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    comps
        .windows(3)
        .find(|w| w[0] == ".vwl" && w[1] == "worktrees")
        .map(|w| w[2].clone())
}

pub fn finish(current_dir: &Path, task: Option<String>, allow_dirty: bool) -> Result<()> {
    let repo_root: PathBuf = GitInspector::main_checkout_root(current_dir)?;
    let id = task.or_else(|| task_from_cwd(current_dir)).ok_or_else(|| {
        VwlError::InvalidTask(
            "Run `vwl finish` inside the task worktree or pass --task <id>".to_string(),
        )
    })?;
    let ledger = LocalLedger::new(&repo_root)?;
    let task = ledger
        .get_tasks()?
        .into_iter()
        .find(|t| t.id == id)
        .ok_or_else(|| VwlError::InvalidTask(format!("Task '{id}' not found in ledger")))?;
    let wt = repo_root.join(".vwl").join("worktrees").join(&task.id);
    if !wt.exists() {
        return Err(VwlError::InvalidTask(format!(
            "No worktree for '{}'; run `vwl take` first",
            task.id
        )));
    }
    let actor = HandoffStore::new(&repo_root)
        .latest(&task.id)?
        .map(|cp| cp.node_id)
        .unwrap_or_else(|| "developer".to_string());
    let wu = crate::finalize_candidate(&repo_root, &task, &wt, &actor, None, allow_dirty)?;
    println!(
        "Submitted candidate {} for {} as {}. Next: a DIFFERENT Node runs `vwl validate`.",
        &wu.candidate[..wu.candidate.len().min(12)],
        task.id,
        actor
    );
    Ok(())
}

pub fn validate(
    repo_root: &Path,
    target: Option<String>,
    node: Option<String>,
    require_independence: &str,
) -> Result<Decision> {
    let node = resolve_node_alias(repo_root, node);
    let nodes = NodeRegistryStore::new(repo_root)
        .list_nodes()
        .unwrap_or_default();
    let validators: Vec<_> = nodes.iter().filter(|n| n.mode == Mode::Validator).collect();
    let actor = match node.as_deref() {
        Some(n) => nodes
            .iter()
            .find(|x| x.alias == n || x.node_id == n)
            .map(|x| x.alias.clone())
            .unwrap_or_else(|| n.to_string()),
        None if validators.len() == 1 => validators[0].alias.clone(),
        None => {
            return Err(VwlError::InvalidTask(
                "Several validator Nodes exist: pass --node <alias>".to_string(),
            ))
        }
    };
    let pending = undecided(repo_root)?;
    let pos = chain_positions(repo_root);
    let newest = |w: &WorkUnit| {
        pos.get(&w.candidate)
            .or_else(|| pos.get(&w.commit))
            .copied()
            .unwrap_or(0)
    };
    let wu = match target.as_deref() {
        // an explicit candidate sha (or prefix) selects exactly that candidate
        Some(t)
            if pending
                .iter()
                .any(|w| w.candidate.starts_with(t) || w.commit.starts_with(t)) =>
        {
            pending
                .into_iter()
                .find(|w| w.candidate.starts_with(t) || w.commit.starts_with(t))
        }
        // a task id selects the task's NEWEST pending candidate by ledger order, never sha order (#498)
        Some(t) => pending
            .into_iter()
            .filter(|w| w.task == t)
            .max_by_key(|w| newest(w)),
        None => pending.into_iter().next(),
    }
    .ok_or_else(|| VwlError::InvalidTask("Nothing is waiting for validation.".to_string()))?;

    // Independence: the Node that did the work cannot judge it.
    if let Some(cp) = HandoffStore::new(repo_root)
        .lineage(&wu.task)?
        .into_iter()
        .last()
    {
        if cp.node_id == actor {
            return Err(VwlError::InvalidTask(format!(
                "INDEPENDENCE_UNAVAILABLE: {actor} produced '{}'; validate with a different node (e.g. `vwl validate --node <another validator>`)",
                wu.task
            )));
        }
    }
    println!(
        "Validating {} @ {} as {actor} (real acceptance on a clean checkout)...",
        wu.task,
        &wu.candidate[..wu.candidate.len().min(12)]
    );
    let policy = vwl_core::IndependencePolicy::parse(require_independence)?;
    let validator_info = NodeRegistryStore::new(repo_root).node_host_info(&actor)?;
    let decision = crate::execute_bounded_verifier(
        repo_root,
        &wu,
        "validator",
        "all",
        false,
        policy,
        &validator_info,
        &[],
    )?;
    if decision.outcome == vwl_core::DecisionOutcome::Confirmed {
        crate::disk::auto_sweep(repo_root, "decision confirmed", Some(&wu.task));
    }
    Ok(decision)
}
