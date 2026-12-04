//! Developer session lifecycle for `vwl dev`: claim, lease and Execution lineage bound to the Node (not
//! the harness), and interruption on failure so the same Node on another harness, or another Node,
//! can pick the work up from the ledger (`vwl-core::handoff`).

use std::path::Path;
use vwl_core::error::{Result, VwlError};
use vwl_core::handoff::{
    ExecutionCheckpoint, HandoffStore, InterruptionClass, ResumeRequest,
    DEFAULT_DEVELOPER_PREDICATES,
};
use vwl_core::taxonomy::{Mode, NodeRegistryStore};
use vwl_core::{ClaimLeaseRequest, ClaimLeaseStore, SlotKind, Task};

/// Node alias used as the claim/lease actor (fall back to the raw id, then to `fallback`).
pub fn resolve_actor(repo_root: &Path, node: Option<&str>, fallback: &str) -> String {
    let registry = NodeRegistryStore::new(repo_root);
    let nodes = registry.list_nodes().unwrap_or_default();
    if let Some(wanted) = node {
        return nodes
            .iter()
            .find(|n| n.alias == wanted || n.node_id == wanted)
            .map(|n| n.alias.clone())
            .unwrap_or_else(|| wanted.to_string());
    }
    let mut devs = nodes.iter().filter(|n| n.mode == Mode::Developer);
    match (devs.next(), devs.next()) {
        (Some(only), None) => only.alias.clone(),
        _ => fallback.to_string(),
    }
}

/// Start (or resume) the Execution for `task` on `harness` as `actor` and return it.
pub fn begin_session(
    repo_root: &Path,
    task: &Task,
    actor: &str,
    harness: &str,
    now: u64,
) -> Result<ExecutionCheckpoint> {
    let store = HandoffStore::new(repo_root);
    let model = std::env::var("VWL_MODEL").ok();
    if let Some(prev) = store.latest(&task.id)? {
        let prev = if prev.interruption.is_none() {
            // Only the Node that owns the active lease may recover a dead session; nobody can steal it.
            if let Some(lease) = ClaimLeaseStore::new(repo_root).get_lease(&task.id)? {
                if !lease.released && lease.owner_node_id != actor {
                    return Err(VwlError::LedgerError(format!(
                        "CLAIM_CONFLICT: '{}' is actively held by '{}' at fence {}",
                        task.id, lease.owner_node_id, lease.fencing_token
                    )));
                }
            }
            // A previous `vwl dev` died without checkpointing: close it, then continue from it.
            store.interrupt(prev, InterruptionClass::ProcessCrashed)?
        } else {
            prev
        };
        let plan = store.resume(&ResumeRequest {
            work_unit_id: task.id.clone(),
            successor_node_id: actor.to_string(),
            harness: harness.to_string(),
            model,
            current_base_sha: task.base.clone(),
            ttl_secs: None,
            now,
        })?;
        println!(
            "[VWL Developer] Picked up {} from {}: execution {} (generation {}, fence {}); reused verified steps: [{}]",
            task.id,
            prev.execution_id,
            plan.execution_id,
            plan.generation,
            plan.fence,
            plan.reused_predicates.join(", ")
        );
        return store
            .latest(&task.id)?
            .ok_or_else(|| VwlError::LedgerError("resumed execution missing".to_string()));
    }
    let lease = ClaimLeaseStore::new(repo_root).acquire_lease(&ClaimLeaseRequest {
        slot_id: task.id.clone(),
        slot_kind: SlotKind::WorkUnit,
        owner_node_id: actor.to_string(),
        execution_id: Some(format!("{}-EX-1", task.id)),
        ttl_secs: None,
        now,
    })?;
    let cp = store.begin_execution(
        &task.id,
        actor,
        harness,
        model,
        &task.base,
        DEFAULT_DEVELOPER_PREDICATES,
        now,
    )?;
    println!(
        "[VWL Developer] Started {} as {} on {} (fence {})",
        cp.execution_id, actor, harness, lease.lease.fencing_token
    );
    Ok(cp)
}

/// The agent ended without a usable candidate: record why and release the lease for the next harness/node.
pub fn interrupt_session(repo_root: &Path, task_id: &str, reason: &str) {
    let store = HandoffStore::new(repo_root);
    if let Ok(Some(mut cp)) = store.latest(task_id) {
        if cp.interruption.is_none() {
            cp.context_notes.push(format!(
                "{} ended without a candidate: {}",
                cp.execution_id, reason
            ));
            let class = if reason.contains("BUDGET_SECS") {
                InterruptionClass::PolicyBudgetExhausted
            } else {
                InterruptionClass::HarnessExited
            };
            let _ = store.interrupt(cp, class);
        }
    }
}

/// Markdown section appended to TASK.md when earlier executions exist (unverified context only).
pub fn handoff_context_markdown(repo_root: &Path, task_id: &str) -> Option<String> {
    let lineage = HandoffStore::new(repo_root).lineage(task_id).ok()?;
    if lineage.len() < 2 {
        return None;
    }
    let current = lineage.last()?;
    let prev = &lineage[lineage.len() - 2];
    let mut md = String::from("\n## Handoff Context (unverified)\n");
    md.push_str(&format!(
        "You continue {} (generation {}), taking over from {} ({} on {}, interrupted: {}).\n",
        current.execution_id,
        current.generation,
        prev.execution_id,
        prev.node_id,
        prev.harness,
        prev.interruption
            .map(|i| i.as_str().to_string())
            .unwrap_or_else(|| "none".to_string())
    ));
    let reused: Vec<&str> = current
        .predicates
        .iter()
        .filter(|p| p.reused_from.is_some())
        .map(|p| p.name.as_str())
        .collect();
    if !reused.is_empty() {
        md.push_str(&format!(
            "Receipt-backed steps already verified (reusable): {}\n",
            reused.join(", ")
        ));
    }
    for n in &current.context_notes {
        md.push_str(&format!("- note from predecessor: {n}\n"));
    }
    md.push_str("Predecessor notes are context only; verify before relying on them.\n");
    Some(md)
}
