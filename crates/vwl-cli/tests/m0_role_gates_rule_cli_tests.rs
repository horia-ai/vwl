//! M0-ROLEFILE-001 (#528): `vwl bootstrap` AGENTS.md (the only writer of the AGENTS.md template) and `vwl harness refresh` agree with the shared gates rule.
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::tempdir;

fn run(dir: &Path, home: &Path, args: &[&str]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(args)
        .current_dir(dir)
        .env("VWL_HOME", home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env_remove("VWL_NODE")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "vwl {args:?}: {}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn collect(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            collect(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
fn init_agents_md_and_harness_refresh_do_not_contradict_the_gates_rule() {
    let repo = tempdir().unwrap();
    let home = tempdir().unwrap();
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);

    run(
        repo.path(),
        home.path(),
        &["bootstrap", "--harness", "opencode"],
    );

    let agents = fs::read_to_string(repo.path().join("AGENTS.md")).unwrap();
    assert!(
        agents.contains(
            "Run `npx @horia-ai/vwl verify precommit` to confirm all static validator gates pass on the clean base"
        ),
        "Step 0 clean-base bootstrap line must stay:\n{agents}"
    );
    let phase2 = agents
        .split("## Phase 2")
        .nth(1)
        .and_then(|s| s.split("## Phase 3").next())
        .expect("phase 2 section");
    for line in phase2.lines() {
        let l = line.to_lowercase();
        let tells_to_run = l.contains("vwl verify precommit")
            && !l.contains("do not")
            && !l.contains("don't")
            && !l.contains("never");
        assert!(!tells_to_run, "Phase 2 tells the Developer to run: {line}");
    }
    assert!(phase2.contains("git commit"), "{phase2}");

    run(
        repo.path(),
        home.path(),
        &["harness", "refresh", "--no-hooks"],
    );
    let mut files = Vec::new();
    collect(repo.path(), &mut files);
    let mut role_files = 0;
    for f in files {
        let Ok(body) = fs::read_to_string(&f) else {
            continue;
        };
        assert!(
            !body.contains("Run `vwl verify precommit` and submit"),
            "{} contradicts the gates rule",
            f.display()
        );
        if body.contains("# VWL Developer Node Role") {
            role_files += 1;
        }
    }
    assert!(role_files >= 3, "expected generated developer role files");
}
