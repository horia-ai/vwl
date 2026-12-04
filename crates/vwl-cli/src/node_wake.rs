//! M0-CLI-002: CLI wiring for Node autonomy (`vwl-core::node_autonomy`) and wake sources
//! (`vwl-core::wake`).
//!
//! (1) `vwl node autonomy status|on|off [--node <alias>]`, `vwl node pause --drain|--now [--node]`,
//!     `vwl node resume [--node]`, `vwl node capacity [--node]`; an *autonomous* take by a Node that
//!     is not `ACTIVE_AUTONOMOUS` (or is `PAUSED_*`) is refused with a plain-language reason; a
//!     *manual* take is unaffected.
//! (2) `vwl wake record --source schedule|ci|alert|custom|poll [--delivery-id ID] [--payload-file F]`
//!     (only a payload digest is stored), `vwl wake pending`, `vwl wake reconcile <wake_id>`;
//!     duplicates and VWL-projection self-events are reported as such, never a new pending wake.

use std::path::{Path, PathBuf};
use vwl_core::error::{Result, VwlError};
use vwl_core::node_autonomy::{
    may_claim_autonomously, AutonomyDenied, AutonomyStore, CapacityLedger, CapacityPolicy,
    NodeOpState, Occupancy, PauseMode, Reservation,
};
use vwl_core::wake::{WakeEvent, WakeOutcome, WakeSource, WakeStore};

/// Stable machine token for a `NodeOpState`, printed by every autonomy command.
pub fn op_state_label(state: NodeOpState) -> &'static str {
    match state {
        NodeOpState::ManualOnly => "MANUAL_ONLY",
        NodeOpState::ActiveAutonomous => "ACTIVE_AUTONOMOUS",
        NodeOpState::PausedDrain => "PAUSED_DRAIN",
        NodeOpState::PausedNow => "PAUSED_NOW",
    }
}

fn occupancy_label(occupancy: Occupancy) -> &'static str {
    match occupancy {
        Occupancy::Idle => "IDLE",
        Occupancy::Claimed => "CLAIMED",
        Occupancy::Working => "WORKING",
    }
}

/// Resolve which Node an autonomy command targets: explicit `--node`, else the active/only Node,
/// else a local default alias. Autonomy is keyed by alias; registration is not required.
pub fn resolve_autonomy_alias(repo_root: &Path, explicit: Option<String>) -> String {
    if let Some(e) = explicit {
        let trimmed = e.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    crate::loop_cmds::resolve_node_alias(repo_root, None)
        .filter(|a| !a.trim().is_empty())
        .unwrap_or_else(|| "local".to_string())
}

// ---------------------------------------------------------------------------
// (1) Node autonomy
// ---------------------------------------------------------------------------

pub fn autonomy_status(repo_root: &Path, node: Option<String>) -> Result<()> {
    let alias = resolve_autonomy_alias(repo_root, node);
    let state = AutonomyStore::new(repo_root).state(&alias)?;
    print_state(
        &alias,
        &state.op_state,
        state.autonomy_enabled,
        state.occupancy,
    );
    Ok(())
}

fn print_state(alias: &str, op: &NodeOpState, autonomy_enabled: bool, occupancy: Occupancy) {
    println!("Node: {alias}");
    println!("State: {}", op_state_label(*op));
    println!("Autonomy enabled: {autonomy_enabled}");
    println!("Occupancy: {}", occupancy_label(occupancy));
    match op {
        NodeOpState::ManualOnly => println!(
            "MANUAL_ONLY: only authorized manual requests are accepted; autonomous takes are refused"
        ),
        NodeOpState::ActiveAutonomous => println!(
            "ACTIVE_AUTONOMOUS: node may claim new work autonomously when a matching active scope admits it"
        ),
        NodeOpState::PausedDrain => println!(
            "PAUSED_DRAIN: no new claims; current work may continue to completion; run `vwl node resume`"
        ),
        NodeOpState::PausedNow => println!(
            "PAUSED_NOW: no new claims and current work should stop; run `vwl node resume`"
        ),
    }
}

pub fn autonomy_on(repo_root: &Path, node: Option<String>) -> Result<()> {
    let alias = resolve_autonomy_alias(repo_root, node);
    let store = AutonomyStore::new(repo_root);
    let state = store.set_autonomy(&alias, true)?;
    println!("Node {alias} autonomy on");
    print_state(
        &alias,
        &state.op_state,
        state.autonomy_enabled,
        state.occupancy,
    );
    Ok(())
}

pub fn autonomy_off(repo_root: &Path, node: Option<String>) -> Result<()> {
    let alias = resolve_autonomy_alias(repo_root, node);
    let store = AutonomyStore::new(repo_root);
    let state = store.set_autonomy(&alias, false)?;
    println!("Node {alias} autonomy off");
    print_state(
        &alias,
        &state.op_state,
        state.autonomy_enabled,
        state.occupancy,
    );
    Ok(())
}

pub fn node_pause(repo_root: &Path, node: Option<String>, mode: PauseMode) -> Result<()> {
    let alias = resolve_autonomy_alias(repo_root, node);
    let store = AutonomyStore::new(repo_root);
    let state = store.pause(&alias, mode)?;
    let label = op_state_label(state.op_state);
    println!("Node {alias} paused");
    println!("State: {label}");
    match mode {
        PauseMode::Drain => println!(
            "PAUSED_DRAIN: no new claims; current work may continue to completion; run `vwl node resume`"
        ),
        PauseMode::Now => {
            println!("PAUSED_NOW: no new claims and current work should stop; run `vwl node resume`")
        }
    }
    Ok(())
}

pub fn node_resume(repo_root: &Path, node: Option<String>) -> Result<()> {
    let alias = resolve_autonomy_alias(repo_root, node);
    let store = AutonomyStore::new(repo_root);
    let state = store.resume(&alias)?;
    println!("Node {alias} resumed");
    print_state(
        &alias,
        &state.op_state,
        state.autonomy_enabled,
        state.occupancy,
    );
    Ok(())
}

pub fn node_capacity(repo_root: &Path, node: Option<String>) -> Result<()> {
    let filter_by_node = node.is_some();
    let alias = resolve_autonomy_alias(repo_root, node);
    let store = AutonomyStore::new(repo_root);
    let state = store.state(&alias)?;
    let policy = CapacityPolicy::load(repo_root)?;
    let ledger = CapacityLedger::new(repo_root);
    let all = ledger.list_reservations()?;

    let matching: Vec<&Reservation> = if filter_by_node {
        all.iter().filter(|r| r.alias == alias).collect()
    } else {
        all.iter().collect()
    };
    let node_active = all.iter().filter(|r| r.alias == alias).count();
    let host_id = this_host_id(repo_root, &alias);
    let host_active = all.iter().filter(|r| r.host_id == host_id).count();

    println!("Node: {alias}");
    println!("State: {}", op_state_label(state.op_state));
    println!("Occupancy: {}", occupancy_label(state.occupancy));
    println!(
        "max_concurrent_per_node: {}",
        policy.max_concurrent_per_node
    );
    println!(
        "max_concurrent_per_host: {}",
        policy.max_concurrent_per_host
    );
    println!(
        "active_reservations_node: {node_active} (max {})",
        policy.max_concurrent_per_node
    );
    println!(
        "active_reservations_host: {host_active} (max {})",
        policy.max_concurrent_per_host
    );
    println!("active_reservations_total: {}", all.len());
    if !policy.role_capacity.is_empty() {
        println!("role_capacity:");
        for (role, max) in &policy.role_capacity {
            println!("  {role}: {max}");
        }
    }
    println!("reservations_shown: {}", matching.len());
    for r in matching {
        println!(
            "  reservation {} node={} host={} role={}",
            r.slot_id, r.alias, r.host_id, r.role
        );
    }
    println!(
        "capacity_available_node: {}",
        policy.max_concurrent_per_node.saturating_sub(node_active)
    );
    Ok(())
}

/// Best-effort host identity for capacity accounting: a registered Node's host, else this machine.
fn this_host_id(repo_root: &Path, alias: &str) -> String {
    let registry = vwl_core::taxonomy::NodeRegistryStore::new(repo_root);
    if let Ok(nodes) = registry.list_nodes() {
        if let Some(node) = nodes
            .iter()
            .find(|n| n.alias == alias || n.node_id == alias)
        {
            if let Some(host) = &node.host_id {
                if !host.trim().is_empty() {
                    return host.clone();
                }
            }
        }
    }
    vwl_core::host_provenance::HostProvenance::detect().host_id
}

// ---------------------------------------------------------------------------
// (1b) Autonomous take
// ---------------------------------------------------------------------------

/// Gate an *autonomous* take. A node that is not `ACTIVE_AUTONOMOUS` (or is `PAUSED_*`) is refused
/// with a plain-language reason. `has_matching_active_scope` reports whether a matching active
/// scope admits the work. Manual takes do not call this.
pub fn check_autonomous_take(
    repo_root: &Path,
    alias: &str,
    has_matching_active_scope: bool,
) -> Result<()> {
    let state = AutonomyStore::new(repo_root).state(alias)?.op_state;
    may_claim_autonomously(state, has_matching_active_scope).map_err(|denied| {
        let label = op_state_label(state);
        let plain = match denied {
            AutonomyDenied::ManualOnly => format!(
                "node '{alias}' is MANUAL_ONLY (not ACTIVE_AUTONOMOUS): it accepts only authorized manual requests. \
                 Run `vwl node autonomy on --node {alias}` to enable autonomous operation, or take manually without `--autonomous`."
            ),
            AutonomyDenied::Paused => format!(
                "node '{alias}' is {label} (paused): it will not accept new claims. \
                 Run `vwl node resume --node {alias}` to resume before an autonomous take."
            ),
            AutonomyDenied::NoActiveDemand => format!(
                "node '{alias}' is ACTIVE_AUTONOMOUS but no matching active scope admits this work: \
                 autonomy alone never discovers work without a matching active scope."
            ),
        };
        VwlError::InvalidTask(format!("AUTONOMOUS_TAKE_REFUSED: {plain}"))
    })
}

// ---------------------------------------------------------------------------
// (2) Wake sources
// ---------------------------------------------------------------------------

/// CLI wake sources. `alert` maps to `WakeSource::Monitoring` (an alerting source); the CLI exposes
/// a small authenticated subset of `vwl-core::wake::WakeSource`.
pub fn parse_wake_source(raw: &str) -> Result<WakeSource> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "schedule" => Ok(WakeSource::Schedule),
        "ci" => Ok(WakeSource::Ci),
        "alert" | "alerts" | "monitoring" => Ok(WakeSource::Monitoring),
        "custom" => Ok(WakeSource::Custom),
        "poll" => Ok(WakeSource::Poll),
        other => Err(VwlError::InvalidTask(format!(
            "Invalid wake source '{other}'. Expected: schedule | ci | alert | custom | poll"
        ))),
    }
}

/// Actor names that identify VWL itself emitting a projection. Events originating from these actors
/// (or carrying a VWL projection marker in their payload) are VWL-projection self-events.
pub const BUILTIN_PROJECTION_ACTORS: &[&str] = &[
    "vwl",
    "vwl-bot",
    "vwl-projection",
    "VWL",
    "VWL_PROJECTION",
    "vwl projection",
    "vwl:projection",
    "node:vwl",
];

/// Substrings that mark a payload as a VWL-emitted projection (mirrors `vwl-core`'s `<!-- vwl-` marker).
const VWL_PROJECTION_MARKERS: &[&str] = &["<!-- vwl-projection", "<!-- vwl-", "vwl-projection"];

pub struct WakeRecordArgs {
    pub source: WakeSource,
    pub source_id: String,
    pub delivery_id: Option<String>,
    pub subject: Option<String>,
    pub payload_file: Option<PathBuf>,
    pub origin_actor: Option<String>,
    pub projection_actors: Vec<String>,
    pub authenticated: bool,
}

/// Compute `sha256:<hex>` of the payload (empty payload -> digest of empty bytes). Only the digest is
/// stored; raw payload bytes are discarded.
pub fn payload_digest(payload: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(payload))
}

// ---------------------------------------------------------------------------
// SHA-256 (FIPS 180-4), implemented locally so no extra dependency is needed.
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_hex(data: &[u8]) -> String {
    let digest = sha256(data);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn wake_record(repo_root: &Path, args: WakeRecordArgs) -> Result<WakeOutcome> {
    let payload = match &args.payload_file {
        Some(path) => std::fs::read(path)?,
        None => Vec::new(),
    };
    let payload_digest = payload_digest(&payload);

    // Build the projection-actor set: built-ins + caller-provided + this repo's own registered Nodes.
    let mut projection_actors: Vec<String> = BUILTIN_PROJECTION_ACTORS
        .iter()
        .map(|s| s.to_string())
        .collect();
    projection_actors.extend(args.projection_actors.iter().cloned());
    projection_actors.extend(registered_projection_actors(repo_root));
    for actor in projection_actors.iter_mut() {
        *actor = actor.trim().to_string();
    }
    projection_actors.retain(|a| !a.is_empty());
    projection_actors.sort();
    projection_actors.dedup();

    // origin actor: explicit, or inferred when the payload is itself a VWL projection emission.
    let payload_is_vwl_projection = {
        let text = String::from_utf8_lossy(&payload);
        VWL_PROJECTION_MARKERS
            .iter()
            .any(|marker| text.contains(marker))
    };
    let explicit_origin = args.origin_actor.clone().filter(|a| !a.trim().is_empty());
    // A VWL-emitted projection payload is always a self-event, regardless of any stated author.
    let origin_actor = if payload_is_vwl_projection {
        Some("vwl-projection".to_string())
    } else {
        explicit_origin
    };

    let event = WakeEvent {
        source: args.source,
        source_id: args.source_id,
        delivery_id: args.delivery_id.filter(|d| !d.trim().is_empty()),
        subject: args.subject.filter(|s| !s.trim().is_empty()),
        payload_digest,
        authenticated: args.authenticated,
        received_at: crate::get_now_secs(),
        origin_actor,
    };

    let outcome = WakeStore::record(repo_root, &event, &projection_actors)?;
    Ok(outcome)
}

fn registered_projection_actors(repo_root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let registry = vwl_core::taxonomy::NodeRegistryStore::new(repo_root);
    if let Ok(nodes) = registry.list_nodes() {
        for n in nodes {
            out.push(n.alias.clone());
            out.push(n.node_id.clone());
            out.push(format!("node:{}", n.alias));
            out.push(format!("node:{}", n.node_id));
        }
    }
    if let Ok(active) = std::fs::read_to_string(repo_root.join(".vwl").join("active_node")) {
        let a = active.trim();
        if !a.is_empty() {
            out.push(a.to_string());
        }
    }
    out
}

pub fn wake_outcome_label(outcome: &WakeOutcome) -> String {
    match outcome {
        WakeOutcome::Accepted { wake_id } => format!("ACCEPTED wake_id={wake_id}"),
        WakeOutcome::Duplicate { of } => format!("DUPLICATE of={of}"),
        WakeOutcome::SuppressedSelfProjection => "SUPPRESSED_SELF_PROJECTION".to_string(),
        WakeOutcome::RejectedUnauthenticated => "REJECTED_UNAUTHENTICATED".to_string(),
    }
}

pub fn wake_pending(repo_root: &Path, json: bool) -> Result<()> {
    let pending = WakeStore::pending(repo_root)?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&pending)
                .map_err(|e| VwlError::SerializationError(e.to_string()))?
        );
    } else {
        println!("Pending wakes: {}", pending.len());
        for w in &pending {
            println!(
                "  {} source={} delivery_id={} subject={} payload_digest={}",
                w.wake_id,
                w.source,
                w.delivery_id.as_deref().unwrap_or("-"),
                w.subject.as_deref().unwrap_or("-"),
                w.payload_digest
            );
        }
    }
    Ok(())
}

pub fn wake_reconcile(repo_root: &Path, wake_id: &str) -> Result<()> {
    let wake_id = wake_id.trim();
    if wake_id.is_empty() {
        return Err(VwlError::InvalidTask("wake_id cannot be empty".to_string()));
    }
    WakeStore::mark_reconciled(repo_root, wake_id)?;
    println!("reconciled {wake_id}");
    println!("Reconciling again is a no-op; `vwl wake pending` no longer lists it.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vectors() {
        // empty string
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        // "abc"
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 56-byte message (padding boundary)
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // payload digest format
        assert!(payload_digest(b"x").starts_with("sha256:"));
        assert_eq!(payload_digest(b"x").len(), "sha256:".len() + 64);
    }
}
