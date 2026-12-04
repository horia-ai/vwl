//! M0-CLI-002 acceptance: CLI wiring for Node autonomy (vwl-core::node_autonomy) and
//! wake sources (vwl-core::wake).
//!
//! (1) `vwl node autonomy status|on|off [--node <alias>]`, `vwl node pause --drain|--now [--node]`,
//!     `vwl node resume`, `vwl node capacity [--node]`; an autonomous take by a Node that is not
//!     ACTIVE_AUTONOMOUS (or PAUSED_*) is refused with a plain-language reason; a manual take is
//!     unaffected.
//! (2) `vwl wake record --source schedule|ci|alert|custom|poll [--delivery-id ID] [--payload-file F]`
//!     (stores only a payload digest), `vwl wake pending`, `vwl wake reconcile <wake_id>`;
//!     duplicates and VWL-projection self-events are reported as such, never a new pending wake.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::{tempdir, TempDir};

fn git_ok(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}{}",
        args,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn vwl(repo: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(args)
        .current_dir(repo)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env_remove("VWL_NODE")
        .output()
        .unwrap()
}

/// Like `vwl`, but as the session Node `node` (the `VWL_NODE` env var), not the ambient one.
fn vwl_as(repo: &Path, node: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(args)
        .current_dir(repo)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env("VWL_NODE", node)
        .output()
        .unwrap()
}

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn assert_ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "expected success, got {}: {}",
        output.status,
        combined(output)
    );
    combined(output)
}

fn setup_repo() -> TempDir {
    let temp = tempdir().unwrap();
    let root = temp.path();
    git_ok(root, &["init", "-b", "main"]);
    git_ok(root, &["config", "user.email", "auto@vwl.local"]);
    git_ok(root, &["config", "user.name", "VWL Auto"]);
    fs::write(root.join("README.md"), "# M0-CLI-002\n").unwrap();
    git_ok(root, &["add", "."]);
    git_ok(root, &["commit", "-m", "init"]);
    assert_ok(&vwl(root, &["init", "--no-hooks", "--org", "horia-ai"]));
    temp
}

fn admit_task(repo: &Path, id: &str) {
    assert_ok(&vwl(
        repo,
        &[
            "spec",
            "new",
            "--id",
            id,
            "--objective",
            "M0-CLI-002 acceptance task",
            "-a",
            "true",
            "--non-interactive",
        ],
    ));
}

// ---------------------------------------------------------------------------
// (1) Node autonomy
// ---------------------------------------------------------------------------

#[test]
fn autonomy_on_off_status_roundtrip() {
    let repo = setup_repo();
    let root = repo.path();

    // Fresh node defaults to MANUAL_ONLY.
    let out = assert_ok(&vwl(
        root,
        &["node", "autonomy", "status", "--node", "N101"],
    ));
    assert!(out.contains("MANUAL_ONLY"), "status output: {out}");
    assert!(!out.contains("ACTIVE_AUTONOMOUS"), "status output: {out}");

    // `autonomy on` -> ACTIVE_AUTONOMOUS.
    let out = assert_ok(&vwl(root, &["node", "autonomy", "on", "--node", "N101"]));
    assert!(out.contains("ACTIVE_AUTONOMOUS"), "on output: {out}");

    let out = assert_ok(&vwl(
        root,
        &["node", "autonomy", "status", "--node", "N101"],
    ));
    assert!(out.contains("ACTIVE_AUTONOMOUS"), "status output: {out}");
    assert!(!out.contains("MANUAL_ONLY"), "status output: {out}");

    // `autonomy off` -> MANUAL_ONLY.
    let out = assert_ok(&vwl(root, &["node", "autonomy", "off", "--node", "N101"]));
    assert!(out.contains("MANUAL_ONLY"), "off output: {out}");
    assert!(!out.contains("ACTIVE_AUTONOMOUS"), "off output: {out}");

    let out = assert_ok(&vwl(
        root,
        &["node", "autonomy", "status", "--node", "N101"],
    ));
    assert!(out.contains("MANUAL_ONLY"), "status output: {out}");
}

#[test]
fn autonomy_applies_per_node_alias() {
    let repo = setup_repo();
    let root = repo.path();

    assert_ok(&vwl(root, &["node", "autonomy", "on", "--node", "N101"]));

    let other = assert_ok(&vwl(
        root,
        &["node", "autonomy", "status", "--node", "N201"],
    ));
    assert!(other.contains("MANUAL_ONLY"), "other node: {other}");

    let mine = assert_ok(&vwl(
        root,
        &["node", "autonomy", "status", "--node", "N101"],
    ));
    assert!(mine.contains("ACTIVE_AUTONOMOUS"), "own node: {mine}");
}

#[test]
fn pause_drain_vs_now_and_resume() {
    let repo = setup_repo();
    let root = repo.path();

    assert_ok(&vwl(root, &["node", "autonomy", "on", "--node", "N101"]));

    // pause --drain -> PAUSED_DRAIN
    let out = assert_ok(&vwl(root, &["node", "pause", "--drain", "--node", "N101"]));
    assert!(out.contains("PAUSED_DRAIN"), "pause drain: {out}");
    let out = assert_ok(&vwl(
        root,
        &["node", "autonomy", "status", "--node", "N101"],
    ));
    assert!(out.contains("PAUSED_DRAIN"), "status after drain: {out}");

    // resume -> back to ACTIVE_AUTONOMOUS (autonomy still enabled)
    let out = assert_ok(&vwl(root, &["node", "resume", "--node", "N101"]));
    assert!(out.contains("ACTIVE_AUTONOMOUS"), "resume: {out}");

    // pause --now -> PAUSED_NOW
    let out = assert_ok(&vwl(root, &["node", "pause", "--now", "--node", "N101"]));
    assert!(out.contains("PAUSED_NOW"), "pause now: {out}");
    let out = assert_ok(&vwl(
        root,
        &["node", "autonomy", "status", "--node", "N101"],
    ));
    assert!(out.contains("PAUSED_NOW"), "status after now: {out}");

    // resume after --now -> ACTIVE_AUTONOMOUS
    let out = assert_ok(&vwl(root, &["node", "resume", "--node", "N101"]));
    assert!(out.contains("ACTIVE_AUTONOMOUS"), "resume after now: {out}");

    // `vwl node resume` (no --node) works too.
    assert_ok(&vwl(root, &["node", "pause", "--drain", "--node", "N101"]));
    let out = assert_ok(&vwl_as(root, "N101", &["node", "resume"]));
    assert!(out.contains("ACTIVE_AUTONOMOUS"), "resume no node: {out}");
}

#[test]
fn pause_drain_and_now_are_distinct() {
    let repo = setup_repo();
    let root = repo.path();

    assert_ok(&vwl(root, &["node", "autonomy", "on", "--node", "N101"]));

    let drain = assert_ok(&vwl(root, &["node", "pause", "--drain", "--node", "N101"]));
    assert!(drain.contains("PAUSED_DRAIN"), "{drain}");
    assert!(!drain.contains("PAUSED_NOW"), "{drain}");

    assert_ok(&vwl(root, &["node", "resume", "--node", "N101"]));

    let now = assert_ok(&vwl(root, &["node", "pause", "--now", "--node", "N101"]));
    assert!(now.contains("PAUSED_NOW"), "{now}");
    assert!(!now.contains("PAUSED_DRAIN"), "{now}");
}

#[test]
fn capacity_reports_policy_and_node_occupancy() {
    let repo = setup_repo();
    let root = repo.path();

    let out = assert_ok(&vwl(root, &["node", "capacity", "--node", "N101"]));
    let lower = out.to_lowercase();
    // CapacityPolicy::default: max_concurrent_per_node=1, max_concurrent_per_host=2.
    assert!(
        lower.contains("max_concurrent_per_node") || lower.contains("max concurrent per node"),
        "capacity output: {out}"
    );
    assert!(
        lower.contains("max_concurrent_per_host") || lower.contains("max concurrent per host"),
        "capacity output: {out}"
    );
    assert!(lower.contains("1"), "capacity output: {out}");
    assert!(lower.contains("idle"), "capacity output: {out}");

    // Works without --node too.
    assert_ok(&vwl(root, &["node", "capacity"]));
}

// ---------------------------------------------------------------------------
// (1b) Autonomous take refusal
// ---------------------------------------------------------------------------

#[test]
fn autonomous_take_refused_unless_active_autonomous_manual_take_unaffected() {
    let repo = setup_repo();
    let root = repo.path();
    admit_task(root, "M0CLI002-T1");

    // --- MANUAL_ONLY node: autonomous take refused with plain-language reason...
    let refused = vwl(
        root,
        &[
            "take",
            "--task",
            "M0CLI002-T1",
            "--node",
            "N101",
            "--autonomous",
        ],
    );
    assert!(!refused.status.success(), "autonomous take must be refused");
    let msg = combined(&refused).to_lowercase();
    assert!(
        msg.contains("autonomous") && (msg.contains("manual") || msg.contains("not active")),
        "plain-language refusal expected: {msg}"
    );

    // ...but a manual take on the same MANUAL_ONLY node is unaffected.
    let manual = vwl(root, &["take", "--task", "M0CLI002-T1", "--node", "N101"]);
    assert_ok(&manual);

    // fresh task for next rounds
    admit_task(root, "M0CLI002-T2");

    // --- PAUSED_DRAIN node: autonomous take refused.
    assert_ok(&vwl(root, &["node", "autonomy", "on", "--node", "N102"]));
    assert_ok(&vwl(root, &["node", "pause", "--drain", "--node", "N102"]));
    let refused = vwl(
        root,
        &[
            "take",
            "--task",
            "M0CLI002-T2",
            "--node",
            "N102",
            "--autonomous",
        ],
    );
    assert!(
        !refused.status.success(),
        "autonomous take while PAUSED_DRAIN must be refused"
    );
    let msg = combined(&refused).to_lowercase();
    assert!(
        msg.contains("paus") || msg.contains("not active") || msg.contains("autonomous"),
        "plain-language refusal expected: {msg}"
    );

    // --- PAUSED_NOW node: autonomous take refused.
    assert_ok(&vwl(root, &["node", "pause", "--now", "--node", "N102"]));
    let refused = vwl(
        root,
        &[
            "take",
            "--task",
            "M0CLI002-T2",
            "--node",
            "N102",
            "--autonomous",
        ],
    );
    assert!(
        !refused.status.success(),
        "autonomous take while PAUSED_NOW must be refused"
    );

    // ...and manual take is still unaffected by pause state.
    let manual = vwl(root, &["take", "--task", "M0CLI002-T2", "--node", "N102"]);
    assert_ok(&manual);
}

#[test]
fn autonomous_take_allowed_when_active_autonomous() {
    let repo = setup_repo();
    let root = repo.path();
    admit_task(root, "M0CLI002-T3");

    // Autonomy alone never discovers work: a matching active factory scope must admit it too.
    assert_ok(&vwl(root, &["factory", "start", "project"]));
    assert_ok(&vwl(root, &["node", "autonomy", "on", "--node", "N101"]));
    let out = vwl(
        root,
        &[
            "take",
            "--task",
            "M0CLI002-T3",
            "--node",
            "N101",
            "--autonomous",
        ],
    );
    assert_ok(&out);
}

// ---------------------------------------------------------------------------
// (2) Wake sources
// ---------------------------------------------------------------------------

fn wake_pending_json(repo: &Path) -> Vec<serde_json::Value> {
    let out = assert_ok(&vwl(repo, &["wake", "pending", "--json"]));
    serde_json::from_str(&out).unwrap_or_else(|e| panic!("pending not JSON: {e}: {out}"))
}

fn record(repo: &Path, args: &[&str]) -> Output {
    let mut full = vec!["wake", "record"];
    full.extend_from_slice(args);
    vwl(repo, &full)
}

#[test]
fn wake_record_dedupe_by_delivery_id() {
    let repo = setup_repo();
    let root = repo.path();

    let payload = root.join("payload.json");
    fs::write(&payload, r#"{"hello":"world"}"#).unwrap();
    let payload_str = payload.to_str().unwrap();

    let first = assert_ok(&record(
        root,
        &[
            "--source",
            "schedule",
            "--delivery-id",
            "deliv-42",
            "--payload-file",
            payload_str,
        ],
    ));
    assert!(
        first.to_lowercase().contains("wake"),
        "record output: {first}"
    );

    let pending = wake_pending_json(root);
    assert_eq!(pending.len(), 1, "one pending wake: {pending:?}");
    let wake_id = pending[0]["wake_id"].as_str().unwrap().to_string();
    assert!(wake_id.starts_with("WAKE-"), "wake id: {wake_id}");
    assert_eq!(pending[0]["delivery_id"].as_str(), Some("deliv-42"));

    // Same delivery id again -> reported as duplicate, never a new pending wake.
    let second = assert_ok(&record(
        root,
        &[
            "--source",
            "schedule",
            "--delivery-id",
            "deliv-42",
            "--payload-file",
            payload_str,
        ],
    ));
    let lower = second.to_lowercase();
    assert!(
        lower.contains("duplicate") || lower.contains("dup"),
        "duplicate must be reported as such: {second}"
    );
    assert_eq!(wake_pending_json(root).len(), 1, "no new pending wake");
    assert_eq!(
        wake_pending_json(root)[0]["wake_id"].as_str().unwrap(),
        wake_id,
        "same wake id"
    );
}

#[test]
fn wake_record_stores_only_payload_digest() {
    let repo = setup_repo();
    let root = repo.path();

    let secret_payload = "SUPER-SECRET-PAYLOAD-CONTENTS-918273";
    let payload = root.join("secret.txt");
    fs::write(&payload, secret_payload).unwrap();

    assert_ok(&record(
        root,
        &[
            "--source",
            "ci",
            "--payload-file",
            payload.to_str().unwrap(),
        ],
    ));

    // raw payload must not be persisted anywhere in the wake store
    let wake_dir = root.join(".vwl").join("wake");
    let mut found_digest = false;
    for entry in walk(&wake_dir) {
        let text = fs::read_to_string(&entry).unwrap_or_default();
        assert!(
            !text.contains(secret_payload),
            "raw payload persisted in {}: {text}",
            entry.display()
        );
        if text.contains("payload_digest") {
            found_digest = true;
        }
    }
    assert!(found_digest, "payload digest must be stored");

    let pending = wake_pending_json(root);
    assert_eq!(pending.len(), 1);
    let digest = pending[0]["payload_digest"].as_str().unwrap();
    assert!(!digest.contains(secret_payload));
    assert!(digest.len() >= 32, "digest: {digest}");
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if !dir.exists() {
        return out;
    }
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[test]
fn wake_self_projection_suppressed_never_pending() {
    let repo = setup_repo();
    let root = repo.path();

    // VWL-projection self-event: payload carries a VWL projection marker.
    let payload = root.join("projection.md");
    fs::write(&payload, "<!-- vwl-projection -->\nStatus: IMPLEMENTING\n").unwrap();

    let out = assert_ok(&record(
        root,
        &[
            "--source",
            "custom",
            "--delivery-id",
            "self-proj-1",
            "--payload-file",
            payload.to_str().unwrap(),
        ],
    ));
    let lower = out.to_lowercase();
    assert!(
        lower.contains("suppressed") || lower.contains("self"),
        "self-projection must be reported as such: {out}"
    );
    assert!(
        wake_pending_json(root).is_empty(),
        "no pending wake created"
    );

    // ...and a second identical self-event is still suppressed, not a duplicate/pending.
    let out2 = assert_ok(&record(
        root,
        &[
            "--source",
            "custom",
            "--delivery-id",
            "self-proj-1",
            "--payload-file",
            payload.to_str().unwrap(),
        ],
    ));
    assert!(
        out2.to_lowercase().contains("suppressed") || out2.to_lowercase().contains("self"),
        "{out2}"
    );
    assert!(wake_pending_json(root).is_empty());
}

#[test]
fn wake_pending_and_reconcile_idempotent() {
    let repo = setup_repo();
    let root = repo.path();

    assert_ok(&record(
        root,
        &["--source", "schedule", "--delivery-id", "sched-1"],
    ));
    assert_ok(&record(
        root,
        &["--source", "poll", "--delivery-id", "poll-1"],
    ));

    let pending = wake_pending_json(root);
    assert_eq!(pending.len(), 2, "two pending wakes: {pending:?}");

    let wake_id = pending[0]["wake_id"].as_str().unwrap().to_string();

    // reconcile removes from pending...
    let out = assert_ok(&vwl(root, &["wake", "reconcile", &wake_id]));
    assert!(out.to_lowercase().contains("reconciled"), "{out}");
    let after = wake_pending_json(root);
    assert_eq!(after.len(), 1, "one pending left: {after:?}");
    assert!(!after
        .iter()
        .any(|w| w["wake_id"].as_str() == Some(wake_id.as_str())));

    // ...and reconciling again is idempotent (success, still not pending).
    let out = assert_ok(&vwl(root, &["wake", "reconcile", &wake_id]));
    assert!(out.to_lowercase().contains("reconciled"), "{out}");
    let after2 = wake_pending_json(root);
    assert_eq!(after2.len(), 1);
    assert!(!after2
        .iter()
        .any(|w| w["wake_id"].as_str() == Some(wake_id.as_str())));

    // `wake pending` on empty store is fine.
    let other = pending[1]["wake_id"].as_str().unwrap().to_string();
    assert_ok(&vwl(root, &["wake", "reconcile", &other]));
    assert!(wake_pending_json(root).is_empty());
    assert_ok(&vwl(root, &["wake", "pending"]));
}

#[test]
fn wake_record_supports_all_cli_sources() {
    let repo = setup_repo();
    let root = repo.path();

    for (i, source) in ["schedule", "ci", "alert", "custom", "poll"]
        .iter()
        .enumerate()
    {
        let out = assert_ok(&record(
            root,
            &["--source", source, "--delivery-id", &format!("src-{i}")],
        ));
        assert!(out.to_lowercase().contains("wake"), "{source}: {out}");
    }

    assert_eq!(wake_pending_json(root).len(), 5, "all sources recorded");
}

#[test]
fn wake_reconcile_unknown_wake_is_idempotent() {
    let repo = setup_repo();
    let root = repo.path();
    // Unknown wake id: must not create pending wakes; reported safely.
    let out = vwl(root, &["wake", "reconcile", "WAKE-does-not-exist"]);
    // Either a clean no-op success or a plain-language error is acceptable; never a new pending wake.
    let _ = combined(&out);
    assert!(wake_pending_json(root).is_empty());
}
