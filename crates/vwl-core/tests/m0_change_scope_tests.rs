//! M0-GATES-001: change classification, affected-crate selection, gate planning, timeouts.
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;
use vwl_core::change_scope::{
    build, classify_file, glob_match, strip_comments_and_ws, ChangedFile, DiffSource, FileKind,
    Scope, Workspace,
};
use vwl_core::factory::{GateDefinition, GatesManifest};
use vwl_core::gate_runner::{plan_gate, run_with_timeout, GateScopeEntry, Plan};
use vwl_core::VerificationPlane;

fn f(path: &str, kind: FileKind) -> ChangedFile {
    ChangedFile {
        path: path.to_string(),
        kind,
    }
}

fn ws(root: &Path) -> Workspace {
    let r = root.canonicalize().unwrap();
    let m = |c: &str| format!("{}/crates/{c}/Cargo.toml", r.display());
    Workspace::from_packages(
        root,
        vec![
            ("core".into(), m("core"), vec![]),
            (
                "cli".into(),
                m("cli"),
                vec!["core".into(), "tui".into(), "serde".into()],
            ),
            ("tui".into(), m("tui"), vec!["core".into()]),
            ("tools".into(), m("tools"), vec![]),
        ],
    )
    .unwrap()
}

// ---- comment stripping / classification ------------------------------------------------------

#[test]
fn comment_and_whitespace_changes_compare_equal() {
    let a = "fn a() { let x = 1; // old\n  x }\n/* block */\n";
    let b = "fn a() {\n    let x = 1; // totally different comment\n    x\n}\n/* other /* nested */ block */\n";
    assert_eq!(
        strip_comments_and_ws(a, true),
        strip_comments_and_ws(b, true)
    );
}

#[test]
fn comment_markers_inside_strings_are_code() {
    let a = r#"let u = "http://x"; // c"#;
    let b = r#"let u = "http://y"; // c"#;
    assert_ne!(
        strip_comments_and_ws(a, true),
        strip_comments_and_ws(b, true)
    );
    let raw = "let s = r#\"// not a comment\"#;";
    assert!(
        strip_comments_and_ws(raw, true).contains("notacomment")
            || strip_comments_and_ws(raw, true).contains("// not")
    );
}

#[test]
fn lifetimes_and_char_literals_do_not_swallow_code() {
    let a = "fn f<'a>(x: &'a str) -> char { '/' } // c";
    let b = "fn f<'a>(x: &'a str) -> char { '/' }";
    assert_eq!(
        strip_comments_and_ws(a, true),
        strip_comments_and_ws(b, true)
    );
    let c = "fn f<'a>(x: &'a str) -> char { '*' }";
    assert_ne!(
        strip_comments_and_ws(a, true),
        strip_comments_and_ws(c, true)
    );
}

#[test]
fn file_classification() {
    assert_eq!(
        classify_file("README.md", Some("a"), Some("b")),
        FileKind::Docs
    );
    assert_eq!(
        classify_file("docs/guide.html", None, Some("b")),
        FileKind::Docs
    );
    assert_eq!(
        classify_file(".vwl/ledger/chain.jsonl", Some("a"), Some("b")),
        FileKind::Ledger
    );
    assert_eq!(
        classify_file("docs/data/ledger_report.json", Some("a"), Some("b")),
        FileKind::Ledger
    );
    assert_eq!(
        classify_file(
            "crates/core/src/a.rs",
            Some("fn a(){} // x"),
            Some("fn a(){} // y")
        ),
        FileKind::CommentOnly
    );
    assert_eq!(
        classify_file(
            "crates/core/src/a.rs",
            Some("fn a(){ 1 }"),
            Some("fn a(){ 2 }")
        ),
        FileKind::Code
    );
    assert_eq!(
        classify_file("crates/core/src/new.rs", None, Some("fn a(){}")),
        FileKind::Code
    );
    assert_eq!(
        classify_file("Cargo.toml", Some("a"), Some("a # c")),
        FileKind::Code
    );
    assert_eq!(
        classify_file("packages/x/index.js", Some("a(); // x"), Some("a(); // y")),
        FileKind::CommentOnly
    );
}

// ---- scope ------------------------------------------------------------------------------------

#[test]
fn non_code_changes_have_no_scope() {
    let t = tempdir().unwrap();
    let w = ws(t.path());
    let set = build(
        vec![
            f("README.md", FileKind::Docs),
            f(".vwl/ledger/x.yaml", FileKind::Ledger),
            f("crates/core/src/a.rs", FileKind::CommentOnly),
        ],
        Some(&w),
    );
    assert_eq!(set.scope, Scope::NonCode);
    assert!(set.src_files.is_empty());
}

#[test]
fn source_change_selects_the_crate_and_its_dependents_only() {
    let t = tempdir().unwrap();
    let w = ws(t.path());
    let set = build(vec![f("crates/core/src/a.rs", FileKind::Code)], Some(&w));
    assert_eq!(
        set.scope,
        Scope::Crates(vec!["cli".into(), "core".into(), "tui".into()])
    );
    assert!(!matches!(&set.scope, Scope::Crates(c) if c.contains(&"tools".to_string())));
    let set = build(vec![f("crates/tools/src/a.rs", FileKind::Code)], Some(&w));
    assert_eq!(set.scope, Scope::Crates(vec!["tools".into()]));
    let set = build(vec![f("crates/tui/src/a.rs", FileKind::Code)], Some(&w));
    assert_eq!(
        set.scope,
        Scope::Crates(vec!["cli".into(), "tui".into()]),
        "cli depends on tui"
    );
    assert_eq!(set.src_files, vec!["crates/tui/src/a.rs".to_string()]);
}

#[test]
fn test_only_change_targets_just_those_test_files() {
    let t = tempdir().unwrap();
    let w = ws(t.path());
    let set = build(
        vec![
            f("crates/cli/tests/m0_a_tests.rs", FileKind::Code),
            f("crates/cli/tests/m0_b_tests.rs", FileKind::Code),
        ],
        Some(&w),
    );
    assert_eq!(
        set.scope,
        Scope::TestTargets {
            krate: "cli".into(),
            tests: vec!["m0_a_tests".into(), "m0_b_tests".into()]
        }
    );
    assert!(
        set.src_files.is_empty(),
        "no mutation target when only tests changed"
    );
    // a helper module in a tests subdirectory is not a test target: whole crate
    let set = build(
        vec![f("crates/cli/tests/common/mod.rs", FileKind::Code)],
        Some(&w),
    );
    assert_eq!(set.scope, Scope::Crates(vec!["cli".into()]));
    // test files of two crates: crate level
    let set = build(
        vec![
            f("crates/cli/tests/a.rs", FileKind::Code),
            f("crates/core/tests/b.rs", FileKind::Code),
        ],
        Some(&w),
    );
    assert!(matches!(set.scope, Scope::Crates(_)));
}

#[test]
fn anything_that_can_affect_everything_forces_full() {
    let t = tempdir().unwrap();
    let w = ws(t.path());
    for p in [
        "Cargo.toml",
        "Cargo.lock",
        ".cargo/config.toml",
        "rust-toolchain.toml",
        ".vwl/gates.yaml",
        ".vwl/gate_scope.yaml",
        ".github/workflows/ci.yml",
    ] {
        let set = build(vec![f(p, FileKind::Code)], Some(&w));
        assert_eq!(set.scope, Scope::Full, "{p}");
    }
    assert_eq!(
        build(vec![f("crates/core/src/a.rs", FileKind::Code)], None).scope,
        Scope::Full,
        "no workspace info => full"
    );
    assert_eq!(
        build(vec![], Some(&w)).scope,
        Scope::Full,
        "no diff => full"
    );
    // a crate's own Cargo.toml only affects that crate (and dependents)
    let set = build(vec![f("crates/tools/Cargo.toml", FileKind::Code)], Some(&w));
    assert_eq!(set.scope, Scope::Crates(vec!["tools".into()]));
}

#[test]
fn node_only_changes_affect_no_crate() {
    let t = tempdir().unwrap();
    let w = ws(t.path());
    let set = build(vec![f("packages/vwl/index.js", FileKind::Code)], Some(&w));
    assert_eq!(set.scope, Scope::Crates(vec![]));
    assert!(set.has_node_changes);
}

#[test]
fn glob_matching() {
    assert!(glob_match("*.rs", "crates/core/src/a.rs"));
    assert!(glob_match("crates/*/src/*", "crates/core/src/a.rs"));
    assert!(glob_match("packages/**", "packages/x/y.js"));
    assert!(!glob_match("*.rs", "README.md"));
    assert!(!glob_match("crates/*/src/*", "crates/core/tests/a.rs"));
}

// ---- gate planning -----------------------------------------------------------------------------

fn gate(name: &str, cmd: &str, timeout: u64) -> GateDefinition {
    GateDefinition {
        name: name.into(),
        plane: VerificationPlane::Deterministic,
        command: cmd.into(),
        precommit: true,
        timeout_secs: timeout,
        description: String::new(),
    }
}

fn entry(paths: &[&str], cmd: Option<&str>) -> GateScopeEntry {
    GateScopeEntry {
        paths: paths.iter().map(|s| s.to_string()).collect(),
        command: cmd.map(str::to_string),
        always: false,
        skip_on_full: false,
    }
}

#[test]
fn planning_skips_runs_and_expands_placeholders() {
    let t = tempdir().unwrap();
    let w = ws(t.path());
    let tests = gate("unit-tests", "cargo test --workspace", 60);
    let e = entry(&["*.rs"], Some("cargo test {cargo_test_args}"));
    let dummy = DiffSource::Staged;

    let docs = build(vec![f("README.md", FileKind::Docs)], Some(&w));
    assert!(matches!(
        plan_gate(&tests, Some(&e), Some(&docs), t.path(), Some(&dummy)),
        Plan::Skip(_)
    ));

    let one = build(vec![f("crates/tools/src/a.rs", FileKind::Code)], Some(&w));
    assert_eq!(
        plan_gate(&tests, Some(&e), Some(&one), t.path(), Some(&dummy)),
        Plan::Run("cargo test -p tools".into())
    );
    let core = build(vec![f("crates/core/src/a.rs", FileKind::Code)], Some(&w));
    assert_eq!(
        plan_gate(&tests, Some(&e), Some(&core), t.path(), Some(&dummy)),
        Plan::Run("cargo test -p cli -p core -p tui".into())
    );
    let only_tests = build(
        vec![f("crates/cli/tests/m0_a_tests.rs", FileKind::Code)],
        Some(&w),
    );
    assert_eq!(
        plan_gate(&tests, Some(&e), Some(&only_tests), t.path(), Some(&dummy)),
        Plan::Run("cargo test -p cli --test m0_a_tests".into())
    );
    // full scope / no scope info / unlisted gate: the original command
    let full = build(vec![f("Cargo.lock", FileKind::Code)], Some(&w));
    assert_eq!(
        plan_gate(&tests, Some(&e), Some(&full), t.path(), Some(&dummy)),
        Plan::Run("cargo test --workspace".into())
    );
    assert_eq!(
        plan_gate(&tests, Some(&e), None, t.path(), None),
        Plan::Run("cargo test --workspace".into())
    );
    assert_eq!(
        plan_gate(&tests, None, Some(&docs), t.path(), Some(&dummy)),
        Plan::Run("cargo test --workspace".into())
    );

    // path filter: a node-only change does not run the rust gate
    let node = build(vec![f("packages/x/index.js", FileKind::Code)], Some(&w));
    assert!(matches!(
        plan_gate(&tests, Some(&e), Some(&node), t.path(), Some(&dummy)),
        Plan::Skip(_)
    ));

    // always-gates run even for docs
    let mut skeptic = entry(&[], None);
    skeptic.always = true;
    assert_eq!(
        plan_gate(
            &gate("skeptic-review", "true", 5),
            Some(&skeptic),
            Some(&docs),
            t.path(),
            Some(&dummy)
        ),
        Plan::Run("true".into())
    );
    // skip_on_full gates (mutation) never run unscoped
    let mut m = entry(
        &["crates/*/src/*"],
        Some("cargo mutants --in-diff {diff_file}"),
    );
    m.skip_on_full = true;
    assert!(matches!(
        plan_gate(
            &gate("mutants-diff", "x", 5),
            Some(&m),
            None,
            t.path(),
            None
        ),
        Plan::Skip(_)
    ));
    assert!(matches!(
        plan_gate(
            &gate("mutants-diff", "x", 5),
            Some(&m),
            Some(&full),
            t.path(),
            Some(&dummy)
        ),
        Plan::Skip(_)
    ));
}

#[test]
fn rustfmt_gate_checks_only_existing_changed_rust_files() {
    let t = tempdir().unwrap();
    let w = ws(t.path());
    fs::create_dir_all(t.path().join("crates/core/src")).unwrap();
    fs::write(t.path().join("crates/core/src/a.rs"), "fn a() {}\n").unwrap();
    let g = gate("format-check", "cargo fmt --check", 30);
    let e = entry(&["*.rs"], Some("rustfmt --edition 2021 --check {rs_files}"));
    let set = build(
        vec![
            f("crates/core/src/a.rs", FileKind::Code),
            f("crates/core/src/deleted.rs", FileKind::Code),
        ],
        Some(&w),
    );
    assert_eq!(
        plan_gate(
            &g,
            Some(&e),
            Some(&set),
            t.path(),
            Some(&DiffSource::Staged)
        ),
        Plan::Run("rustfmt --edition 2021 --check 'crates/core/src/a.rs'".into())
    );
}

// ---- real git: diff for mutation, source selection --------------------------------------------

fn git(dir: &Path, args: &[&str]) -> String {
    let mut c = Command::new("git");
    c.args(["-c", "user.email=a@b", "-c", "user.name=n"])
        .args(args)
        .current_dir(dir);
    vwl_core::git_env::scrub_git_env(&mut c);
    let o = c.output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).to_string()
}

#[test]
fn staged_diff_classification_and_mutation_diff_on_real_git() {
    let t = tempdir().unwrap();
    let r = t.path();
    git(r, &["init", "-q", "-b", "main"]);
    fs::create_dir_all(r.join("crates/core/src")).unwrap();
    fs::create_dir_all(r.join("crates/core/tests")).unwrap();
    fs::write(
        r.join("crates/core/src/a.rs"),
        "pub fn a() -> u8 { 1 } // one\n",
    )
    .unwrap();
    fs::write(r.join("crates/core/tests/t.rs"), "#[test] fn t() {}\n").unwrap();
    fs::write(r.join("README.md"), "x\n").unwrap();
    git(r, &["add", "."]);
    git(r, &["commit", "-qm", "base"]);

    // docs + comment edit only
    fs::write(r.join("README.md"), "changed\n").unwrap();
    fs::write(
        r.join("crates/core/src/a.rs"),
        "pub fn a() -> u8 { 1 } // uno, now with more words\n",
    )
    .unwrap();
    git(r, &["add", "."]);
    let src = vwl_core::change_scope::detect_source(r, None).unwrap();
    let paths = vwl_core::change_scope::changed_paths(r, &src).unwrap();
    assert_eq!(paths.len(), 2);
    let set = vwl_core::change_scope::from_git(r, &src);
    assert!(
        set.files
            .iter()
            .any(|x| x.path.ends_with("a.rs") && x.kind == FileKind::CommentOnly),
        "{set:?}"
    );
    assert!(
        vwl_core::change_scope::source_diff(r, &src, &set).is_none(),
        "comment-only: nothing to mutate"
    );
    git(r, &["commit", "-qm", "docs+comments"]);

    // a real source line change + a test change
    fs::write(
        r.join("crates/core/src/a.rs"),
        "pub fn a() -> u8 { 2 } // uno\n",
    )
    .unwrap();
    fs::write(
        r.join("crates/core/tests/t.rs"),
        "#[test] fn t() { assert!(true); }\n",
    )
    .unwrap();
    git(r, &["add", "."]);
    let src = vwl_core::change_scope::detect_source(r, None).unwrap();
    let set = vwl_core::change_scope::from_git(r, &src);
    assert_eq!(set.src_files, vec!["crates/core/src/a.rs".to_string()]);
    let diff = vwl_core::change_scope::source_diff(r, &src, &set).unwrap();
    assert!(
        diff.contains("crates/core/src/a.rs") && !diff.contains("tests/t.rs"),
        "{diff}"
    );
}

// ---- timeouts and ordering ---------------------------------------------------------------------

#[test]
fn a_gate_that_exceeds_its_timeout_is_killed_and_fails_with_timeout() {
    let t = tempdir().unwrap();
    let g = gate("sleepy", "echo before; sleep 30; echo after", 1);
    let started = std::time::Instant::now();
    let r = run_with_timeout(&g, &g.command, t.path());
    assert!(!r.passed);
    assert!(
        r.stderr.contains("TIMEOUT after") && r.stderr.contains("limit 1s"),
        "{}",
        r.stderr
    );
    assert!(
        started.elapsed().as_secs() < 10,
        "the sleeping process group was killed promptly"
    );
}

#[test]
fn gates_run_concurrently_and_report_in_manifest_order() {
    let t = tempdir().unwrap();
    let manifest = GatesManifest {
        version: "1.0".into(),
        project: "p".into(),
        languages: vec![],
        gates: vec![
            gate("slow", "sleep 1; echo slow", 20),
            gate("fast", "echo fast", 20),
            gate("fails", "exit 3", 20),
        ],
    };
    let started = std::time::Instant::now();
    let results = manifest.run_gates(t.path(), true).unwrap();
    let names: Vec<&str> = results.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["slow", "fast", "fails"]);
    assert!(results[0].passed && results[1].passed && !results[2].passed);
    assert!(results[1].stdout.contains("fast"));
    assert!(started.elapsed().as_millis() < 3000);
    let _: BTreeSet<()> = BTreeSet::new();
}
