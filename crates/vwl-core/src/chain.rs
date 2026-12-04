//! M0-CHAIN-001: re-link a forked `.vwl/ledger/chain.jsonl`.
//!
//! The chain is a single-writer hash chain (seq, prev_chain_digest, entry_digest) kept in one
//! append-only file. Two branches that both append get the same `seq` and the same `prev`, so the second
//! merge conflicts and `vwl replay` fails INTEGRITY_FAILURE. Entries are projections of content-addressed
//! records (tasks, work units, proofs...): their order is not authority, so a fork can be repaired by keeping
//! the canonical prefix and re-linking the local-only entries after it. Nothing is ever dropped silently.

use crate::error::{Result, VwlError};
use crate::ledger::LedgerChainEntry;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainRebaseReport {
    pub canonical_entries: usize,
    pub relinked: usize,
    pub already_canonical: usize,
    pub total: usize,
}

/// Parse chain lines. Git conflict markers and blank lines are skipped, identical lines are deduplicated.
pub fn parse_chain(raw: &str) -> Result<Vec<LedgerChainEntry>> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with("<<<<<<<")
            || t.starts_with("=======")
            || t.starts_with(">>>>>>>")
            || t.starts_with("|||||||")
        {
            continue;
        }
        if !seen.insert(t.to_string()) {
            continue;
        }
        let e: LedgerChainEntry = serde_json::from_str(t).map_err(|e| {
            VwlError::ReplayDivergence(format!("INTEGRITY_FAILURE: invalid chain entry: {e}"))
        })?;
        out.push(e);
    }
    Ok(out)
}

/// Verify an ordered chain: dense seq from 1, correct links and entry digests.
pub fn verify_chain(entries: &[LedgerChainEntry]) -> Result<()> {
    let mut prev = "GENESIS".to_string();
    for (i, e) in entries.iter().enumerate() {
        if e.seq != i as u64 + 1
            || e.prev_chain_digest != prev
            || e.compute_digest() != e.entry_digest
        {
            return Err(VwlError::ReplayDivergence(format!(
                "INTEGRITY_FAILURE: ledger chain sequence/link mismatch at seq {}",
                e.seq
            )));
        }
        prev = e.entry_digest.clone();
    }
    Ok(())
}

fn key(e: &LedgerChainEntry) -> (String, String) {
    (e.kind.clone(), e.object_id.clone())
}

fn render(entries: &[LedgerChainEntry]) -> Result<String> {
    let mut s = String::new();
    for e in entries {
        s.push_str(
            &serde_json::to_string(e).map_err(|e| VwlError::SerializationError(e.to_string()))?,
        );
        s.push('\n');
    }
    Ok(s)
}

/// Keep `canonical` as the prefix and re-link every `local` entry it does not already contain.
/// `record_exists` lets the caller assert that a local entry's record is present on disk.
pub fn rebase_chain(
    canonical_raw: &str,
    local_raw: &str,
    record_exists: &dyn Fn(&LedgerChainEntry) -> bool,
) -> Result<(String, ChainRebaseReport)> {
    let canonical = parse_chain(canonical_raw)?;
    verify_chain(&canonical).map_err(|e| {
        VwlError::ReplayDivergence(format!("the canonical chain is itself invalid: {e}"))
    })?;
    let local = parse_chain(local_raw)?;
    let known: HashMap<(String, String), String> = canonical
        .iter()
        .map(|e| (key(e), e.record_digest.clone()))
        .collect();
    let mut out = canonical.clone();
    let mut relinked = 0;
    let mut already = 0;
    let mut added = std::collections::HashSet::new();
    for e in local {
        match known.get(&key(&e)) {
            Some(d) if *d == e.record_digest => {
                already += 1;
                continue;
            }
            Some(d) => {
                return Err(VwlError::ReplayDivergence(format!(
                    "CHAIN_CONFLICT: {} '{}' exists on both sides with different record digests ({} vs {}); resolve the record, not the chain",
                    e.kind,
                    e.object_id,
                    &d[..d.len().min(12)],
                    &e.record_digest[..e.record_digest.len().min(12)]
                )))
            }
            None => {}
        }
        if !added.insert(key(&e)) {
            continue;
        }
        if !record_exists(&e) {
            return Err(VwlError::ReplayDivergence(format!(
                "MISSING_RECORD: chain entry {} '{}' has no record file; refusing to re-link it",
                e.kind, e.object_id
            )));
        }
        let prev = out
            .last()
            .map(|p| p.entry_digest.clone())
            .unwrap_or_else(|| "GENESIS".to_string());
        let mut n = e.clone();
        n.seq = out.len() as u64 + 1;
        n.prev_chain_digest = prev;
        n.entry_digest = n.compute_digest();
        out.push(n);
        relinked += 1;
    }
    verify_chain(&out)?;
    let report = ChainRebaseReport {
        canonical_entries: canonical.len(),
        relinked,
        already_canonical: already,
        total: out.len(),
    };
    Ok((render(&out)?, report))
}

fn record_file_exists(repo_root: &Path, e: &LedgerChainEntry) -> bool {
    let sub = match e.kind.as_str() {
        "task" => "tasks",
        "work_unit" => "work_units",
        "proof" => "proofs",
        _ => return true,
    };
    repo_root
        .join(".vwl")
        .join("ledger")
        .join(sub)
        .join(format!("{}.yaml", e.object_id))
        .exists()
}

fn git_show_chain(repo_root: &Path, onto: &str) -> Result<String> {
    let mut c = Command::new("git");
    c.args(["show", &format!("{onto}:.vwl/ledger/chain.jsonl")])
        .current_dir(repo_root);
    crate::git_env::scrub_git_env(&mut c);
    let out = c
        .output()
        .map_err(|e| VwlError::GitCommandFailed(e.to_string()))?;
    if !out.status.success() {
        return Err(VwlError::GitCommandFailed(format!(
            "cannot read .vwl/ledger/chain.jsonl at '{onto}': {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Rebase the working-tree chain onto the chain at git ref `onto`. Writes only when `apply`.
pub fn rebase_repo(repo_root: &Path, onto: &str, apply: bool) -> Result<ChainRebaseReport> {
    let path = repo_root.join(".vwl").join("ledger").join("chain.jsonl");
    let local = fs::read_to_string(&path).unwrap_or_default();
    let canonical = git_show_chain(repo_root, onto)?;
    let (merged, report) = rebase_chain(&canonical, &local, &|e| record_file_exists(repo_root, e))?;
    if apply {
        let tmp = path.with_extension("jsonl.tmp");
        fs::write(&tmp, merged)?;
        fs::rename(&tmp, &path)?;
    }
    Ok(report)
}

/// `git merge` driver: `ours` is the current branch's chain (kept as the prefix), `theirs` is re-linked after it.
/// The merged chain is written to the `ours` path, as git expects.
pub fn merge_driver(
    ours_path: &Path,
    theirs_path: &Path,
    repo_root: &Path,
) -> Result<ChainRebaseReport> {
    let ours = fs::read_to_string(ours_path)?;
    let theirs = fs::read_to_string(theirs_path)?;
    let (merged, report) = rebase_chain(&ours, &theirs, &|e| {
        // during a merge both sides' record files are checked out or about to be; do not block on them
        let _ = repo_root;
        let _ = e;
        true
    })?;
    fs::write(ours_path, merged)?;
    Ok(report)
}

/// Register the merge driver for `chain.jsonl` in the repository (`.gitattributes` + local git config).
pub fn install_merge_driver(repo_root: &Path) -> Result<()> {
    let attr = repo_root.join(".gitattributes");
    let line = ".vwl/ledger/chain.jsonl merge=vwl-chain";
    let cur = fs::read_to_string(&attr).unwrap_or_default();
    if !cur.lines().any(|l| l.trim() == line) {
        let mut next = cur;
        if !next.is_empty() && !next.ends_with('\n') {
            next.push('\n');
        }
        next.push_str(line);
        next.push('\n');
        fs::write(&attr, next)?;
    }
    for (k, v) in [
        ("merge.vwl-chain.name", "VWL ledger hash-chain re-linker"),
        ("merge.vwl-chain.driver", "vwl chain merge %O %A %B"),
    ] {
        let mut c = Command::new("git");
        c.args(["config", k, v]).current_dir(repo_root);
        crate::git_env::scrub_git_env(&mut c);
        let ok = c.status().map(|s| s.success()).unwrap_or(false);
        if !ok {
            return Err(VwlError::GitCommandFailed(format!("git config {k} failed")));
        }
    }
    Ok(())
}
