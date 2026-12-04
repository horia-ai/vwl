//! M0-CHAIN-001: forked ledger hash chains are re-linked, never silently dropped or duplicated.
use vwl_core::chain::{parse_chain, rebase_chain, verify_chain};
use vwl_core::ledger::LedgerChainEntry;

fn link(items: &[(&str, &str, &str)]) -> Vec<LedgerChainEntry> {
    let mut out: Vec<LedgerChainEntry> = Vec::new();
    for (i, (kind, obj, rec)) in items.iter().enumerate() {
        let mut e = LedgerChainEntry {
            seq: i as u64 + 1,
            kind: kind.to_string(),
            object_id: obj.to_string(),
            record_digest: rec.to_string(),
            prev_chain_digest: out
                .last()
                .map(|p| p.entry_digest.clone())
                .unwrap_or_else(|| "GENESIS".into()),
            entry_digest: String::new(),
        };
        e.entry_digest = e.compute_digest();
        out.push(e);
    }
    out
}

fn raw(entries: &[LedgerChainEntry]) -> String {
    entries
        .iter()
        .map(|e| serde_json::to_string(e).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn always(_: &LedgerChainEntry) -> bool {
    true
}

/// A shared prefix of two entries, then each branch appends its own (same seq 3, same prev: a fork).
fn fork() -> (Vec<LedgerChainEntry>, Vec<LedgerChainEntry>) {
    let main = link(&[
        ("task", "T1", "r1"),
        ("work_unit", "W1", "r2"),
        ("proof", "P-main", "r3"),
        ("task", "T-main", "r4"),
    ]);
    let branch = link(&[
        ("task", "T1", "r1"),
        ("work_unit", "W1", "r2"),
        ("proof", "P-branch", "r5"),
        ("work_unit", "W-branch", "r6"),
    ]);
    (main, branch)
}

#[test]
fn forked_chains_relink_into_one_valid_chain_without_loss_or_duplicates() {
    let (main, branch) = fork();
    assert_eq!(main[2].seq, branch[2].seq, "precondition: same seq, forked");
    let (merged, report) = rebase_chain(&raw(&main), &raw(&branch), &always).unwrap();
    let entries = parse_chain(&merged).unwrap();
    verify_chain(&entries).unwrap();
    assert_eq!(report.canonical_entries, 4);
    assert_eq!(report.relinked, 2);
    assert_eq!(report.already_canonical, 2);
    assert_eq!(entries.len(), 6);
    let ids: Vec<&str> = entries.iter().map(|e| e.object_id.as_str()).collect();
    assert_eq!(
        ids,
        ["T1", "W1", "P-main", "T-main", "P-branch", "W-branch"]
    );
    // canonical prefix is byte-identical
    assert_eq!(&entries[..4], &main[..]);
}

#[test]
fn rebase_is_idempotent() {
    let (main, branch) = fork();
    let (once, _) = rebase_chain(&raw(&main), &raw(&branch), &always).unwrap();
    let (twice, report) = rebase_chain(&raw(&main), &once, &always).unwrap();
    assert_eq!(once, twice);
    assert_eq!(report.relinked, 2);
}

#[test]
fn nothing_to_relink_returns_the_canonical_chain() {
    let (main, _) = fork();
    let (merged, report) = rebase_chain(&raw(&main), &raw(&main[..2]), &always).unwrap();
    assert_eq!(merged, raw(&main));
    assert_eq!(report.relinked, 0);
}

#[test]
fn git_conflict_markers_and_duplicate_lines_are_tolerated() {
    let (main, branch) = fork();
    let conflicted = format!(
        "{}<<<<<<< HEAD\n{}\n=======\n{}\n>>>>>>> origin/main\n{}\n",
        raw(&main[..2]),
        serde_json::to_string(&branch[2]).unwrap(),
        serde_json::to_string(&main[2]).unwrap(),
        serde_json::to_string(&main[2]).unwrap(),
    );
    let (merged, report) = rebase_chain(&raw(&main), &conflicted, &always).unwrap();
    verify_chain(&parse_chain(&merged).unwrap()).unwrap();
    assert_eq!(report.relinked, 1, "only the branch-only entry is new");
}

#[test]
fn same_object_with_different_record_digest_is_refused() {
    let main = link(&[("task", "T1", "r1"), ("work_unit", "W1", "rA")]);
    let branch = link(&[("task", "T1", "r1"), ("work_unit", "W1", "rB")]);
    let err = rebase_chain(&raw(&main), &raw(&branch), &always)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("CHAIN_CONFLICT") && err.contains("W1"),
        "{err}"
    );
}

#[test]
fn local_entry_without_a_record_is_refused() {
    let (main, branch) = fork();
    let err = rebase_chain(&raw(&main), &raw(&branch), &|e| e.object_id != "W-branch")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("MISSING_RECORD") && err.contains("W-branch"),
        "{err}"
    );
}

#[test]
fn an_invalid_canonical_chain_is_refused() {
    let (mut main, branch) = fork();
    main[1].record_digest = "tampered".into();
    let err = rebase_chain(&raw(&main), &raw(&branch), &always)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("INTEGRITY_FAILURE") || err.contains("invalid"),
        "{err}"
    );
}

#[test]
fn verify_rejects_forks_and_tampering() {
    let (main, _) = fork();
    verify_chain(&main).unwrap();
    let mut gap = main.clone();
    gap.remove(1);
    assert!(verify_chain(&gap).is_err());
    let mut tampered = main.clone();
    tampered[3].object_id = "evil".into();
    assert!(verify_chain(&tampered).is_err());
}
