//! M0-COST-001: TASK.md carries deterministic navigation anchors and read-window rules.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::{tempdir, TempDir};

struct Ctx {
    repo: PathBuf,
    home: PathBuf,
    _a: TempDir,
    _b: TempDir,
}

fn vwl(c: &Ctx, args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(args)
        .current_dir(&c.repo)
        .env("VWL_HOME", &c.home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env_remove("VWL_NODE")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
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

fn setup() -> Ctx {
    let a = tempdir().unwrap();
    let b = tempdir().unwrap();
    let c = Ctx {
        repo: a.path().to_path_buf(),
        home: b.path().to_path_buf(),
        _a: a,
        _b: b,
    };
    git(&c.repo, &["init", "-q", "-b", "main"]);
    fs::create_dir_all(c.repo.join("crates/x/src")).unwrap();
    // a LARGE file: 1,200 lines, the enum on line 501 and a fn on line 801
    let mut big = String::new();
    for i in 1..=1200 {
        match i {
            501 => big.push_str("pub enum WorktreeCommands {\n"),
            801 => big.push_str("pub fn reclaimable() {}\n"),
            _ => big.push_str(&format!("// filler {i}\n")),
        }
    }
    fs::write(c.repo.join("crates/x/src/big.rs"), big).unwrap();
    fs::write(c.repo.join("crates/x/src/small.rs"), "pub struct Small;\n").unwrap();
    fs::create_dir_all(c.repo.join("crates/y/src")).unwrap();
    fs::write(
        c.repo.join("crates/y/src/big.rs"),
        "// other crate\n".repeat(3),
    )
    .unwrap();
    fs::write(c.repo.join("README.md"), "# map\n").unwrap();
    git(&c.repo, &["add", "."]);
    git(&c.repo, &["commit", "-qm", "init"]);
    let (ok, out) = vwl(&c, &["init", "--no-hooks", "--harness", "opencode"]);
    assert!(ok, "{out}");
    c
}

fn task_md(c: &Ctx, id: &str, objective: &str) -> String {
    let (ok, out) = vwl(
        c,
        &[
            "spec",
            "new",
            "--id",
            id,
            "--objective",
            objective,
            "-a",
            "true",
            "--admit",
            "--non-interactive",
        ],
    );
    assert!(ok, "{out}");
    let (ok, out) = vwl(c, &["take", "--task", id, "--node", "N101"]);
    assert!(ok, "{out}");
    fs::read_to_string(c.repo.join(".vwl/worktrees").join(id).join("TASK.md")).unwrap()
}

#[test]
fn path_and_symbol_anchors_with_exact_lines_and_large_marking() {
    let c = setup();
    let md = task_md(
        &c,
        "T-MAP1",
        "Change crates/x/src/big.rs: add a variant to `WorktreeCommands::List` and use `reclaimable`; see crates/x/src/missing.rs",
    );
    assert!(md.contains("## Code map (advisory)"), "{md}");
    assert!(
        md.contains("crates/x/src/big.rs: 1200 lines, LARGE"),
        "{md}"
    );
    assert!(
        md.contains("`WorktreeCommands::List` -> crates/x/src/big.rs:501"),
        "{md}"
    );
    assert!(
        md.contains("`reclaimable`") && md.contains("crates/x/src/big.rs:801"),
        "{md}"
    );
    assert!(
        !md.contains("missing.rs:"),
        "nonexistent paths are not anchored: {md}"
    );
    assert!(
        md.contains("## Reading rules (advisory)") && md.contains("at most 200 lines"),
        "{md}"
    );
    assert!(
        md.contains("change crates/x/src/big.rs") || md.contains("Change crates/x/src/big.rs"),
        "objective kept verbatim"
    );
}

#[test]
fn small_files_are_listed_without_the_large_tag() {
    let c = setup();
    let md = task_md(&c, "T-MAP2", "Touch crates/x/src/small.rs and `Small`");
    assert!(md.contains("crates/x/src/small.rs: 1 lines"), "{md}");
    assert!(!md.contains("small.rs: 1 lines, LARGE"), "{md}");
}

#[test]
fn no_anchors_means_no_map_but_the_reading_rules_stay() {
    let c = setup();
    let md = task_md(
        &c,
        "T-MAP3",
        "Improve the overall onboarding experience in general terms",
    );
    assert!(!md.contains("## Code map"), "{md}");
    assert!(md.contains("## Reading rules (advisory)"), "{md}");
}

#[test]
fn map_is_capped_and_deterministic() {
    let c = setup();
    let mut obj = String::from("Many symbols:");
    for i in 0..200 {
        obj.push_str(&format!(" `WorktreeCommands{i}::List`"));
    }
    obj.push_str(" and `WorktreeCommands`");
    let one = task_md(&c, "T-MAP4", &obj);
    let two = task_md(&c, "T-MAP5", &obj);
    let section = |md: &str| {
        let a = md.find("## Code map (advisory)").unwrap_or(0);
        let b = md.find("## Reading rules").unwrap();
        md[a..b].to_string()
    };
    assert!(
        section(&one).len() <= 3100,
        "map section is bounded: {}",
        section(&one).len()
    );
    assert_eq!(section(&one), section(&two), "same input, same bytes");
}

#[test]
fn partial_path_resolves_by_the_crate_the_objective_names() {
    let c = setup();
    let md = task_md(&c, "T-MAP6", "In crates/x (src/big.rs) change the listing");
    assert!(
        md.contains("crates/x/src/big.rs: 1200 lines, LARGE"),
        "{md}"
    );
    assert!(!md.contains("crates/y/src/big.rs"), "{md}");
}

#[test]
fn an_ambiguous_partial_path_is_not_anchored() {
    let c = setup();
    let md = task_md(&c, "T-MAP7", "Change src/big.rs somehow");
    assert!(
        !md.contains("big.rs:"),
        "ambiguous names must not be guessed: {md}"
    );
    assert!(md.contains("## Reading rules (advisory)"), "{md}");
}

#[test]
fn unbackticked_rust_paths_are_anchored() {
    let c = setup();
    let md = task_md(
        &c,
        "T-MAP8",
        "Extend WorktreeCommands::List and call reclaimable",
    );
    assert!(
        md.contains("`WorktreeCommands::List` -> crates/x/src/big.rs:501"),
        "{md}"
    );
}
