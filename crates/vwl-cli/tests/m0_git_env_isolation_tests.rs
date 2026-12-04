//! M0-ISOLATE-001: `vwl verify precommit` runs gates from a git hook; the hook's GIT_* variables must
//! not reach the gate commands.
use std::fs;
use std::process::Command;
use tempfile::tempdir;

#[test]
fn precommit_gates_do_not_see_hook_git_environment() {
    let temp = tempdir().unwrap();
    let repo = temp.path();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    fs::write(repo.join("README.md"), "x\n").unwrap();
    fs::create_dir_all(repo.join(".vwl")).unwrap();
    fs::write(
        repo.join(".vwl/gates.yaml"),
        "version: '1.0'\nproject: iso\nlanguages: []\ngates:\n- name: dump-env\n  plane: deterministic\n  command: env > gate-env.txt\n  precommit: true\n  timeout_secs: 30\n  description: dump env\n",
    )
    .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);

    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["verify", "precommit"])
        .current_dir(repo)
        .env("GIT_DIR", repo.join(".git"))
        .env("GIT_INDEX_FILE", repo.join(".git/index"))
        .env("GIT_WORK_TREE", repo)
        .env("GIT_PREFIX", "")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let dumped = fs::read_to_string(repo.join("gate-env.txt"))
        .unwrap_or_else(|_| panic!("gate did not run:\n{text}"));
    for var in ["GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE", "GIT_PREFIX"] {
        assert!(
            !dumped.lines().any(|l| l.starts_with(&format!("{var}="))),
            "{var} leaked into the gate:\n{dumped}"
        );
    }
}
