//! M0-GATES-003: `vwl verify precommit` before the first commit sees uncommitted and untracked work.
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
fn clean_tree_at_base_is_still_full() {
    let (_t, r) = repo();
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert!(out.contains("full (no usable diff)"), "{out}");
}

#[test]
fn an_uncommitted_docs_edit_at_base_is_scoped_not_full() {
    let (_t, r) = repo();
    fs::write(r.join("README.md"), "changed\n").unwrap();
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert!(!out.contains("no usable diff"), "{out}");
    assert!(out.contains("scope: non-code"), "{out}");
    assert!(
        !ran(&r, "ran-tests.txt"),
        "tests are skipped for a docs-only edit"
    );
}

#[test]
fn an_untracked_new_source_file_at_base_is_scoped_to_code_not_full() {
    let (_t, r) = repo();
    fs::write(r.join("src/new.rs"), "pub fn n() -> u8 { 2 }\n").unwrap();
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert!(!out.contains("no usable diff"), "{out}");
    assert_eq!(
        fs::read_to_string(r.join("ran-tests.txt")).unwrap().trim(),
        "scoped",
        "{out}"
    );
    assert!(
        fs::read_to_string(r.join("ran-fmt.txt"))
            .unwrap()
            .contains("src/new.rs"),
        "the untracked file is handed to the scoped gate"
    );
}

#[test]
fn a_modified_manifest_at_base_is_full() {
    let (_t, r) = repo();
    let mut y = fs::read_to_string(r.join("Cargo.toml")).unwrap();
    y.push_str("# tweak\n");
    fs::write(r.join("Cargo.toml"), y).unwrap();
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert_eq!(
        fs::read_to_string(r.join("ran-tests.txt")).unwrap().trim(),
        "full",
        "{out}"
    );
}

#[test]
fn a_generated_task_md_alone_is_a_clean_tree() {
    let (_t, r) = repo();
    fs::write(r.join("TASK.md"), "# task\n").unwrap();
    let (ok, out) = precommit(&r, &[]);
    assert!(ok, "{out}");
    assert!(out.contains("full (no usable diff)"), "{out}");
}
