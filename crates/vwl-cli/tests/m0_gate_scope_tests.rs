//! M0-GATES-001: `vwl verify precommit` runs only what the staged change can affect.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::{tempdir, TempDir};

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(["-c", "user.email=a@b", "-c", "user.name=n"])
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn precommit(repo: &Path, extra: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .arg("verify")
        .arg("precommit")
        .args(extra)
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("VWL_GATES_FULL")
        .output()
        .unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

/// A repo whose gates only leave marker files, so we can see exactly which ones ran.
fn repo() -> (TempDir, PathBuf) {
    let t = tempdir().unwrap();
    let r = t.path().to_path_buf();
    git(&r, &["init", "-q", "-b", "main"]);
    fs::create_dir_all(r.join(".vwl")).unwrap();
    fs::create_dir_all(r.join("src")).unwrap();
    fs::write(
        r.join(".vwl/gates.yaml"),
        "version: '1.0'\nproject: scope\nlanguages: []\ngates:\n\
- {name: unit-tests, plane: deterministic, command: 'echo full > ran-tests.txt', precommit: true, timeout_secs: 30, description: t}\n\
- {name: format-check, plane: deterministic, command: 'echo full > ran-fmt.txt', precommit: true, timeout_secs: 30, description: f}\n\
- {name: skeptic-review, plane: judgment, command: 'echo ran > ran-skeptic.txt', precommit: true, timeout_secs: 30, description: s}\n",
    )
    .unwrap();
    fs::write(
        r.join(".vwl/gate_scope.yaml"),
        "gates:\n  unit-tests:\n    paths: ['*.rs']\n    command: 'echo scoped > ran-tests.txt'\n  format-check:\n    paths: ['*.rs']\n    command: 'echo {rs_files} > ran-fmt.txt'\n  skeptic-review:\n    always: true\n",
    )
    .unwrap();
    fs::write(
        r.join("Cargo.toml"),
        "[package]\nname = \"scope\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(r.join("src/lib.rs"), "pub mod a;\n").unwrap();
    fs::write(r.join("src/a.rs"), "pub fn a() -> u8 { 1 } // one\n").unwrap();
    fs::write(r.join("README.md"), "x\n").unwrap();
    fs::write(r.join(".gitignore"), "ran-*.txt\n").unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "base", "--no-verify"]);
    (t, r)
}

fn ran(r: &Path, f: &str) -> bool {
    r.join(f).exists()
}

#[test]
fn docs_only_change_skips_tests_and_format_but_keeps_the_cheap_judgment_gate() {
    let (_t, r) = repo();
    fs::write(r.join("README.md"), "changed docs\n").unwrap();
    git(&r, &["add", "."]);
    let started = std::time::Instant::now();
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert!(started.elapsed().as_secs() < 5);
    assert!(
        out.contains("Gate 'unit-tests' -> SKIPPED") && out.contains("docs"),
        "{out}"
    );
    assert!(out.contains("Gate 'format-check' -> SKIPPED"), "{out}");
    assert!(!ran(&r, "ran-tests.txt") && !ran(&r, "ran-fmt.txt"));
    assert!(ran(&r, "ran-skeptic.txt"), "always-gates still run");
    assert!(out.contains("scope: non-code"), "{out}");
}

#[test]
fn comment_only_change_skips_tests() {
    let (_t, r) = repo();
    fs::write(
        r.join("src/a.rs"),
        "pub fn a() -> u8 { 1 } // uno, rewritten comment\n",
    )
    .unwrap();
    git(&r, &["add", "."]);
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert!(out.contains("Gate 'unit-tests' -> SKIPPED"), "{out}");
    assert!(!ran(&r, "ran-tests.txt"));
}

#[test]
fn code_change_runs_the_scoped_gates_with_only_the_changed_files() {
    let (_t, r) = repo();
    fs::write(r.join("src/a.rs"), "pub fn a() -> u8 { 2 } // one\n").unwrap();
    git(&r, &["add", "."]);
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert_eq!(
        fs::read_to_string(r.join("ran-tests.txt")).unwrap().trim(),
        "scoped"
    );
    assert_eq!(
        fs::read_to_string(r.join("ran-fmt.txt")).unwrap().trim(),
        "src/a.rs"
    );
}

#[test]
fn full_flag_and_env_run_every_gate_with_its_original_command() {
    let (_t, r) = repo();
    fs::write(r.join("README.md"), "changed docs\n").unwrap();
    git(&r, &["add", "."]);
    let (ok, out) = precommit(&r, &["--full"]);
    assert!(ok, "{out}");
    assert_eq!(
        fs::read_to_string(r.join("ran-tests.txt")).unwrap().trim(),
        "full"
    );
    assert!(out.contains("full (--full)"), "{out}");
}

#[test]
fn no_usable_diff_means_full() {
    let (_t, r) = repo();
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert_eq!(
        fs::read_to_string(r.join("ran-tests.txt")).unwrap().trim(),
        "full"
    );
    assert!(out.contains("full (no usable diff)"), "{out}");
}

#[test]
fn gate_manifest_change_forces_a_full_run() {
    let (_t, r) = repo();
    let mut y = fs::read_to_string(r.join(".vwl/gates.yaml")).unwrap();
    y.push_str("# tweak\n");
    fs::write(r.join(".vwl/gates.yaml"), y).unwrap();
    git(&r, &["add", "."]);
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert_eq!(
        fs::read_to_string(r.join("ran-tests.txt")).unwrap().trim(),
        "full"
    );
}

#[test]
fn a_hanging_gate_fails_with_timeout_instead_of_blocking_forever() {
    let (_t, r) = repo();
    fs::write(
        r.join(".vwl/gates.yaml"),
        "version: '1.0'\nproject: scope\nlanguages: []\ngates:\n- {name: hang, plane: deterministic, command: 'sleep 60', precommit: true, timeout_secs: 1, description: h}\n",
    )
    .unwrap();
    fs::remove_file(r.join(".vwl/gate_scope.yaml")).unwrap();
    let started = std::time::Instant::now();
    let (ok, out) = precommit(&r, &["--full"]);
    assert!(!ok, "{out}");
    assert!(out.contains("TIMEOUT after"), "{out}");
    assert!(started.elapsed().as_secs() < 15);
}

#[test]
fn branch_without_staged_changes_is_scoped_to_its_diff_against_main() {
    let (_t, r) = repo();
    git(&r, &["checkout", "-q", "-b", "task"]);
    fs::write(r.join("README.md"), "docs on a branch\n").unwrap();
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "docs", "--no-verify"]);
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Gate 'unit-tests' -> SKIPPED") && out.contains("non-code"),
        "{out}"
    );
}
