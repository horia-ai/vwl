use std::fs;
use std::process::Command;
use tempfile::tempdir;

/// Python source of a fake harness that writes `file` and commits it. The commit message carries the
/// task id (the worktree directory name), the process id and a nanosecond clock reading, so two
/// tasks never produce the same commit sha even on a fast machine within the same second (#530).
fn fake_committing_script(file: &str, content: &str, message: &str) -> String {
    format!(
        "#!/usr/bin/env python3\nimport os, subprocess, time\ntag = '%s pid=%d ns=%d' % (os.path.basename(os.getcwd()), os.getpid(), time.time_ns())\nopen('{file}','w').write('{content}\\n')\nsubprocess.run(['git','add','{file}'],check=True)\nsubprocess.run(['git','-c','user.email=a@b','-c','user.name=n','commit','-qm','{message} ' + tag],check=True)\n"
    )
}

/// A fake `opencode` harness that makes a real commit in its working directory while remaining
/// compatible with strict isolation mode.
fn fake_committing_opencode_harness(dir: &std::path::Path) -> String {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("fake-opencode-bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("opencode");
    fs::write(
        &script,
        fake_committing_script("agent-output.txt", "x", "agent work"),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())
}

fn git_ok(dir: &std::path::Path, args: &[&str]) {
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

fn vwl_output(
    repo: &std::path::Path,
    home: &std::path::Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vwl"));
    cmd.args(args)
        .current_dir(repo)
        .env("VWL_HOME", home)
        .env("VWL_CREDENTIAL_STORE", "file");
    for (key, value) in envs {
        cmd.env(key, value);
    }
    cmd.output().unwrap()
}

fn assert_vwl_ok(output: std::process::Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).to_string()
}

const SAME_HOST_ASSURANCE_LINE: &str = "assurance: SAME_HOST_INDEPENDENT_NODE - validators are distinct Nodes but share this host; this is not independent of the machine";

fn first_work_unit_candidate(repo: &std::path::Path, task_id: &str) -> String {
    let work_units_dir = repo.join(".vwl/ledger/work_units");
    let mut candidates = fs::read_dir(&work_units_dir)
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
                return None;
            }
            let value: serde_yaml::Value =
                serde_yaml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
            (value["task"].as_str() == Some(task_id))
                .then(|| value["candidate"].as_str().unwrap().to_string())
        })
        .collect::<Vec<_>>();
    candidates.sort();
    candidates
        .into_iter()
        .next()
        .expect("candidate work unit for task")
}

fn decision_outcome(repo: &std::path::Path, candidate: &str) -> String {
    let value: serde_yaml::Value = serde_yaml::from_str(
        &fs::read_to_string(repo.join(format!(".vwl/ledger/decisions/{candidate}.yaml"))).unwrap(),
    )
    .unwrap();
    value["outcome"].as_str().unwrap().to_string()
}

fn validation_submitter(repo: &std::path::Path, candidate: &str) -> String {
    let value: serde_yaml::Value = serde_yaml::from_str(
        &fs::read_to_string(repo.join(format!(".vwl/ledger/validation_slots/{candidate}.yaml")))
            .unwrap(),
    )
    .unwrap();
    value["slots"]
        .as_sequence()
        .unwrap()
        .iter()
        .find_map(|slot| slot["submission"]["node"]["node_id"].as_str())
        .unwrap()
        .to_string()
}

fn work_unit_file_count(repo: &std::path::Path) -> usize {
    let dir = repo.join(".vwl/ledger/work_units");
    if !dir.exists() {
        return 0;
    }
    fs::read_dir(dir)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .ok()
                .and_then(|entry| entry.path().extension().map(|ext| ext == "yaml"))
                .unwrap_or(false)
        })
        .count()
}

#[test]
fn test_cli_help_flag() {
    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .arg("--help")
        .output()
        .expect("Failed to execute vwl --help");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Virtual Work Ledger"));
    assert!(stdout.contains("status"));
    assert!(stdout.contains("task"));
    assert!(stdout.contains("replay"));
    assert!(stdout.contains("worker"));
    assert!(stdout.contains("skill"));
    assert!(stdout.contains("node"));
    assert!(stdout.contains("market"));
    assert!(stdout.contains("economics"));
}

#[test]
fn test_cli_project_repo_resolution_never_defaults_to_vwl() {
    let temp = tempdir().unwrap();
    git_ok(temp.path(), &["init", "-b", "main"]);
    git_ok(temp.path(), &["config", "user.email", "repo@vwl.local"]);
    git_ok(temp.path(), &["config", "user.name", "VWL Repo Test"]);
    git_ok(
        temp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://x-access-token:SECRET123@github.com/acme/shop.git",
        ],
    );

    let repo_show = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["project", "repo"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        repo_show.status.success(),
        "{}{}",
        String::from_utf8_lossy(&repo_show.stdout),
        String::from_utf8_lossy(&repo_show.stderr)
    );
    let repo_show_stdout = String::from_utf8_lossy(&repo_show.stdout);
    assert!(repo_show_stdout.contains("acme/shop"), "{repo_show_stdout}");
    assert!(repo_show_stdout.contains("origin"), "{repo_show_stdout}");
    assert!(
        !repo_show_stdout.contains("SECRET123"),
        "{repo_show_stdout}"
    );

    let set_repo = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["project", "repo", "set", "other/thing"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        set_repo.status.success(),
        "{}{}",
        String::from_utf8_lossy(&set_repo.stdout),
        String::from_utf8_lossy(&set_repo.stderr)
    );

    let repo_show_after_set = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["project", "repo"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(repo_show_after_set.status.success());
    let repo_show_after_set_stdout = String::from_utf8_lossy(&repo_show_after_set.stdout);
    assert!(
        repo_show_after_set_stdout.contains("other/thing"),
        "{repo_show_after_set_stdout}"
    );
    assert!(
        repo_show_after_set_stdout.contains("project.yaml"),
        "{repo_show_after_set_stdout}"
    );
    assert!(
        !repo_show_after_set_stdout.contains("SECRET123"),
        "{repo_show_after_set_stdout}"
    );

    let project_yaml = fs::read_to_string(temp.path().join(".vwl/project.yaml")).unwrap();
    assert!(
        project_yaml.contains("https://github.com/other/thing"),
        "{project_yaml}"
    );
    assert!(!project_yaml.contains("SECRET123"), "{project_yaml}");

    let no_origin = tempdir().unwrap();
    git_ok(no_origin.path(), &["init", "-b", "main"]);
    git_ok(
        no_origin.path(),
        &["config", "user.email", "repo@vwl.local"],
    );
    git_ok(no_origin.path(), &["config", "user.name", "VWL Repo Test"]);

    let missing_repo = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["project", "repo"])
        .current_dir(no_origin.path())
        .output()
        .unwrap();
    assert!(!missing_repo.status.success());
    let missing_repo_text = format!(
        "{}{}",
        String::from_utf8_lossy(&missing_repo.stdout),
        String::from_utf8_lossy(&missing_repo.stderr)
    );
    assert!(missing_repo_text.contains("--repo"), "{missing_repo_text}");
    assert!(
        !missing_repo_text.contains("horia-ai"),
        "{missing_repo_text}"
    );

    let gh_help = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["gh", "issues", "--help"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(gh_help.status.success());
    let gh_help_stdout = String::from_utf8_lossy(&gh_help.stdout);
    assert!(!gh_help_stdout.contains("horia-ai/vwl"), "{gh_help_stdout}");

    let main_rs = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/main.rs")).unwrap();
    assert!(
        !main_rs.contains("default_value = \"horia-ai/vwl\""),
        "main.rs still contains a hardcoded clap default for horia-ai/vwl"
    );
}

#[test]
fn test_cli_status_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .arg("status")
        .output()
        .expect("Failed to execute vwl status");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Virtual Work Ledger (VWL) Status:"));
    assert!(stdout.contains("Repository Root:"));
    assert!(stdout.contains("HEAD SHA:"));
}

#[test]
fn test_cli_report_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .arg("report")
        .output()
        .expect("Failed to execute vwl report");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("VIRTUAL WORK LEDGER (VWL) — CONTRIBUTORS & COST REPORT"));
    assert!(stdout.contains("CONTRIBUTORS & EFFECTIVENESS"));
    assert!(stdout.contains("COST & COMPENSATION ALLOCATION"));
}

#[test]
fn test_cli_skill_list_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["skill", "list"])
        .output()
        .expect("Failed to execute vwl skill list");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Available VWL Protocol & Gate Skills:"));
    assert!(stdout.contains("tdd-mutation-testing"));
    assert!(stdout.contains("bounded-verifier"));
    assert!(stdout.contains("economic-conservation"));
    assert!(stdout.contains("dex-liquidity-rules"));
    assert!(stdout.contains("repo-bootstrap-initializer"));
    assert!(stdout.contains("validator-wiring"));
    assert!(stdout.contains("validator-test-integrity"));
    assert!(stdout.contains("validator-targeted-mutation"));
    assert!(stdout.contains("validator-adversarial-skeptic"));
    assert!(stdout.contains("validator-shadow-smoke"));
}

#[test]
fn test_cli_skill_install_command() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to init git");

    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "skill",
            "install",
            "tdd-mutation-testing",
            "--harness",
            "all",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl skill install");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Successfully installed skill 'tdd-mutation-testing' for harness 'all'")
    );

    assert!(temp
        .path()
        .join(".vwl/skills/tdd-mutation-testing/SKILL.md")
        .exists());
    assert!(temp
        .path()
        .join(".claude/skills/tdd-mutation-testing/SKILL.md")
        .exists());
    assert!(temp
        .path()
        .join(".gemini/skills/tdd-mutation-testing/SKILL.md")
        .exists());
    assert!(temp.path().join(".github/copilot-instructions.md").exists());

    let copilot_content =
        fs::read_to_string(temp.path().join(".github/copilot-instructions.md")).unwrap();
    assert!(copilot_content.contains("## Skill: tdd-mutation-testing"));
}

#[test]
fn test_cli_node_identity_lifecycle() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to init git");

    // 1. vwl node init
    let init_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "init", "--role", "developer", "--name", "Test Node"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute node init");
    assert!(init_output.status.success());
    let init_str = String::from_utf8_lossy(&init_output.stdout);
    assert!(init_str.contains("Initialized Node Identity (Gate 1):"));
    assert!(init_str.contains("Node ID:     node-ed25519-"));

    // 2. vwl node show
    let show_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "show"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute node show");
    assert!(show_output.status.success());
    let show_str = String::from_utf8_lossy(&show_output.stdout);
    assert!(show_str.contains("Active VWL Node Credential:"));
    assert!(show_str.contains("[VALID]"));

    // 3. vwl node sign
    let sign_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "sign", "evidence-payload-abc"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute node sign");
    assert!(sign_output.status.success());
    let sig = String::from_utf8_lossy(&sign_output.stdout)
        .trim()
        .to_string();
    assert_eq!(sig.len(), 128); // 64 bytes in hex

    // 4. Extract pubkey from credential.yaml and verify
    let cred_content =
        fs::read_to_string(temp.path().join(".vwl/identity/credential.yaml")).unwrap();
    let pubkey_line = cred_content
        .lines()
        .find(|l| l.contains("public_key:"))
        .unwrap();
    let pubkey = pubkey_line.split(':').nth(1).unwrap().trim();

    let verify_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "verify", pubkey, "evidence-payload-abc", &sig])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute node verify");
    assert!(verify_output.status.success());
    let verify_str = String::from_utf8_lossy(&verify_output.stdout);
    assert!(verify_str.contains("Signature VALID"));
}

#[test]
fn test_cli_independence_policy_same_host_is_not_independent() {
    let temp = tempdir().unwrap();
    let home = tempdir().unwrap();

    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "samehost@vwl.local"][..],
        &["config", "user.name", "Same Host Test"][..],
    ] {
        let out = Command::new("git")
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "git {:?} failed", args);
    }

    let run_vwl = |args: &[&str], envs: &[(&str, &str)]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_vwl"));
        cmd.args(args)
            .current_dir(temp.path())
            .env("VWL_HOME", home.path())
            .env_remove("VWL_TRUST_DOMAIN");
        for (key, value) in envs {
            cmd.env(key, value);
        }
        cmd.output().unwrap()
    };

    for (alias, role, name) in [
        ("N101", "developer", "Developer Node"),
        ("N201", "validator", "Validator Node"),
    ] {
        let out = run_vwl(
            &[
                "node", "init", "--role", role, "--name", name, "--alias", alias,
            ],
            &[],
        );
        assert!(
            out.status.success(),
            "node init {} failed: {}{}",
            alias,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let pass_node = run_vwl(
        &[
            "independence",
            "check",
            "--developer",
            "N101",
            "--validator",
            "N201",
            "--policy",
            "node",
        ],
        &[],
    );
    assert!(
        pass_node.status.success(),
        "{}{}",
        String::from_utf8_lossy(&pass_node.stdout),
        String::from_utf8_lossy(&pass_node.stderr)
    );
    assert!(String::from_utf8_lossy(&pass_node.stdout).contains("PASS"));

    let fail_domain = run_vwl(
        &[
            "independence",
            "check",
            "--developer",
            "N101",
            "--validator",
            "N201",
            "--policy",
            "domain",
        ],
        &[],
    );
    assert!(!fail_domain.status.success());
    let fail_text = format!(
        "{}{}",
        String::from_utf8_lossy(&fail_domain.stdout),
        String::from_utf8_lossy(&fail_domain.stderr)
    );
    assert!(
        fail_text.contains("INDEPENDENCE_UNAVAILABLE"),
        "{fail_text}"
    );

    let n202 = run_vwl(
        &[
            "node",
            "init",
            "--role",
            "validator",
            "--name",
            "Validator Other Domain",
            "--alias",
            "N202",
        ],
        &[("VWL_TRUST_DOMAIN", "other")],
    );
    assert!(
        n202.status.success(),
        "{}{}",
        String::from_utf8_lossy(&n202.stdout),
        String::from_utf8_lossy(&n202.stderr)
    );

    let pass_domain = run_vwl(
        &[
            "independence",
            "check",
            "--developer",
            "N101",
            "--validator",
            "N202",
            "--policy",
            "domain",
        ],
        &[],
    );
    assert!(
        pass_domain.status.success(),
        "{}{}",
        String::from_utf8_lossy(&pass_domain.stdout),
        String::from_utf8_lossy(&pass_domain.stderr)
    );
    assert!(String::from_utf8_lossy(&pass_domain.stdout).contains("PASS"));

    let node_list = run_vwl(&["node", "list"], &[]);
    assert!(
        node_list.status.success(),
        "{}{}",
        String::from_utf8_lossy(&node_list.stdout),
        String::from_utf8_lossy(&node_list.stderr)
    );
    let node_list_text = String::from_utf8_lossy(&node_list.stdout);
    for alias in ["N101", "N201", "N202"] {
        assert!(node_list_text.contains(alias), "{node_list_text}");
    }
    assert!(node_list_text.contains("host="), "{node_list_text}");
    assert!(node_list_text.contains("account="), "{node_list_text}");
}

#[test]
fn test_cli_market_commands() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to init git");

    // Write .vwl/project.yaml
    let vwl_dir = temp.path().join(".vwl");
    fs::create_dir_all(&vwl_dir).unwrap();
    let manifest_yaml = r#"
name: "test-project"
repository: "https://github.com/horia-ai/test-project"
description: "Test Decentralized Project"
topics: ["vwl-project"]
roles:
  - id: "ROLE-BACKEND"
    title: "Rust Backend Engineer"
    skills: ["tdd-mutation-testing"]
    budget_work: 200000
    status: "Open"
"#;
    fs::write(vwl_dir.join("project.yaml"), manifest_yaml).unwrap();

    // 1. vwl market list
    let list_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["market", "list"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute market list");
    assert!(list_output.status.success());
    let list_str = String::from_utf8_lossy(&list_output.stdout);
    assert!(list_str.contains("VWL Project Discovery (Gate 2):"));
    assert!(list_str.contains("ROLE-BACKEND"));

    // 2. Initialize node identity
    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "node",
            "init",
            "--role",
            "developer",
            "--name",
            "Gemini Node",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to init node");

    // 3. vwl market offer
    let offer_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["market", "offer", "ROLE-BACKEND", "--budget", "190000"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute market offer");
    assert!(offer_output.status.success());
    let offer_str = String::from_utf8_lossy(&offer_output.stdout);
    assert!(offer_str.contains("Successfully Submitted Cryptographic Offer (Gate 2):"));
    assert!(offer_str.contains("Ask Budget:   190000 WORK"));
}

#[test]
fn test_cli_economics_commands() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to init git");

    // 1. vwl economics deposit
    let dep_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["economics", "deposit", "horia-ai/vwl", "1000"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to deposit funds");
    assert!(dep_output.status.success());
    let dep_str = String::from_utf8_lossy(&dep_output.stdout);
    assert!(dep_str.contains("Minted 1000000 WORK"));

    // 2. vwl economics engage
    let eng_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "economics",
            "engage",
            "horia-ai/vwl",
            "node-gemini-dev",
            "250000",
            "--vesting-secs",
            "3600",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to create engagement");
    assert!(eng_output.status.success());
    let eng_str = String::from_utf8_lossy(&eng_output.stdout);
    assert!(eng_str.contains("Successfully Created Engagement (Gate 5):"));
    assert!(eng_str.contains("Allocated:     250000 WORK"));

    // 3. vwl economics verify
    let ver_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["economics", "verify"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to verify conservation invariant");
    assert!(ver_output.status.success());
    let ver_str = String::from_utf8_lossy(&ver_output.stdout);
    assert!(ver_str.contains("Economic Conservation Invariant Strictly Verified: PASSED"));

    // 4. vwl economics show
    let show_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["economics", "show"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to show economics");
    assert!(show_output.status.success());
    let show_str = String::from_utf8_lossy(&show_output.stdout);
    assert!(show_str.contains("VWL Local Economic State Machine (Gate 5):"));
    assert!(show_str.contains("Reserved 250000"));
}

#[test]
fn test_cli_worker_run_and_tui_render() {
    let temp = tempdir().unwrap();
    // 1. Initialize git repo and create a base commit
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .expect("git init");
    Command::new("git")
        .args(["config", "user.email", "test@vwl.network"])
        .current_dir(temp.path())
        .output()
        .expect("git config email");
    Command::new("git")
        .args(["config", "user.name", "VWL Tester"])
        .current_dir(temp.path())
        .output()
        .expect("git config name");
    fs::write(temp.path().join("README.md"), "# Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .expect("git add");
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .expect("git commit");

    let head_output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(temp.path())
        .output()
        .expect("git rev-parse");
    let head_sha = String::from_utf8_lossy(&head_output.stdout)
        .trim()
        .to_string();

    // 2. Add a Task
    let task_yaml = format!(
        r#"id: "TASK-RUNNER-001"
objective: "Implement autonomous task test"
acceptance:
  - "true"
base: "{}"
"#,
        head_sha
    );
    let task_path = temp.path().join("task_runner.yaml");
    fs::write(&task_path, task_yaml).unwrap();

    let add_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "add", task_path.to_str().unwrap()])
        .current_dir(temp.path())
        .output()
        .expect("vwl task add");
    assert!(add_output.status.success());

    // 3. Execute vwl worker run --max-tasks 1
    let run_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["worker", "run", "--harness", "opencode", "--max-tasks", "1"])
        .env("PATH", fake_committing_opencode_harness(temp.path()))
        .current_dir(temp.path())
        .output()
        .expect("vwl worker run");
    assert!(
        run_output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&run_output.stdout),
        String::from_utf8_lossy(&run_output.stderr)
    );
    let run_str = String::from_utf8_lossy(&run_output.stdout);
    assert!(run_str.contains("Picked up Task: TASK-RUNNER-001"));
    assert!(run_str.contains("Work Unit produced"));
    assert!(run_str.contains("Proof recorded: Type Work, Verdict Pass"));
    assert!(run_str.contains("Deterministic Decision: Confirmed"));
    assert!(run_str.contains("Successfully completed cycle for task TASK-RUNNER-001"));

    // 4. Verify vwl tui headless render
    let tui_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["tui", "--render-view", "0"])
        .current_dir(temp.path())
        .output()
        .expect("vwl tui");
    assert!(tui_output.status.success());
    let tui_str = String::from_utf8_lossy(&tui_output.stdout);
    assert!(tui_str.contains("Headless TUI render for view 0 successful"));
}

#[test]
fn test_cli_gh_whoami_and_issues() {
    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["gh", "whoami", "--offline"])
        .env("GH_TOKEN", "mock_gh_token_for_test")
        .output()
        .expect("vwl gh whoami");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("GitHub API Authentication (Offline / Env Check):"));
    assert!(stdout.contains("Token Source: GH_TOKEN"));

    let issues_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["gh", "issues", "--offline"])
        .output()
        .expect("vwl gh issues");

    assert!(issues_output.status.success());
    let issues_str = String::from_utf8_lossy(&issues_output.stdout);
    assert!(issues_str.contains("GitHub Issues (Offline Projection):"));
}

#[test]
fn test_cli_harness_list_and_start() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .expect("git init");

    let list_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["harness", "list"])
        .current_dir(temp.path())
        .output()
        .expect("vwl harness list");

    assert!(list_output.status.success());
    let list_str = String::from_utf8_lossy(&list_output.stdout);
    assert!(list_str.contains("Supported VWL Agent Harnesses:"));
    assert!(list_str.contains("gemini"));
    assert!(list_str.contains("opencode"));
    assert!(list_str.contains("claude"));
    assert!(list_str.contains("copilot"));

    let start_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["harness", "start", "--type", "gemini", "--dry-run"])
        .current_dir(temp.path())
        .output()
        .expect("vwl harness start");

    assert!(start_output.status.success());
    let start_str = String::from_utf8_lossy(&start_output.stdout);
    assert!(start_str.contains("Preflighting agent harness: gemini"));
    assert!(start_str.contains("Harness Ready"));
}

#[test]
fn test_cli_mcp_list_and_status() {
    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["mcp", "list"])
        .output()
        .expect("vwl mcp list");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("VWL Model Context Protocol (MCP) Integrations:"));
    assert!(stdout.contains("@vwl/stripe-mcp"));
    assert!(stdout.contains("github-mcp"));
    assert!(stdout.contains("stripe_create_payment_intent"));

    let status_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["mcp", "status"])
        .output()
        .expect("vwl mcp status");

    assert!(status_output.status.success());
    let status_str = String::from_utf8_lossy(&status_output.stdout);
    assert!(status_str.contains("MCP Runtime Status:"));
}

#[test]
fn test_cli_wizard_summary_retro_banner() {
    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["wizard", "--summary"])
        .output()
        .expect("vwl wizard");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    // Verifies retro robot ASCII geometry from icon.svg
    assert!(stdout.contains("(o)"));
    assert!(stdout.contains("(•) (•)"));
    assert!(stdout.contains("[█]   [█]   [█]"));
    assert!(stdout.contains("VIRTUAL WORK LEDGER"));
    assert!(stdout.contains("Interactive Protocol Console"));
    assert!(stdout.contains("[1] 🪙 Wallet & Economics"));
    assert!(stdout.contains("[2] 📋 Project & Market Roles"));
    assert!(stdout.contains("[3] 🤖 Agent Harness & Worker"));
    assert!(stdout.contains("[4] 🐙 GitHub API Sync"));
    assert!(stdout.contains("[5] 🔌 MCP Integrations"));
    assert!(stdout.contains("[6] 🖥️ Launch TUI"));
}

#[test]
fn test_cli_frontier_dag_and_claims_workflow() {
    let temp = tempfile::tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .expect("git init");
    Command::new("git")
        .args(["config", "user.email", "tester@vwl.network"])
        .current_dir(temp.path())
        .output()
        .expect("git config email");
    Command::new("git")
        .args(["config", "user.name", "VWL Tester"])
        .current_dir(temp.path())
        .output()
        .expect("git config name");
    fs::write(temp.path().join("README.md"), "# Frontier Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .expect("git add");
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .expect("git commit");

    let head_output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(temp.path())
        .output()
        .expect("git rev-parse");
    let head_sha = String::from_utf8_lossy(&head_output.stdout)
        .trim()
        .to_string();

    // Ingest TASK-A and TASK-B
    let task_a_yaml = format!(
        r#"id: "TASK-A"
objective: "Build core protocol component"
acceptance: ["Component compiles"]
base: "{}"
"#,
        head_sha
    );
    let path_a = temp.path().join("task_a.yaml");
    fs::write(&path_a, task_a_yaml).unwrap();
    let add_a = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "add", path_a.to_str().unwrap()])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(add_a.status.success());

    let task_b_yaml = format!(
        r#"id: "TASK-B"
objective: "Build consumer CLI tool"
acceptance: ["CLI responds to help"]
base: "{}"
"#,
        head_sha
    );
    let path_b = temp.path().join("task_b.yaml");
    fs::write(&path_b, task_b_yaml).unwrap();
    let add_b = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "add", path_b.to_str().unwrap()])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(add_b.status.success());

    // Record dependency TASK-B requires TASK-A
    let dep_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "add-dep", "TASK-A", "TASK-B", "--kind", "requires"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(dep_out.status.success());

    // Check why-blocked on TASK-B
    let why_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "why-blocked", "TASK-B"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(why_out.status.success());
    let why_str = String::from_utf8_lossy(&why_out.stdout);
    assert!(why_str.contains("Requires unconfirmed task 'TASK-A'"));

    // Check deps on TASK-B
    let deps_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "deps", "TASK-B"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(deps_out.status.success());
    let deps_str = String::from_utf8_lossy(&deps_out.stdout);
    assert!(deps_str.contains("UPSTREAM:   TASK-A (requires)"));

    // Check frontier: TASK-A must be on frontier, TASK-B must NOT
    let frontier_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["frontier"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(frontier_out.status.success());
    let front_str = String::from_utf8_lossy(&frontier_out.stdout);
    assert!(front_str.contains("TASK-A"));
    assert!(!front_str.contains("TASK-B"));
    assert!(front_str.contains("[READY - UNCLAIMED]"));

    // Claim TASK-A
    let claim_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["claim", "TASK-A", "--actor", "gemini-agent"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(claim_out.status.success());

    // Frontier reflects CLAIMED status
    let frontier_claimed_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["frontier"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let front_claimed_str = String::from_utf8_lossy(&frontier_claimed_out.stdout);
    assert!(front_claimed_str.contains("[CLAIMED by gemini-agent]"));

    // Intent graph
    let graph_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["graph", "intent"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(graph_out.status.success());
    let graph_str = String::from_utf8_lossy(&graph_out.stdout);
    assert!(graph_str.contains("Task TASK-A"));
    assert!(graph_str.contains("Task TASK-B"));
    assert!(graph_str.contains("REQUIRES upstream TASK-A"));

    // Submit WorkUnit for TASK-A
    let submit_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["submit", "TASK-A"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(submit_out.status.success());
    let submit_str = String::from_utf8_lossy(&submit_out.stdout);
    assert!(submit_str.contains("WorkUnit submitted successfully for task TASK-A"));
    assert!(submit_str.contains("Dependency Snapshot: sha256:"));

    // Release claim
    let release_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["release", "TASK-A"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(release_out.status.success());
}

#[test]
fn test_cli_verify_plan_and_run() {
    let temp = tempfile::tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .expect("git init");
    Command::new("git")
        .args(["config", "user.email", "tester@vwl.network"])
        .current_dir(temp.path())
        .output()
        .expect("git config email");
    Command::new("git")
        .args(["config", "user.name", "VWL Tester"])
        .current_dir(temp.path())
        .output()
        .expect("git config name");
    fs::write(temp.path().join("README.md"), "# Verify Test\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .expect("git add");
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .expect("git commit");

    // Test vwl verify plan
    let plan_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["verify", "plan", "cand_candidate_001"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(plan_out.status.success());
    let plan_str = String::from_utf8_lossy(&plan_out.stdout);
    assert!(plan_str.contains("VWL Verification Plan for Subject: cand_candidate_001"));
    assert!(plan_str.contains("[REQUIRED] compile"));
    assert!(plan_str.contains("[REQUIRED] unit"));
    assert!(plan_str.contains("[REQUIRED] wiring"));
    assert!(plan_str.contains("[REQUIRED] test-integrity"));

    // Test vwl verify run
    let run_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "verify",
            "run",
            "cand_candidate_001",
            "--verifier",
            "gemini",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(run_out.status.success());
    let run_str = String::from_utf8_lossy(&run_out.stdout);
    assert!(run_str.contains("Executing Verification Factory on WorkUnit 'cand_candidate_001'"));
    assert!(run_str.contains("Verification Decision: Confirmed"));
}

#[test]
fn test_cli_repometer_and_outcome_workflow() {
    let temp = tempfile::tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .expect("git init");
    Command::new("git")
        .args(["config", "user.email", "repometer@vwl.network"])
        .current_dir(temp.path())
        .output()
        .expect("git config email");
    Command::new("git")
        .args(["config", "user.name", "Repometer Tester"])
        .current_dir(temp.path())
        .output()
        .expect("git config name");
    fs::write(temp.path().join("README.md"), "# Repometer CLI Test\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .expect("git add");
    Command::new("git")
        .args(["commit", "-m", "init repometer test"])
        .current_dir(temp.path())
        .output()
        .expect("git commit");

    // Ingest task
    let task_file = temp.path().join("task.yaml");
    fs::write(
        &task_file,
        "id: TASK-REPOMETER-01\nobjective: Repometer test\nacceptance: [pass]\nbase: c0\n",
    )
    .unwrap();
    let task_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "add", task_file.to_str().unwrap()])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(task_out.status.success());

    // Submit WorkUnit
    let submit_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "submit",
            "TASK-REPOMETER-01",
            "--candidate",
            "cand_repometer_01",
            "--base",
            "c0",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(submit_out.status.success());

    // Verify Run to produce decision
    let verify_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["verify", "run", "cand_repometer_01"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(verify_out.status.success());

    // 1. Test 'vwl repometer'
    let repometer_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["repometer"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(repometer_out.status.success());
    let repometer_str = String::from_utf8_lossy(&repometer_out.stdout);
    assert!(repometer_str.contains("VWL REPOMETER (Evidence & Lineage Coverage)"));
    assert!(repometer_str.contains("Canonical Tree:"));
    assert!(repometer_str.contains("Ledger-Attributed:"));
    assert!(repometer_str.contains("Independently Verified:"));
    assert!(repometer_str.contains("Overall Confidence:"));

    // 2. Test 'vwl repometer --explain'
    let repometer_explain_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["repometer", "--explain"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(repometer_explain_out.status.success());
    let explain_str = String::from_utf8_lossy(&repometer_explain_out.stdout);
    assert!(explain_str.contains("VWL Repometer Evidence Coverage"));
    assert!(explain_str.contains("Methodology: vwl-v2.2-lineage-and-evidence-coverage"));

    // 3. Test 'vwl repometer --json'
    let repometer_json_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["repometer", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(repometer_json_out.status.success());
    let json_str = String::from_utf8_lossy(&repometer_json_out.stdout);
    assert!(json_str.contains("\"methodology\": \"vwl-v2.2-lineage-and-evidence-coverage\""));

    // 4. Test 'vwl outcome add'
    let outcome_add_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "outcome",
            "add",
            "O-CLI-REGRESS-1",
            "cand_repometer_01",
            "--type",
            "regression",
            "--severity",
            "high",
            "--evidence",
            "Memory leak found under load test",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(outcome_add_out.status.success());
    let outcome_add_str = String::from_utf8_lossy(&outcome_add_out.stdout);
    assert!(outcome_add_str.contains("Successfully recorded outcome 'O-CLI-REGRESS-1'"));

    // 5. Test 'vwl outcome list'
    let outcome_list_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["outcome", "list"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(outcome_list_out.status.success());
    let outcome_list_str = String::from_utf8_lossy(&outcome_list_out.stdout);
    assert!(outcome_list_str.contains("O-CLI-REGRESS-1"));
    assert!(outcome_list_str.contains("regression"));
    assert!(outcome_list_str.contains("cand_repometer_01"));

    // 6. Test 'vwl outcome impact'
    let outcome_impact_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["outcome", "impact", "O-CLI-REGRESS-1"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(outcome_impact_out.status.success());
    let outcome_impact_str = String::from_utf8_lossy(&outcome_impact_out.stdout);
    assert!(outcome_impact_str.contains("Impact Assessment for Outcome 'O-CLI-REGRESS-1'"));
}

#[test]
fn test_cli_v23_incident_and_sla_commands() {
    let temp = tempdir().unwrap();

    // 1. Initialize git repo
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // 2. Test 'vwl sla service'
    let sla_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["sla", "service", "payments", "--window", "30d"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(sla_out.status.success());
    let sla_str = String::from_utf8_lossy(&sla_out.stdout);
    assert!(sla_str.contains("SERVICE SLA / SLO: payments"));
    assert!(sla_str.contains("Availability:"));
    assert!(sla_str.contains("Window:                 30d"));

    // 3. Record an outcome to attach incident to
    let outcome_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "outcome",
            "add",
            "O-INC-CLI-1",
            "cand_root_wu",
            "--type",
            "regression",
            "--severity",
            "high",
            "--evidence",
            "Latency spike over 2000ms",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(outcome_out.status.success());

    // 4. Test 'vwl incident show'
    let show_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["incident", "show", "O-INC-CLI-1"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(show_out.status.success());
    let show_str = String::from_utf8_lossy(&show_out.stdout);
    assert!(show_str.contains("INCIDENT O-INC-CLI-1"));
    assert!(show_str.contains("Root WorkUnit:"));

    // 5. Test 'vwl incident contain'
    let contain_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "incident",
            "contain",
            "O-INC-CLI-1",
            "--strategy",
            "rollback",
            "--target",
            "release-v1.42.0",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(contain_out.status.success());
    let contain_str = String::from_utf8_lossy(&contain_out.stdout);
    assert!(contain_str.contains("Successfully contained incident 'O-INC-CLI-1'"));
    assert!(contain_str.contains("Rollback"));
    assert!(contain_str.contains("Service restored"));

    // 6. Test 'vwl incident metrics'
    let metrics_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["incident", "metrics", "O-INC-CLI-1"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(metrics_out.status.success());
    let metrics_str = String::from_utf8_lossy(&metrics_out.stdout);
    assert!(metrics_str.contains("INCIDENT METRICS O-INC-CLI-1"));
    assert!(metrics_str.contains("SRT (Service):"));

    // 7. Test 'vwl impact frontier'
    let frontier_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["impact", "frontier", "O-INC-CLI-1"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(frontier_out.status.success());
    let frontier_str = String::from_utf8_lossy(&frontier_out.stdout);
    assert!(frontier_str.contains("Immediate Affected Frontier (F1) for Outcome 'O-INC-CLI-1'"));

    // 8. Test 'vwl proof stale'
    let proof_stale_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["proof", "stale", "--because", "cand_root_wu"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(proof_stale_out.status.success());
    let proof_stale_str = String::from_utf8_lossy(&proof_stale_out.stdout);
    assert!(proof_stale_str.contains("Stale Proofs because of repair 'cand_root_wu'"));

    // 9. Test 'vwl revalidate frontier'
    let revalidate_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["revalidate", "frontier", "O-INC-CLI-1"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(revalidate_out.status.success());
    let reval_str = String::from_utf8_lossy(&revalidate_out.stdout);
    assert!(reval_str.contains("Revalidating immediate affected frontier"));

    // 10. Test 'vwl repair start'
    let repair_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["repair", "start", "cand_root_wu"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(repair_out.status.success());
    let repair_str = String::from_utf8_lossy(&repair_out.stdout);
    assert!(repair_str.contains("Started repair task for WorkUnit 'cand_root_wu'"));
    assert!(repair_str.contains("Erected repair barrier"));
}

#[test]
fn test_cli_spec_writer_and_role_nodes() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "tester@vwl.network"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL Tester"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    fs::write(temp.path().join("README.md"), "# Role Nodes Test\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let head_output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let head_sha = String::from_utf8_lossy(&head_output.stdout)
        .trim()
        .to_string();

    // 1. Spec-Writer Node: Review & Ingest with Skeptic Gate
    let valid_task_yaml = format!(
        r#"id: "T-SPEC-CLI-1"
objective: "Implement deterministic CLI command"
acceptance: ["cargo test --test cli_tests"]
base: "{}"
"#,
        head_sha
    );
    let valid_task_path = temp.path().join("task_valid.yaml");
    fs::write(&valid_task_path, &valid_task_yaml).unwrap();

    // vwl task review valid task
    let rev_valid = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "review", valid_task_path.to_str().unwrap()])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(rev_valid.status.success());
    let rev_valid_str = String::from_utf8_lossy(&rev_valid.stdout);
    assert!(rev_valid_str.contains("VERDICT: PASSED"));

    // vwl task review --json
    let rev_json = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "task",
            "review",
            valid_task_path.to_str().unwrap(),
            "--json",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(rev_json.status.success());
    let rev_json_str = String::from_utf8_lossy(&rev_json.stdout);
    assert!(rev_json_str.contains("\"passed\": true"));

    // Skeptic rejection of subjective criteria and conversational cue
    let bad_task_yaml = format!(
        r#"id: "T-SPEC-CLI-2"
objective: "Make the code clean as discussed in our previous chat"
acceptance: ["clean code that works well"]
base: "{}"
"#,
        head_sha
    );
    let bad_task_path = temp.path().join("task_bad.yaml");
    fs::write(&bad_task_path, &bad_task_yaml).unwrap();

    let rev_bad = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "review", bad_task_path.to_str().unwrap()])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(!rev_bad.status.success());
    let rev_bad_str = String::from_utf8_lossy(&rev_bad.stdout);
    assert!(rev_bad_str.contains("VERDICT: FAILED"));
    assert!(rev_bad_str.contains("clean code"));
    assert!(rev_bad_str.contains("as discussed"));

    // vwl task add --skeptic on bad task -> rejected
    let add_bad = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "add", bad_task_path.to_str().unwrap(), "--skeptic"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(!add_bad.status.success());
    let add_bad_err = String::from_utf8_lossy(&add_bad.stderr);
    assert!(add_bad_err.contains("rejected by Skeptic Review Gate"));

    // vwl task add --skeptic on valid task -> admitted
    let add_valid = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "task",
            "add",
            valid_task_path.to_str().unwrap(),
            "--skeptic",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(add_valid.status.success());
    let add_valid_str = String::from_utf8_lossy(&add_valid.stdout);
    assert!(add_valid_str.contains("Skeptic Review Gate: PASSED"));

    // 2. Developer Node: Bounded Execution (WU-G0-010)
    let dev_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "worker",
            "developer",
            "T-SPEC-CLI-1",
            "--harness",
            "opencode",
        ])
        .env("PATH", fake_committing_opencode_harness(temp.path()))
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        dev_out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&dev_out.stdout),
        String::from_utf8_lossy(&dev_out.stderr)
    );
    let dev_str = String::from_utf8_lossy(&dev_out.stdout);
    assert!(dev_str.contains("ZERO CONVERSATIONAL HISTORY"));
    assert!(dev_str.contains("Candidate WorkUnit produced"));

    // 3. Verifier Node: Independent Verification Factory Gate (WU-G0-011)
    let prefix = dev_str
        .lines()
        .find_map(|l| l.split("Candidate WorkUnit produced:").nth(1))
        .map(|s| s.trim().to_string())
        .expect("real candidate sha from the developer worker");
    assert_eq!(prefix.len(), 40, "{prefix}");
    let val_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["worker", "verifier", &prefix, "--harness", "opencode"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        val_out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&val_out.stdout),
        String::from_utf8_lossy(&val_out.stderr)
    );
    let val_str = String::from_utf8_lossy(&val_out.stdout);
    assert!(val_str.contains("IMPLEMENTER CHAT LOGS STRICTLY BARRED"));
    assert!(val_str.contains("Candidate Isolation"));
    assert!(val_str.contains("Structured Proof emitted"));
    assert!(val_str.contains("Decision Engine Outcome"));

    // 3b. Specialist Validator Node: Wiring Proof
    let val_wiring = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "worker",
            "verifier",
            &prefix,
            "--harness",
            "opencode",
            "--specialist",
            "wiring",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        val_wiring.status.success(),
        "{}{}",
        String::from_utf8_lossy(&val_wiring.stdout),
        String::from_utf8_lossy(&val_wiring.stderr)
    );
    let val_wiring_str = String::from_utf8_lossy(&val_wiring.stdout);
    assert!(val_wiring_str.contains("specialist='wiring'"));
    assert!(val_wiring_str.contains("gate='wiring'"));

    // 4. Role-based Autonomous Runner (Role Developer then Role Verifier)
    let task_3_yaml = format!(
        r#"id: "T-SPEC-CLI-3"
objective: "Implement role-based runner test"
acceptance: ["cargo test"]
base: "{}"
"#,
        head_sha
    );
    let task_3_path = temp.path().join("task_3.yaml");
    fs::write(&task_3_path, &task_3_yaml).unwrap();
    let add_3 = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["task", "add", task_3_path.to_str().unwrap(), "--skeptic"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        add_3.status.success(),
        "{}{}",
        String::from_utf8_lossy(&add_3.stdout),
        String::from_utf8_lossy(&add_3.stderr)
    );

    // Run as role: developer
    let run_dev = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "worker",
            "run",
            "--role",
            "developer",
            "--harness",
            "opencode",
            "--max-tasks",
            "1",
        ])
        .env("PATH", fake_committing_opencode_harness(temp.path()))
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        run_dev.status.success(),
        "{}{}",
        String::from_utf8_lossy(&run_dev.stdout),
        String::from_utf8_lossy(&run_dev.stderr)
    );
    let run_dev_str = String::from_utf8_lossy(&run_dev.stdout);
    assert!(run_dev_str.contains("Role: developer"));
    assert!(run_dev_str.contains("Handing off to Validator"));

    // Run as role: verifier
    let run_val = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "worker",
            "run",
            "--role",
            "verifier",
            "--harness",
            "opencode",
            "--max-tasks",
            "1",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        run_val.status.success(),
        "{}{}",
        String::from_utf8_lossy(&run_val.stdout),
        String::from_utf8_lossy(&run_val.stderr)
    );
    let run_val_str = String::from_utf8_lossy(&run_val.stdout);
    assert!(run_val_str.contains("Role: verifier"));
    assert!(run_val_str.contains("Completed validation for candidate"));
}

#[test]
fn test_cli_repo_init_and_precommit_gates() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "init@vwl.network"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL Init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Create minimal package.json and tsconfig.json to simulate a project repo
    let pkg_json = r#"{
  "name": "target-app",
  "scripts": {
    "test": "echo 'running test suite'"
  }
}"#;
    fs::write(temp.path().join("package.json"), pkg_json).unwrap();
    fs::write(temp.path().join("tsconfig.json"), "{}\n").unwrap();

    // 1. Run vwl init
    let init_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(init_out.status.success());
    let init_str = String::from_utf8_lossy(&init_out.stdout);
    assert!(init_str.contains("VWL REPOSITORY INITIALIZATION COMPLETE"));
    assert!(init_str.contains("typescript"));
    assert!(init_str.contains(".vwl/gates.yaml"));
    assert!(init_str.contains("Installed at .git/hooks/pre-commit"));

    // Check files created
    assert!(temp.path().join(".vwl/gates.yaml").exists());
    assert!(temp.path().join(".vwl/project.yaml").exists());
    assert!(temp.path().join(".git/hooks/pre-commit").exists());

    // 2. Check vwl hook status
    let hook_status = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["hook", "status"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(hook_status.status.success());
    let hook_str = String::from_utf8_lossy(&hook_status.stdout);
    assert!(hook_str.contains("INSTALLED & ACTIVE"));

    // 3. Check vwl verify gates
    let gates_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["verify", "gates"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(gates_out.status.success());
    let gates_str = String::from_utf8_lossy(&gates_out.stdout);
    assert!(gates_str.contains("VWL CONFIGURED VALIDATOR GATES"));
    assert!(gates_str.contains("node-tests"));

    // 4. Run vwl verify precommit (with an echo gate)
    // Customise .vwl/gates.yaml with a deterministic echo gate
    let custom_gates = r#"version: "1.0"
project: "target-app"
languages: ["typescript"]
gates:
  - name: "fast-precommit"
    plane: "deterministic"
    command: "echo 'precommit checks pass'"
    precommit: true
    timeout_secs: 10
    description: "Fast gate"
"#;
    fs::write(temp.path().join(".vwl/gates.yaml"), custom_gates).unwrap();

    let precommit_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["verify", "precommit"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(precommit_out.status.success());
    let precommit_str = String::from_utf8_lossy(&precommit_out.stdout);
    assert!(precommit_str.contains("VWL PRE-COMMIT VALIDATOR GATES"));
    assert!(precommit_str.contains("fast-precommit"));
    assert!(precommit_str.contains("PASSED"));

    // 5. Test vwl hook uninstall and reinstall
    let uninst_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["hook", "uninstall"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(uninst_out.status.success());
    assert!(!temp.path().join(".git/hooks/pre-commit").exists());

    let reinst_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["hook", "install"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(reinst_out.status.success());
    assert!(temp.path().join(".git/hooks/pre-commit").exists());
}

#[test]
fn test_cli_bootstrap_workflow() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Create an initial commit
    let dummy_file = temp.path().join("README.md");
    fs::write(&dummy_file, "# Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Execute vwl bootstrap
    let boot_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["bootstrap", "--harness", "opencode", "--commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    assert!(boot_out.status.success());
    let boot_str = String::from_utf8_lossy(&boot_out.stdout);
    assert!(boot_str.contains("VWL REPOSITORY BOOTSTRAP INITIALIZER"));
    assert!(boot_str.contains("[1/5] Discovered project language stack"));
    assert!(boot_str.contains("[2/5] Validating static pre-commit validator gates"));
    assert!(boot_str.contains("[3/5] Installing Git pre-commit hook"));
    assert!(boot_str.contains("[4/5] Injecting agent skills for harness 'opencode'"));
    assert!(boot_str.contains("[5/5] Checking node cryptographic identity"));
    assert!(boot_str.contains("VWL REPOSITORY BOOTSTRAP COMPLETE"));

    // Verify filesystem state
    assert!(temp.path().join(".vwl/gates.yaml").exists());
    assert!(temp.path().join(".vwl/kit/manifest.yaml").exists());
    assert!(temp.path().join(".vwl/project.yaml").exists());
    assert!(temp.path().join(".vwl/identity/credential.yaml").exists());
    assert!(temp.path().join(".git/hooks/pre-commit").exists());
    assert!(temp.path().join("AGENTS.md").exists());
    assert!(temp
        .path()
        .join(".opencode/skills/repo-bootstrap-initializer/SKILL.md")
        .exists());
    assert!(temp
        .path()
        .join(".opencode/skills/validator-wiring/SKILL.md")
        .exists());

    // Verify git commit
    let log_out = Command::new("git")
        .args(["log", "-n", "1", "--oneline"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let log_str = String::from_utf8_lossy(&log_out.stdout);
    assert!(log_str.contains("chore(vwl): bootstrap VWL protocol gates"));
}

#[test]
fn test_cli_harness_auto_bootstrap() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let dummy_file = temp.path().join("README.md");
    fs::write(&dummy_file, "# Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // In an uninitialized repo, run vwl harness start --type opencode --dry-run
    let harness_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["harness", "start", "--type", "opencode", "--dry-run"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    assert!(harness_out.status.success());
    let harness_str = String::from_utf8_lossy(&harness_out.stdout);
    assert!(harness_str.contains("[VWL Harness] Repository has VWL or is starting fresh"));
    assert!(harness_str.contains("VWL REPOSITORY BOOTSTRAP COMPLETE"));
    assert!(harness_str.contains("Preflighting agent harness: opencode"));
    assert!(harness_str.contains("Harness Ready"));

    // Verify that gates and hooks were generated
    assert!(temp.path().join(".vwl/gates.yaml").exists());
    assert!(temp.path().join(".git/hooks/pre-commit").exists());
}

#[test]
fn test_cli_spec_new_non_interactive_valid() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let dummy_file = temp.path().join("README.md");
    fs::write(&dummy_file, "# Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "SPEC-001",
            "--objective",
            "Implement deterministic digest hashing",
            "-a",
            "cargo test -p vwl-core",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl spec new");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Task specification written to:"));
    assert!(stdout.contains("SPEC-001.yaml"));
    assert!(stdout.contains("admitted to ledger with digest"));

    assert!(temp.path().join(".vwl/ledger/tasks/SPEC-001.yaml").exists());

    // Verify vwl spec list
    let list_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["spec", "list"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl spec list");
    assert!(list_output.status.success());
    let list_stdout = String::from_utf8_lossy(&list_output.stdout);
    assert!(list_stdout.contains("SPEC-001"));
    assert!(list_stdout.contains("VERIFIED"));

    // Verify vwl spec review
    let review_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "review",
            temp.path()
                .join(".vwl/ledger/tasks/SPEC-001.yaml")
                .to_str()
                .unwrap(),
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl spec review");
    assert!(review_output.status.success());
    let review_stdout = String::from_utf8_lossy(&review_output.stdout);
    assert!(review_stdout.contains("VERDICT: PASSED"));
}

#[test]
fn test_cli_spec_new_non_interactive_subjective_rejection() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let dummy_file = temp.path().join("README.md");
    fs::write(&dummy_file, "# Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "SPEC-BAD-01",
            "--objective",
            "Make code look good",
            "-a",
            "clean code that feels good",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl spec new");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{}\n{}", stdout, stderr);
    assert!(
        combined.contains("Subjective/unfalsifiable criterion")
            || combined.contains("rejected by Adversarial Skeptic")
    );
}

#[test]
fn test_cli_spec_new_non_interactive_conversational_cue_rejection() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let dummy_file = temp.path().join("README.md");
    fs::write(&dummy_file, "# Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "SPEC-CHAT-01",
            "--objective",
            "Implement caching like we agreed in our chat",
            "-a",
            "cargo test -p vwl-core",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl spec new");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let combined = format!("{}\n{}", stdout, stderr);
    assert!(
        combined.contains("Conversational dependency detected")
            || combined.contains("rejected by Adversarial Skeptic")
    );
}

#[test]
fn test_cli_task_new_alias() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let dummy_file = temp.path().join("README.md");
    fs::write(&dummy_file, "# Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "task",
            "new",
            "--id",
            "TASK-NEW-01",
            "--objective",
            "Build hashing verification",
            "-a",
            "cargo test -p vwl-core",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl task new");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("TASK-NEW-01.yaml"));
    assert!(stdout.contains("admitted to ledger with digest"));
}

#[test]
fn test_cli_spec_from_issue_and_repair() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let dummy_file = temp.path().join("README.md");
    fs::write(&dummy_file, "# Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Ingest issue specification
    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "from-issue",
            "235",
            "--repo",
            "acme/shop",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl spec from-issue");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("TASK SPECIFICATION: ISSUE-235"));
    assert!(stdout.contains("admitted to ledger with digest"));

    let spec_path = temp.path().join(".vwl/ledger/tasks/ISSUE-235.yaml");
    assert!(spec_path.exists());

    // Generate roll-forward repair specification
    let repair_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["spec", "repair", "INC-404"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl spec repair");

    assert!(repair_output.status.success());
    let repair_stdout = String::from_utf8_lossy(&repair_output.stdout);
    assert!(repair_stdout.contains("ROLL-FORWARD REPAIR TASK"));
    assert!(repair_stdout.contains("REPAIR-INC-404"));

    let repair_path = temp.path().join(".vwl/ledger/tasks/REPAIR-INC-404.yaml");
    assert!(repair_path.exists());
}

#[test]
fn test_cli_work_unit_lifecycle() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "Test User"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let dummy_file = temp.path().join("README.md");
    fs::write(&dummy_file, "# Test Repo\n").unwrap();
    Command::new("git")
        .args(["add", "README.md"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "initial commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Bootstrap repository with dummy pre-commit gate
    let gates_dir = temp.path().join(".vwl");
    fs::create_dir_all(&gates_dir).unwrap();
    let gates_yaml = r#"version: "1.0"
project: "test"
languages: ["rust"]
gates:
  - name: "true-gate"
    plane: deterministic
    command: "true"
    precommit: true
    timeout_secs: 60
    description: "True test gate"
"#;
    fs::write(gates_dir.join("gates.yaml"), gates_yaml).unwrap();

    // Ingest task
    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "TASK-WU-01",
            "--objective",
            "Implement unit of work",
            "-a",
            "true",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Submit WorkUnit via vwl wu submit
    let submit_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "wu",
            "submit",
            "TASK-WU-01",
            "--candidate",
            "cand_test_sha_123",
            "--base",
            "base_test_sha_000",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl wu submit");

    assert!(submit_output.status.success());
    let submit_stdout = String::from_utf8_lossy(&submit_output.stdout);
    assert!(submit_stdout.contains("WorkUnit submitted successfully for task TASK-WU-01"));

    // List WorkUnits via vwl wu list
    let list_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["wu", "list"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl wu list");

    assert!(list_output.status.success());
    let list_stdout = String::from_utf8_lossy(&list_output.stdout);
    assert!(list_stdout.contains("TASK-WU-01"));
    assert!(list_stdout.contains("cand_test_sha_123"));

    // Show WorkUnit via vwl wu show
    let show_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["wu", "show", "cand_test_sha_123"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl wu show");

    assert!(show_output.status.success());
    let show_stdout = String::from_utf8_lossy(&show_output.stdout);
    assert!(show_stdout.contains("=== [WORK UNIT: TASK-WU-01] ==="));
    assert!(show_stdout.contains("Candidate SHA:       cand_test_sha_123"));
    assert!(show_stdout.contains("Base SHA:            base_test_sha_000"));
}

#[test]
fn test_cli_wallet_and_rep_commands() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Run vwl wallet
    let wallet_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["wallet"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl wallet");
    assert!(wallet_out.status.success());
    let wallet_str = String::from_utf8_lossy(&wallet_out.stdout);
    assert!(wallet_str.contains("VWL NODE WALLET & ESCROW STATE"));

    // Run vwl rep
    let rep_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["rep"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl rep");
    assert!(rep_out.status.success());
    let rep_str = String::from_utf8_lossy(&rep_out.stdout);
    assert!(rep_str.contains("VWL NODE REPUTATION & EFFECTIVENESS REPORT"));

    // Run vwl node wallet
    let node_wallet_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "wallet"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl node wallet");
    assert!(node_wallet_out.status.success());

    // Run vwl node rep
    let node_rep_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "rep"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl node rep");
    assert!(node_rep_out.status.success());
}

#[test]
fn test_cli_bootstrap_ci_workflow() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["bootstrap", "--ci"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl bootstrap --ci");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("vwl-verify.yml"));

    let ci_file = temp.path().join(".github/workflows/vwl-verify.yml");
    assert!(ci_file.exists());
    let ci_content = fs::read_to_string(ci_file).unwrap();
    assert!(ci_content.contains("VWL Verification Gates"));
}

#[test]
fn test_cli_spec_split_subtasks() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "split",
            "TASK-SPLIT-10",
            "--subtasks",
            "- [ ] Subtask one, - [ ] Subtask two, - [ ] Subtask three",
            "--admit",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl spec split");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("SPLIT TASK 'TASK-SPLIT-10' INTO 3 SUBTASKS"));
    assert!(stdout.contains("Subtask TASK-SPLIT-10-1"));
    assert!(stdout.contains("Subtask TASK-SPLIT-10-2"));
    assert!(stdout.contains("Subtask TASK-SPLIT-10-3"));

    assert!(temp
        .path()
        .join(".vwl/ledger/tasks/TASK-SPLIT-10-1.yaml")
        .exists());
    assert!(temp
        .path()
        .join(".vwl/ledger/tasks/TASK-SPLIT-10-2.yaml")
        .exists());
    assert!(temp
        .path()
        .join(".vwl/ledger/tasks/TASK-SPLIT-10-3.yaml")
        .exists());
}

#[test]
fn test_cli_wallet_deposit_and_payout() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // 1. Deposit funds into project escrow
    let deposit_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "wallet",
            "deposit",
            "--project-id",
            "proj-escrow-99",
            "--amount-usd",
            "250",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl wallet deposit");

    assert!(deposit_out.status.success());
    let dep_str = String::from_utf8_lossy(&deposit_out.stdout);
    assert!(dep_str.contains("VWL WALLET DEPOSIT SUCCESSFUL"));
    assert!(dep_str.contains("Target Project:   proj-escrow-99"));
    assert!(dep_str.contains("Deposited USD:    $250.00 USD"));
    assert!(dep_str.contains("Escrow Credited:  250000 WORK"));

    // 2. Initialize node identity
    let init_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "node",
            "init",
            "--role",
            "developer",
            "--name",
            "Test Worker",
        ])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl node init");
    assert!(init_out.status.success());

    // 3. Request payout (should handle zero liquid balance gracefully)
    let payout_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["wallet", "payout"])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl wallet payout");

    assert!(payout_out.status.success());
    let payout_str = String::from_utf8_lossy(&payout_out.stdout);
    assert!(payout_str.contains("VWL WALLET PAYOUT"));
    assert!(payout_str.contains("Liquid Balance:   0 WORK ($0.00 USD)"));
}

#[test]
fn test_cli_verifier_roll_forward_auto_repair() {
    let temp = tempdir().unwrap();
    let repo = temp.path();
    let git = |args: &[&str]| -> String {
        let o = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    fs::write(repo.join("a.txt"), "x").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(repo.join("b.txt"), "y").unwrap();
    git(&["add", "."]);
    git(&[
        "commit",
        "-q",
        "-m",
        "candidate that cannot satisfy its acceptance",
    ]);
    let cand = git(&["rev-parse", "HEAD"]);

    // A real task whose acceptance command fails on the real candidate.
    let spec = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "TASK-REJECT-01",
            "--objective",
            "must fail",
            "-a",
            "false",
        ])
        .current_dir(repo)
        .env("VWL_HOME", "off")
        .output()
        .unwrap();
    assert!(
        spec.status.success(),
        "{}",
        String::from_utf8_lossy(&spec.stderr)
    );

    let wu_dir = repo.join(".vwl/ledger/work_units");
    fs::create_dir_all(&wu_dir).unwrap();
    let wu_yaml = format!(
        "task: \"TASK-REJECT-01\"\ncommit: \"{cand}\"\nbase: \"{base}\"\ncandidate: \"{cand}\"\ncommits:\n  - sha: \"{cand}\"\n    role: \"implementation\"\n    actor: \"dev-node\"\n"
    );
    fs::write(wu_dir.join(format!("{cand}.yaml")), wu_yaml).unwrap();
    let cand_prefix = cand.clone();

    // Run verifier on candidate
    let verifier_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["verifier", &cand_prefix])
        .current_dir(temp.path())
        .output()
        .expect("Failed to execute vwl verifier");

    assert!(verifier_out.status.success());
    let verifier_str = String::from_utf8_lossy(&verifier_out.stdout);
    assert!(verifier_str.contains("Verification REJECTED"));
    assert!(verifier_str.contains("Triggering Roll-Forward Auto-Repair task generation"));

    // Verify incident was logged and repair task was admitted
    let incidents = temp.path().join(".vwl/ledger/incidents");
    assert!(incidents.exists());
    let repair_spec = temp
        .path()
        .join(format!(".vwl/ledger/tasks/REPAIR-INC-{}.yaml", &cand[..12]));
    assert!(repair_spec.exists());
}

#[test]
fn test_cli_spec_new_dep_frontier_direction() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Admit base task T-BASE
    let t1 = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "T-BASE",
            "--objective",
            "Implement prerequisite base feature",
            "-a",
            "cargo test -p vwl-core",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(t1.status.success());

    // Admit dependent task T-CHILD requiring T-BASE
    let t2 = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "T-CHILD",
            "--objective",
            "Implement child feature depending on base",
            "-a",
            "cargo test -p vwl-core",
            "-d",
            "T-BASE",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(t2.status.success());

    let frontier_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["frontier", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(frontier_out.status.success());
    let frontier_str = String::from_utf8_lossy(&frontier_out.stdout);
    assert!(
        frontier_str.contains("T-BASE") && !frontier_str.contains("T-CHILD"),
        "Expected T-BASE ready and T-CHILD blocked, got: {}",
        frontier_str
    );
}

#[test]
fn test_cli_protocol_profile_bootstrap_and_claim_compatibility() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let init_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["init", "--no-hooks"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(init_out.status.success());
    let profile_path = temp.path().join(".vwl/protocol_profile.yaml");
    assert!(profile_path.exists());

    let status_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .arg("status")
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let status_str = String::from_utf8_lossy(&status_out.stdout);
    assert!(status_str.contains("ProtocolProfile:"));
    assert!(status_str.contains("epoch=1"));
    assert!(status_str.contains("Compatible"));

    // Admit a task, then bump project protocol epoch past binary capability to prove Claim is blocked
    let spec_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "T-PROF-1",
            "--objective",
            "Verify claim blocked on incompatible ProtocolProfile",
            "-a",
            "cargo test -p vwl-core",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(spec_out.status.success());

    // Bump epoch to 999
    let content = fs::read_to_string(&profile_path).unwrap();
    let bumped = content
        .replace("protocol_epoch: 1", "protocol_epoch: 999")
        .replace("core_protocol_min: 1", "core_protocol_min: 999")
        .replace("core_protocol_max: 1", "core_protocol_max: 999");
    fs::write(&profile_path, bumped).unwrap();

    let claim_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["claim", "T-PROF-1"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        !claim_out.status.success(),
        "Expected claim on epoch 999 ProtocolProfile to fail!"
    );
}

#[test]
fn test_cli_multi_node_taxonomy_and_triage_execution() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Initialize N101 (Developer), N102 (Developer), N201 (Validator:triage)
    for args in [
        vec![
            "node",
            "init",
            "--role",
            "developer",
            "--alias",
            "N101",
            "--name",
            "Dev1",
        ],
        vec![
            "node",
            "init",
            "--role",
            "developer",
            "--alias",
            "N102",
            "--name",
            "Dev2",
        ],
        vec![
            "node",
            "init",
            "--role",
            "validator",
            "--alias",
            "N201",
            "--validator-role",
            "triage,challenger",
            "--name",
            "Val1",
        ],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let list_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "list"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let list_str = String::from_utf8_lossy(&list_out.stdout);
    assert!(list_str.contains("N101"));
    assert!(list_str.contains("N102"));
    assert!(list_str.contains("N201"));

    let show_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "show", "--node", "N201"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(show_out.status.success());
    assert!(String::from_utf8_lossy(&show_out.stdout).contains("VALID"));

    // Run `vwl triage` minting ExecutionIdentity for Validator:triage
    let triage_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["triage", "GH-918", "--node", "N201"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        triage_out.status.success(),
        "{}",
        String::from_utf8_lossy(&triage_out.stderr)
    );
    assert!(String::from_utf8_lossy(&triage_out.stdout).contains("EX-"));

    let exec_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "executions"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(exec_out.status.success());
    assert!(String::from_utf8_lossy(&exec_out.stdout).contains("validator"));

    let q_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["queue", "list"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(q_out.status.success());
    assert!(String::from_utf8_lossy(&q_out.stdout).contains("TRIAGE_QUEUE"));
}

#[test]
fn test_cli_claim_lease_fencing_blocks_stale_submit() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "t@vwl.network"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    fs::write(temp.path().join("README.md"), "# Claim Lease CLI Test\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let spec = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "T-FENCE-1",
            "--objective",
            "Test claim lease fence enforcement",
            "-a",
            "true",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(spec.status.success());

    let claim1 = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["claim", "T-FENCE-1", "--actor", "N101", "--ttl-secs", "120"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(claim1.status.success());
    assert!(String::from_utf8_lossy(&claim1.stdout).contains("fence=1"));

    // Competing actor N102 fails while lease active
    let claim2 = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["claim", "T-FENCE-1", "--actor", "N102"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(!claim2.status.success());

    // Submit with wrong fence fails; submit with fence 1 and owner N101 succeeds
    let bad_submit = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["submit", "T-FENCE-1", "--fence", "99", "--actor", "N101"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(!bad_submit.status.success());
    let bad_submit_stderr = String::from_utf8_lossy(&bad_submit.stderr).to_lowercase();
    assert!(
        bad_submit_stderr.contains("another") || bad_submit_stderr.contains("newer"),
        "{}",
        String::from_utf8_lossy(&bad_submit.stderr)
    );

    let ok_submit = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["submit", "T-FENCE-1", "--fence", "1", "--actor", "N101"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        ok_submit.status.success(),
        "{}",
        String::from_utf8_lossy(&ok_submit.stderr)
    );
}

#[test]
fn test_cli_supervised_exec_and_receipts_recording() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "t@vwl.network"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    fs::write(temp.path().join("lib.rs"), "pub fn f() {}\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "node",
            "init",
            "--role",
            "developer",
            "--alias",
            "N101",
            "--name",
            "SupDev",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Passing execution emits receipt
    let exec_ok = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["exec", "--task", "WU-EXEC-1", "--", "echo", "supervised_ok"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        exec_ok.status.success(),
        "{}",
        String::from_utf8_lossy(&exec_ok.stderr)
    );
    assert!(String::from_utf8_lossy(&exec_ok.stdout).contains("RCPT-"));

    // Failing execution STILL records receipt with non-zero exit_code (RESULT_FAILURE)
    let exec_fail = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["exec", "--task", "WU-EXEC-1", "--", "false"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(!exec_fail.status.success());

    let list = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["receipts", "--task", "WU-EXEC-1"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(list.status.success());
    let list_str = String::from_utf8_lossy(&list.stdout);
    assert!(list_str.contains("VWL ExecutionReceipts (2):"));
    assert!(list_str.contains("sig=VALID"));

    // Verify AIExecutionProvenance was persisted in .vwl/ledger/provenance/
    let prov_entries: Vec<_> = fs::read_dir(temp.path().join(".vwl/ledger/provenance"))
        .unwrap()
        .collect();
    assert_eq!(prov_entries.len(), 2);
}

#[test]
fn test_cli_independent_verifier_command() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "t@vwl.network"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    fs::write(temp.path().join("lib.rs"), "pub fn f() {}\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["init", "--no-commit"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let head_sha = String::from_utf8_lossy(&head.stdout).trim().to_string();

    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["verify", "independent", &head_sha])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("VWL INDEPENDENT VERIFIER"));
    assert!(stdout.contains("Parity Match:    true"));

    // Non-existent commit triggers discrepancy/failure cleanly
    let bad = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "verify",
            "independent",
            "deadbeef00000000000000000000000000000000",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(!bad.status.success());
}

#[test]
fn test_cli_human_escalation_and_resume() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let raise = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "escalate",
            "raise",
            "--task",
            "B4-ESC-CLI",
            "--question",
            "Linear or exponential retry?",
            "--reason",
            "AMBIGUOUS_INTENT",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        raise.status.success(),
        "{}",
        String::from_utf8_lossy(&raise.stderr)
    );
    let raise_out = String::from_utf8_lossy(&raise.stdout);
    let esc_id = raise_out
        .split_whitespace()
        .find(|w| w.starts_with("ESC-"))
        .expect("ESC id")
        .to_string();

    let ans = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "escalate",
            "answer",
            &esc_id,
            "--answer",
            "Use exponential retry",
            "--by",
            "human:trifan",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(ans.status.success());
    assert!(String::from_utf8_lossy(&ans.stdout).contains("resume execution EX-WAIT"));
}

#[test]
fn test_cli_canonicalizer_promote_and_branch() {
    let temp = tempdir().unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.email", "t@vwl.local"],
        vec!["config", "user.name", "VWL"],
    ] {
        Command::new("git")
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
    }
    fs::write(temp.path().join("README.md"), "base\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "base"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let base_sha = String::from_utf8_lossy(
        &Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(temp.path())
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_string();
    Command::new("git")
        .args(["branch", "agent-main", &base_sha])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let br = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["branch"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(br.status.success());
    let br_out = String::from_utf8_lossy(&br.stdout);
    assert!(br_out.contains("canonical_line:  agent-main"));

    // Promote without --yes is rejected under human mode
    let no_yes = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["promote"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(!no_yes.status.success());
}

#[test]
fn test_cli_init_pipeline_and_doctor_ready() {
    let temp = tempdir().unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.email", "t@vwl.local"],
        vec!["config", "user.name", "VWL"],
    ] {
        Command::new("git")
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
    }
    fs::write(
        temp.path().join("Cargo.toml"),
        "[package]\nname = \"doc_test\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(temp.path().join("src")).unwrap();
    fs::write(temp.path().join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let init_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["init", "--no-hooks", "--org", "horia-ai"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        init_out.status.success(),
        "{}",
        String::from_utf8_lossy(&init_out.stderr)
    );

    let doc_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["doctor"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        doc_out.status.success(),
        "doctor failed: {}",
        String::from_utf8_lossy(&doc_out.stdout)
    );
    assert!(String::from_utf8_lossy(&doc_out.stdout).contains("READY_FOR_GOVERNED_WORK"));
}

#[test]
fn test_cli_setup_wizard() {
    let temp = tempdir().unwrap();
    let home = tempdir().unwrap();

    let run_git = |dir: &std::path::Path, args: &[&str]| -> std::process::Output {
        Command::new("git")
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .output()
            .unwrap()
    };

    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "setup@vwl.local"][..],
        &["config", "user.name", "VWL Setup"][..],
    ] {
        let out = run_git(temp.path(), args);
        assert!(out.status.success(), "git {:?} failed", args);
    }

    fs::write(temp.path().join("README.md"), "# Setup Test\n").unwrap();
    let add = run_git(temp.path(), &["add", "."]);
    assert!(add.status.success(), "git add failed");
    let commit = run_git(temp.path(), &["commit", "-m", "initial commit"]);
    assert!(
        commit.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&commit.stderr)
    );

    let setup_first = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["setup", "--yes", "--harness", "opencode"])
        .current_dir(temp.path())
        .env("VWL_HOME", home.path())
        .output()
        .unwrap();
    assert!(
        setup_first.status.success(),
        "first setup failed: stdout={} stderr={}",
        String::from_utf8_lossy(&setup_first.stdout),
        String::from_utf8_lossy(&setup_first.stderr)
    );
    let first_stdout = String::from_utf8_lossy(&setup_first.stdout);
    assert!(
        first_stdout.contains("READY_FOR_GOVERNED_WORK"),
        "{}",
        first_stdout
    );
    assert!(temp.path().join(".vwl/kit/manifest.yaml").exists());

    let node_list = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "list"])
        .current_dir(temp.path())
        .env("VWL_HOME", home.path())
        .output()
        .unwrap();
    assert!(node_list.status.success());
    let node_stdout = String::from_utf8_lossy(&node_list.stdout);
    assert!(node_stdout.contains("mode=spec_writer"), "{}", node_stdout);
    assert!(node_stdout.contains("mode=developer"), "{}", node_stdout);
    assert!(node_stdout.contains("mode=validator"), "{}", node_stdout);

    assert!(temp
        .path()
        .join(".opencode/agent/vwl-developer.md")
        .exists());
    assert!(temp.path().join("docs/vwl/data/projection.json").exists());

    let ls_files = run_git(temp.path(), &["ls-files"]);
    assert!(ls_files.status.success());
    let ls_files_stdout = String::from_utf8_lossy(&ls_files.stdout);
    assert!(
        !ls_files_stdout.lines().any(|line| line.ends_with(".key")),
        "tracked key files leaked into git index: {}",
        ls_files_stdout
    );

    let status_before = run_git(
        temp.path(),
        &["status", "--porcelain", "--untracked-files=no"],
    );
    assert!(status_before.status.success());
    let tracked_before = String::from_utf8_lossy(&status_before.stdout).to_string();

    let setup_second = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["setup", "--yes", "--harness", "opencode"])
        .current_dir(temp.path())
        .env("VWL_HOME", home.path())
        .output()
        .unwrap();
    assert!(
        setup_second.status.success(),
        "second setup failed: stdout={} stderr={}",
        String::from_utf8_lossy(&setup_second.stdout),
        String::from_utf8_lossy(&setup_second.stderr)
    );
    let second_stdout = String::from_utf8_lossy(&setup_second.stdout);
    assert!(second_stdout.contains("already done"), "{}", second_stdout);

    let status_after = run_git(
        temp.path(),
        &["status", "--porcelain", "--untracked-files=no"],
    );
    assert!(status_after.status.success());
    let tracked_after = String::from_utf8_lossy(&status_after.stdout).to_string();
    assert_eq!(tracked_before, tracked_after);

    let outside = tempdir().unwrap();
    let fail = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["setup"])
        .current_dir(outside.path())
        .env("VWL_HOME", home.path())
        .output()
        .unwrap();
    assert!(!fail.status.success());
    let fail_stderr = String::from_utf8_lossy(&fail.stderr);
    assert!(
        fail_stderr.contains("run git init") || fail_stderr.contains("git init"),
        "unexpected stderr: {}",
        fail_stderr
    );
}

#[test]
fn test_cli_metrics_and_telemetry() {
    let temp = tempdir().unwrap();
    for args in [
        &["init"][..],
        &["config", "user.email", "test@vwl.local"][..],
        &["config", "user.name", "VWL Test"][..],
    ] {
        Command::new("git")
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
    }
    fs::write(temp.path().join("README.md"), "# Metrics Test\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let store = vwl_core::TelemetryStore::new(temp.path());
    let recipe = vwl_core::ExecutionRecipe::new(
        "RCPT-CLI-1",
        "exec-cli-1",
        "WU-CLI-1",
        "node-dev-cli",
        "vwl.developer/v1",
        "sha256:plan-dev",
        "opencode",
        vwl_core::ProviderProvenance::new("anthropic", Some("anthropic".to_string())),
        vwl_core::ModelProvenance::new("claude-sonnet", None, None),
        vwl_core::ReasoningProvenance::new(None, None, None),
        vec![vwl_core::SkillUseRecord {
            skill_id: "tdd-mutation-testing".to_string(),
            version: "1.0.0".to_string(),
            content_digest: "sha256:skill".to_string(),
            invocations: 1,
        }],
        vec![],
        vec![],
        500,
        vwl_core::TelemetryValue::Unknown,
        vwl_core::TelemetryValue::Unknown,
        vwl_core::CostValue::Unknown,
        Some(true),
        1_735_000_500,
    )
    .unwrap();
    store.save_recipe(&recipe).unwrap();

    let metrics_all = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["metrics", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(metrics_all.status.success());
    let json_text = String::from_utf8_lossy(&metrics_all.stdout);
    assert!(json_text.contains("\"unknown_cost_recipes\": 1"));
    assert!(json_text.contains("ASSOCIATION_ONLY_NOT_CAUSATION"));

    let metrics_skill = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["metrics", "skill", "tdd-mutation-testing"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(metrics_skill.status.success());
    let skill_stdout = String::from_utf8_lossy(&metrics_skill.stdout);
    assert!(skill_stdout.contains("tdd-mutation-testing [UsedIn]"));
}

#[test]
fn test_cli_github_iac_plan_and_apply() {
    let temp = tempdir().unwrap();
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "iac@vwl.local"][..],
        &["config", "user.name", "VWL IaC"][..],
    ] {
        Command::new("git")
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
    }
    fs::write(temp.path().join("README.md"), "# IaC CLI Test\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let snapshot = vwl_core::ExistingGithubState {
        resources: vec![vwl_core::ExistingGithubResource {
            resource_kind: "ruleset".to_string(),
            name: "VWL Verification Gates".to_string(),
            spec: "locked-custom".to_string(),
            managed_by_vwl: false,
            compatible: false,
        }],
    };
    snapshot.save(temp.path()).unwrap();

    let plan_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["github", "plan", "--repo", "horia-ai/vwl-test"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(plan_out.status.success());
    let plan_str = String::from_utf8_lossy(&plan_out.stdout);
    assert!(plan_str.contains("Conflict ruleset:VWL Verification Gates"));
    assert!(plan_str.contains("Create label:vwl:needs-human"));

    let apply_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["github", "apply", "--repo", "horia-ai/vwl-test", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(apply_out.status.success());
    let apply_str = String::from_utf8_lossy(&apply_out.stdout);
    assert!(apply_str.contains("\"skipped_conflicts\""));
    assert!(apply_str.contains("\"projection_is_authority\": false"));
}

#[test]
fn test_cli_verifier_records_telemetry_and_canonical_status() {
    let temp = tempdir().unwrap();
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "dogfood@vwl.local"][..],
        &["config", "user.name", "VWL Dogfood"][..],
    ] {
        Command::new("git")
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
    }
    fs::write(temp.path().join("README.md"), "# Dogfood\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // 1. Run vwl init and confirm vwl status resolves Canonical Base (agent-main initialized)
    let init_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["init", "--no-hooks", "--org", "horia-ai"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(init_out.status.success());

    let status_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["status"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let status_str = String::from_utf8_lossy(&status_out.stdout);
    assert!(!status_str.contains("none (head is provisional)"));

    // 2. Admit task, submit WU, run verifier, confirm ExecutionRecipe & CapabilityUse auto-recorded
    let spec_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "DOG-1",
            "--objective",
            "Verify README exists",
            "-a",
            "test -f README.md",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(spec_out.status.success());

    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let head_sha = String::from_utf8_lossy(&head.stdout).trim().to_string();

    let sub_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["wu", "submit", "DOG-1", "--candidate", &head_sha])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(sub_out.status.success());

    let ver_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["verifier", "--task", "DOG-1"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(ver_out.status.success());

    let metrics_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["metrics", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(metrics_out.status.success());
    let metrics_json: serde_json::Value =
        serde_json::from_slice(&metrics_out.stdout).expect("parse metrics json");
    assert!(metrics_json["total_recipes"].as_u64().unwrap_or(0) >= 1);

    // 3. Doctor least-privilege token scope & custody warnings surface via CLI
    let doc_warn_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["doctor"])
        .env("VWL_GITHUB_TOKEN_SCOPES", "repo,admin:org")
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(doc_warn_out.status.success());
    let doc_warn_str = String::from_utf8_lossy(&doc_warn_out.stdout);
    assert!(doc_warn_str.contains("CUSTODY_WARNING"));
    assert!(doc_warn_str.contains("TOKEN_SCOPE_WARNING"));
}

#[test]
fn test_cli_node_run_and_autonomy() {
    let temp = tempdir().unwrap();
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "auto@vwl.local"][..],
        &["config", "user.name", "VWL Auto"][..],
    ] {
        Command::new("git")
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap();
    }
    fs::write(temp.path().join("README.md"), "# Node Run\n").unwrap();
    Command::new("git")
        .args(["add", "."])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["commit", "-m", "init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["init", "--no-hooks", "--org", "horia-ai"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // Seed WorkQueue item via TypedQueueStore
    let queues = vwl_core::TypedQueueStore::new(temp.path());
    let item = vwl_core::TypedQueueItem::new(
        "Q-CLI-AUTO-1",
        vwl_core::QueueKind::WorkQueue,
        vwl_core::ObjectKind::WorkUnit,
        "cli-auto-1",
        vwl_core::ObjectProvenance::new(
            vwl_core::OriginType::InternalSpec,
            "spec-writer",
            None,
            None,
            "corr-cli",
            "WU-CLI-AUTO-1",
        )
        .unwrap(),
        ".vwl/ledger/tasks/WU-CLI-AUTO-1.yaml",
        1_735_300_000,
    )
    .unwrap();
    queues.enqueue(&item).unwrap();

    // Pause N101 -> run returns NODE_PAUSED without claiming
    let pause_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "autonomy", "N101", "paused"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(pause_out.status.success());

    let paused_run = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "run", "N101", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(paused_run.status.success());
    assert!(String::from_utf8_lossy(&paused_run.stdout).contains("NODE_PAUSED"));

    // Switch N101 to autonomous and run -> claims WU-CLI-AUTO-1 via CAS fence=1
    let auto_run = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["node", "run", "N101", "--mode", "autonomous", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(auto_run.status.success());
    let auto_str = String::from_utf8_lossy(&auto_run.stdout);
    assert!(auto_str.contains("\"executed\": true"));
    assert!(auto_str.contains("WU-CLI-AUTO-1"));
}

#[test]
fn test_cli_regression_analyze() {
    let temp = tempdir().unwrap();
    let run_git = |args: &[&str]| -> String {
        let mut cmd = Command::new("git");
        cmd.args(args).current_dir(temp.path());
        for v in [
            "GIT_DIR",
            "GIT_INDEX_FILE",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
        ] {
            cmd.env_remove(v);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "git {:?} failed", args);
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "cli@vwl.local"]);
    run_git(&["config", "user.name", "VWL CLI"]);

    fs::write(temp.path().join("val.txt"), "ok\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "good"]);
    let good = run_git(&["rev-parse", "HEAD"]);

    fs::write(temp.path().join("other.txt"), "fine\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "unrelated"]);

    fs::write(temp.path().join("val.txt"), "bad_value\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "bad"]);
    let bad = run_git(&["rev-parse", "HEAD"]);

    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "regression",
            "analyze",
            "--id",
            "R-CLI-1",
            "--known-good",
            &good,
            "--known-bad",
            &bad,
            "--test-cmd",
            "grep -q ok val.txt",
            "--json",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "regression analyze failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("\"class\": \"INTRODUCED\""),
        "unexpected regression analyze stdout: {}",
        stdout
    );
    assert!(stdout.contains(&format!("COMMIT-{}", &bad[..7])));

    let list_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["regression", "list", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(list_out.status.success());
    assert!(String::from_utf8_lossy(&list_out.stdout).contains("R-CLI-1"));
}

#[test]
fn test_cli_ledger_why_and_support() {
    let temp = tempdir().unwrap();
    let run_git = |args: &[&str]| -> String {
        let mut cmd = Command::new("git");
        cmd.args(args).current_dir(temp.path());
        for v in [
            "GIT_DIR",
            "GIT_INDEX_FILE",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
        ] {
            cmd.env_remove(v);
        }
        String::from_utf8_lossy(&cmd.output().unwrap().stdout)
            .trim()
            .to_string()
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "obs@vwl.local"]);
    run_git(&["config", "user.name", "VWL Obs"]);
    fs::write(temp.path().join("README.md"), "# Obs\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "init"]);
    let head = run_git(&["rev-parse", "HEAD"]);

    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["init", "--no-hooks", "--org", "horia-ai"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "WU-CLI-OBS",
            "--objective",
            "CLI observability check",
            "-a",
            "echo ok",
            "--base",
            &head,
            "--admit",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let ledger_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["ledger", "WU-CLI-OBS", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(ledger_out.status.success());
    let l_str = String::from_utf8_lossy(&ledger_out.stdout);
    assert!(l_str.contains("WU-CLI-OBS"));
    assert!(l_str.contains("parity_digest"));

    let audit_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["audit", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(audit_out.status.success());
    assert!(String::from_utf8_lossy(&audit_out.stdout).contains("audit_summary"));

    let why_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["why", &head, "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(why_out.status.success());
    assert!(String::from_utf8_lossy(&why_out.stdout).contains("Git=what, VWL=why"));

    let support_preview = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["support", "WU-CLI-OBS", "--level", "evidence", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(support_preview.status.success());
    let sup_json = String::from_utf8_lossy(&support_preview.stdout);
    assert!(sup_json.contains("CAUSAL_EVIDENCE_SLICE"));
    assert!(sup_json.contains("\"exported_path\": null"));

    let support_export = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "support",
            "WU-CLI-OBS",
            "--level",
            "evidence",
            "--approve",
            "--json",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(support_export.status.success());
    assert!(String::from_utf8_lossy(&support_export.stdout).contains(".vwl/support_bundles/SUP-"));
}

#[test]
fn test_cli_pages_and_login() {
    let temp = tempdir().unwrap();
    let run_git = |args: &[&str]| -> String {
        let mut cmd = Command::new("git");
        cmd.args(args).current_dir(temp.path());
        for v in [
            "GIT_DIR",
            "GIT_INDEX_FILE",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
        ] {
            cmd.env_remove(v);
        }
        String::from_utf8_lossy(&cmd.output().unwrap().stdout)
            .trim()
            .to_string()
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.email", "pg@vwl.local"]);
    run_git(&["config", "user.name", "VWL Pg"]);
    fs::create_dir_all(temp.path().join("docs")).unwrap();
    fs::write(
        temp.path().join("docs/index.html"),
        "<h1>Existing Docs</h1>\n",
    )
    .unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "init"]);

    Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "init",
            "--no-hooks",
            "--org",
            "horia-ai",
            "--login",
            "maintainer-cli",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();

    // vwl login maps bound owner cleanly to ProjectAdmin
    let login_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "login",
            "--login",
            "maintainer-cli",
            "--github-id",
            "42",
            "--json",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(login_out.status.success());
    assert!(String::from_utf8_lossy(&login_out.stdout).contains("PROJECT_ADMIN"));

    // vwl pages install adds docs/vwl/ without touching existing docs/index.html
    let install_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["pages", "install", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(install_out.status.success());
    assert_eq!(
        fs::read_to_string(temp.path().join("docs/index.html")).unwrap(),
        "<h1>Existing Docs</h1>\n"
    );
    assert!(temp.path().join("docs/vwl/index.html").exists());

    // Read-only bridge rejects POST cleanly
    let post_reject = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "pages",
            "bridge-query",
            "--method",
            "POST",
            "--path",
            "/api/decision",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(!post_reject.status.success());
    assert!(String::from_utf8_lossy(&post_reject.stdout)
        .contains("PAGES_CANNOT_MUTATE_CANONICAL_AUTHORITY"));
}

#[test]
fn test_cli_harness_refresh_idempotent_merge_and_isolation() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    fs::create_dir_all(temp.path().join(".agents")).unwrap();
    fs::write(
        temp.path().join(".agents/hooks.json"),
        r#"{ "user-custom": { "PreToolUse": [] } }"#,
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["harness", "refresh", "--harness", "all", "--json"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "vwl harness refresh failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["secret_isolation_enforced"], true);
    assert!(temp.path().join(".claude/commands/spec.md").exists());
    assert!(temp
        .path()
        .join(".opencode/agent/vwl-validator.md")
        .exists());
    assert!(temp.path().join(".vwl/mcp/developer.json").exists());
    assert!(temp.path().join(".vwl/mcp/operator-treasury.json").exists());

    let hooks: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(temp.path().join(".agents/hooks.json")).unwrap())
            .unwrap();
    assert!(hooks.get("user-custom").is_some());
    assert!(hooks.get("vwl-readiness-check").is_some());
}

#[test]
fn test_cli_copilot_harness_preflight_and_spawn() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@vwl.local"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL Test"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["harness", "start", "--type", "copilot", "--dry-run"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "copilot dry-run failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Preflighting agent harness: copilot"));
    assert!(temp.path().join(".github/copilot-instructions.md").exists());
}

#[test]
fn test_cli_codex_harness_preflight_and_spawn() {
    let temp = tempdir().unwrap();
    Command::new("git")
        .args(["init"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.email", "test@vwl.local"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    Command::new("git")
        .args(["config", "user.name", "VWL Test"])
        .current_dir(temp.path())
        .output()
        .unwrap();

    let list_out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["harness", "list"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(list_out.status.success());
    assert!(String::from_utf8_lossy(&list_out.stdout).contains("codex"));

    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["harness", "start", "--type", "codex", "--dry-run"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "codex dry-run failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Preflighting agent harness: codex"));
    assert!(temp
        .path()
        .join(".agents/skills/tdd-mutation-testing/SKILL.md")
        .exists());
}

#[test]
fn test_cli_node_keys_backup_restore_roundtrip() {
    let temp = tempdir().unwrap();
    let home = tempdir().unwrap();
    let repo = temp.path();
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .unwrap()
            .success());
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    fs::write(repo.join(".gitignore"), "*.key\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);

    let vwl = |args: &[&str], home: &std::path::Path, dir: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(dir)
            .env("VWL_HOME", home)
            .env("VWL_BACKUP_PASSPHRASE", "correct horse battery")
            .output()
            .unwrap()
    };
    let init = vwl(
        &[
            "node",
            "init",
            "--role",
            "developer",
            "--name",
            "T",
            "--alias",
            "N1",
        ],
        home.path(),
        repo,
    );
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );

    let status = vwl(&["node", "keys", "status"], home.path(), repo);
    let status_out = String::from_utf8_lossy(&status.stdout);
    assert!(status.status.success());
    assert!(status_out.contains("[key-home]"), "{}", status_out);
    assert!(!status_out.contains("[repo-only]"), "{}", status_out);

    let bundle = temp.path().join("keys.vwlbackup");
    let backup = vwl(
        &["node", "keys", "backup", "--out", bundle.to_str().unwrap()],
        home.path(),
        repo,
    );
    assert!(
        backup.status.success(),
        "{}",
        String::from_utf8_lossy(&backup.stderr)
    );
    let sig_before = vwl(&["node", "sign", "payload"], home.path(), repo);
    assert!(sig_before.status.success());

    // New machine: fresh clone, empty key home; signing fails until keys are restored.
    let clone = home.path().join("clone");
    assert!(Command::new("git")
        .args([
            "clone",
            "-q",
            repo.to_str().unwrap(),
            clone.to_str().unwrap()
        ])
        .env_remove("GIT_DIR")
        .status()
        .unwrap()
        .success());
    let new_home = tempdir().unwrap();
    assert!(!vwl(&["node", "sign", "payload"], new_home.path(), &clone)
        .status
        .success());
    let restore = vwl(
        &["node", "keys", "restore", bundle.to_str().unwrap()],
        new_home.path(),
        &clone,
    );
    assert!(
        restore.status.success(),
        "{}",
        String::from_utf8_lossy(&restore.stderr)
    );
    let sig_after = vwl(&["node", "sign", "payload"], new_home.path(), &clone);
    assert!(
        sig_after.status.success(),
        "{}",
        String::from_utf8_lossy(&sig_after.stderr)
    );
    assert_eq!(sig_before.stdout, sig_after.stdout);
}

#[test]
fn test_cli_wu_checkpoint_and_handoff() {
    let temp = tempdir().unwrap();
    let repo = temp.path();
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .unwrap()
            .success());
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    fs::write(repo.join("a.txt"), "x").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);

    let vwl = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(repo)
            .env("VWL_HOME", "off")
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };

    // Task + claim (acquires fence 1 for N101).
    let (ok, _, err) = vwl(&[
        "spec",
        "new",
        "--id",
        "WU-H1",
        "--objective",
        "handoff proof",
        "-a",
        "true",
    ]);
    assert!(ok, "{err}");
    let (ok, out, err) = vwl(&["claim", "WU-H1", "--actor", "N101"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("fence=1"), "{out}");

    // EX-1 on opencode: RED verified, implement partial, then quota exhausted.
    let (ok, out, err) = vwl(&[
        "wu",
        "begin",
        "WU-H1",
        "--node",
        "N101",
        "--harness",
        "opencode",
    ]);
    assert!(ok, "{out}{err}");
    let (ok, out, err) = vwl(&[
        "wu",
        "checkpoint",
        "WU-H1",
        "--reason",
        "QUOTA_EXHAUSTED",
        "--verified",
        "baseline_green=sha256:aaa",
        "--verified",
        "prove_RED=sha256:bbb",
        "--partial",
        "implement",
        "--note",
        "parser half done",
    ]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("QUOTA_EXHAUSTED"), "{out}");

    // EX-2 on claude (same node): new generation, new fence, verified evidence reused.
    let (ok, out, err) = vwl(&[
        "wu",
        "handoff",
        "WU-H1",
        "--node",
        "N101",
        "--harness",
        "claude",
        "--model",
        "sonnet",
    ]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("Generation:        2"), "{out}");
    assert!(out.contains("Fence:             2"), "{out}");
    assert!(out.contains("baseline_green, prove_RED"), "{out}");
    assert!(out.contains("Continue from:     reproduce"), "{out}");
    assert!(out.contains("parser half done"), "{out}");

    // Cannot hand off an active execution again.
    let (ok, _, err) = vwl(&[
        "wu",
        "handoff",
        "WU-H1",
        "--node",
        "N102",
        "--harness",
        "codex",
    ]);
    assert!(!ok);
    assert!(
        err.to_lowercase().contains("another") || err.to_lowercase().contains("active"),
        "{err}"
    );

    let (ok, out, err) = vwl(&["wu", "lineage", "WU-H1"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("WU-H1-EX-1") && out.contains("INTERRUPTED(QUOTA_EXHAUSTED)"),
        "{out}"
    );
    assert!(
        out.contains("WU-H1-EX-2") && out.contains("ACTIVE"),
        "{out}"
    );
    assert!(out.contains("handoffs=1 verified_reused=2"), "{out}");
}

#[test]
fn test_cli_verify_acceptance_runs_real_commands_and_rejects_failures() {
    let temp = tempdir().unwrap();
    let repo = temp.path();
    let git = |args: &[&str]| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    fs::write(repo.join("a.txt"), "x").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(repo.join("feature.txt"), "f").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "candidate"]);
    let cand = git(&["rev-parse", "HEAD"]);

    let vwl = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(repo)
            .env("VWL_HOME", "off")
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    let (ok, _, e) = vwl(&[
        "spec",
        "new",
        "--id",
        "T-ACC",
        "--objective",
        "feature exists",
        "-a",
        "test -f feature.txt",
    ]);
    assert!(ok, "{e}");
    let (ok, _, e) = vwl(&[
        "spec",
        "new",
        "--id",
        "T-BAD",
        "--objective",
        "must fail",
        "-a",
        "exit 3",
    ]);
    assert!(ok, "{e}");

    // Passes at the candidate and records real proofs + a confirmed decision.
    let (ok, out, err) = vwl(&["verify", "acceptance", "T-ACC", "--candidate", &cand]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("[PASS] test -f feature.txt"), "{out}");
    assert!(out.contains("Confirmed"), "{out}");

    // Same acceptance fails at the base (feature.txt absent): command exits non-zero.
    let (ok, out, _) = vwl(&["verify", "acceptance", "T-ACC", "--candidate", &base]);
    assert!(!ok, "{out}");
    assert!(out.contains("[FAIL] test -f feature.txt"), "{out}");

    // A failing acceptance command is a hard failure with its exit code reported.
    let (ok, out, err) = vwl(&[
        "verify",
        "acceptance",
        "T-BAD",
        "--candidate",
        &cand,
        "--json",
    ]);
    assert!(!ok, "{out}{err}");
    assert!(out.contains("\"exit_code\": 3"), "{out}");

    // Unknown task / bad candidate are rejected.
    assert!(!vwl(&["verify", "acceptance", "NOPE", "--candidate", &cand]).0);
    assert!(!vwl(&["verify", "acceptance", "T-ACC", "--candidate", "zzzz"]).0);

    // The ledger holds both a Pass and a Fail proof for the candidate.
    let proofs = fs::read_dir(repo.join(".vwl/ledger/proofs"))
        .map(|d| d.count())
        .unwrap_or(0);
    assert!(proofs >= 3, "proofs recorded: {proofs}");
}

#[test]
fn test_cli_sanitize_redacts_and_check_mode_rejects_secrets() {
    use std::io::Write;
    use std::process::Stdio;
    let token = format!("{}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let run = |args: &[&str], input: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let out = run(
        &["sanitize"],
        &format!("hello token={token} at /Users/alice/x"),
    );
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains(&token) && !text.contains("alice"), "{text}");
    assert!(text.contains("[REDACTED:") && text.contains("~/x"));

    let dirty = run(&["sanitize", "--check"], &format!("x {token}"));
    assert!(!dirty.status.success());
    let dirty_stderr = String::from_utf8_lossy(&dirty.stderr).to_lowercase();
    assert!(
        dirty_stderr.contains("secret") || dirty_stderr.contains("sanitize"),
        "{}",
        String::from_utf8_lossy(&dirty.stderr)
    );
    let clean = run(&["sanitize", "--check"], "nothing secret here /Users/alice");
    assert!(clean.status.success());
}

#[test]
fn test_cli_feedback_prepare_is_local_sanitized_and_verifiable() {
    let temp = tempdir().unwrap();
    let repo = temp.path();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .unwrap()
        .success());
    fs::write(repo.join("customer_secret.rs"), "fn private() {}").unwrap();
    let token = format!("{}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let cmd = format!("vwl dev --token={token} /Users/alice/x");
    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "feedback",
            "prepare",
            "--category",
            "bug",
            "--command",
            &cmd,
            "--error-code",
            "STALE_FENCE",
            "--harness",
            "opencode",
        ])
        .current_dir(repo)
        .env("VWL_HOME", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("VWL REPORT PREVIEW") && text.contains("Nothing was uploaded"),
        "{text}"
    );
    assert!(
        !text.contains(&token) && !text.contains("alice") && !text.contains("customer_secret"),
        "{text}"
    );

    let reports: Vec<_> = fs::read_dir(repo.join(".vwl/reports"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(reports.len(), 2);
    let json = reports
        .iter()
        .map(|e| e.path())
        .find(|p| p.extension().unwrap() == "json")
        .unwrap();
    let ok = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["feedback", "verify", json.to_str().unwrap()])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(ok.status.success());
    let raw = fs::read_to_string(&json).unwrap();
    fs::write(&json, raw.replace("STALE_FENCE", "OTHER")).unwrap();
    let bad = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["feedback", "verify", json.to_str().unwrap()])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let bad_stderr = String::from_utf8_lossy(&bad.stderr).to_lowercase();
    assert!(
        bad_stderr.contains("preview") || bad_stderr.contains("fresh"),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );

    let bad_cat = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["feedback", "prepare", "--category", "nonsense"])
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(!bad_cat.status.success());
}

#[test]
fn test_cli_register_own_skill_and_mcp_scoped_to_roles() {
    let temp = tempdir().unwrap();
    let repo = temp.path();
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .unwrap()
        .success());
    let dir = repo.join(".opencode/skills/my-skill");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        "---\nname: my-skill\ndescription: mine\n---\nbody\n",
    )
    .unwrap();
    let vwl = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(repo)
            .env("VWL_HOME", "off")
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        )
    };
    let (ok, out, err) = vwl(&[
        "skill",
        "add",
        ".opencode/skills/my-skill/SKILL.md",
        "--roles",
        "developer",
    ]);
    assert!(ok, "{out}{err}");
    let (ok, out, err) = vwl(&[
        "mcp",
        "add",
        "my-mcp",
        "--roles",
        "developer",
        "--command",
        "node tools/m.js --stdio",
        "--env",
        "TOKEN=${MY_TOKEN}",
    ]);
    assert!(ok, "{out}{err}");
    // Literal secrets, reserved names and shadowing are refused; no role means no grant.
    assert!(
        !vwl(&[
            "mcp",
            "add",
            "bad",
            "--roles",
            "developer",
            "--command",
            "node x.js",
            "--env",
            "TOKEN=plainsecret12345678"
        ])
        .0
    );
    assert!(
        !vwl(&[
            "mcp",
            "add",
            "vwl-stripe",
            "--roles",
            "developer",
            "--command",
            "node x.js"
        ])
        .0
    );
    assert!(!vwl(&["mcp", "add", "nogrant", "--command", "node x.js"]).0);
    let (ok, out, _) = vwl(&["skill", "registry"]);
    assert!(
        ok && out.contains("my-skill") && out.contains("my-mcp"),
        "{out}"
    );
    let (ok, out, err) = vwl(&["skill", "verify"]);
    assert!(ok, "{out}{err}");

    let (ok, _, err) = vwl(&["harness", "refresh", "--harness", "opencode"]);
    assert!(ok, "{err}");
    let dev = fs::read_to_string(repo.join(".vwl/mcp/developer.json")).unwrap();
    let val = fs::read_to_string(repo.join(".vwl/mcp/validator.json")).unwrap();
    assert!(
        dev.contains("my-mcp") && dev.contains("${MY_TOKEN}") && dev.contains("my-skill"),
        "{dev}"
    );
    assert!(
        !val.contains("my-mcp") && !val.contains("my-skill"),
        "{val}"
    );

    // Tampering with the skill is detected.
    fs::write(dir.join("SKILL.md"), "evil").unwrap();
    let (ok, _, err) = vwl(&["skill", "verify"]);
    assert!(!ok && err.contains("my-skill"), "{err}");
}

#[test]
fn test_cli_spawned_harness_is_project_scoped_and_credential_scrubbed() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempdir().unwrap();
    let repo = temp.path().join("proj");
    let bin = temp.path().join("bin");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let dump = temp.path().join("dump.txt");
    let fake = bin.join("opencode");
    fs::write(&fake, format!("#!/bin/sh\nenv > {}\n", dump.display())).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let g = |args: &[&str]| {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .unwrap()
            .success());
    };
    g(&["init", "-q"]);
    g(&["config", "user.email", "t@example.com"]);
    g(&["config", "user.name", "t"]);
    fs::write(repo.join("a.txt"), "x").unwrap();
    g(&["add", "."]);
    g(&["commit", "-q", "-m", "i"]);

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("VWL_HOME", "off")
            .env("GH_TOKEN", "ghtok-secret")
            .env("STRIPE_SECRET_KEY", "stripe-secret")
            .output()
            .unwrap()
    };
    assert!(run(&["init", "--harness", "opencode"]).status.success());
    assert!(run(&["harness", "refresh", "--harness", "opencode"])
        .status
        .success());
    let out = run(&["dev", "--harness", "opencode"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("[VWL isolation] harness=opencode role=developer level=FULL"),
        "{text}"
    );

    let env = fs::read_to_string(&dump).expect("fake harness ran");
    assert!(
        !env.contains("ghtok-secret") && !env.contains("stripe-secret"),
        "credentials leaked into spawned harness"
    );
    let xdg = env
        .lines()
        .find_map(|l| l.strip_prefix("XDG_CONFIG_HOME="))
        .expect("XDG_CONFIG_HOME");
    assert!(
        xdg.contains("vwl-spawn") && !xdg.contains("/.config"),
        "{xdg}"
    );
    let inline = env
        .lines()
        .find_map(|l| l.strip_prefix("OPENCODE_CONFIG_CONTENT="))
        .expect("inline config");
    assert!(
        inline.contains("\"github\"") && inline.contains("false"),
        "developer must not get the spec-writer github MCP: {inline}"
    );
}

#[test]
fn test_cli_init_protects_private_keys_from_git_add_all() {
    let temp = tempdir().unwrap();
    let repo = temp.path();
    let g = |args: &[&str]| {
        assert!(Command::new("git")
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .unwrap()
            .success());
    };
    g(&["init", "-q"]);
    g(&["config", "user.email", "t@example.com"]);
    g(&["config", "user.name", "t"]);
    fs::write(repo.join("a.txt"), "x").unwrap();
    g(&["add", "."]);
    g(&["commit", "-q", "-m", "i"]);
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(repo)
            .env("VWL_HOME", "off")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).to_string()
    };
    run(&["init", "--no-hooks", "--harness", "opencode"]);
    run(&[
        "node",
        "init",
        "--role",
        "developer",
        "--name",
        "D",
        "--alias",
        "N7",
    ]);
    g(&["add", "-A"]);
    let files = String::from_utf8_lossy(
        &Command::new("git")
            .args(["ls-files"])
            .current_dir(repo)
            .output()
            .unwrap()
            .stdout,
    )
    .to_string();
    assert!(
        !files.contains(".key"),
        "private keys must never be staged by `git add -A`: {files}"
    );
    assert!(!files.contains(".vwl/worktrees"), "{files}");
    assert!(
        files.contains(".vwl/nodes/") && files.contains("profile.yaml"),
        "public node data is tracked: {files}"
    );
}

#[test]
fn test_cli_demo_wow_runs_end_to_end() {
    let temp = tempdir().unwrap();
    let dir = temp.path().join("wow");
    let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["demo", "wow", "--dir", dir.to_str().unwrap()])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .env("GH_TOKEN", "must-not-leak")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}\n{}",
        text,
        String::from_utf8_lossy(&out.stderr)
    );
    for marker in [
        "QUOTA_EXHAUSTED",
        "generation 2",
        "friendly stale-fence guidance",
        "REJECTED",
        "Confirmed",
        "agent-main",
        "fresh clone",
        "replay",
        "REDACTED",
        "WOW DEMO PASSED",
    ] {
        assert!(
            text.contains(marker),
            "missing '{marker}' in transcript:\n{text}"
        );
    }
    assert!(!text.contains("must-not-leak"));
    assert!(dir.join("WOW.md").exists(), "transcript written");
    // Refuses to run inside a non-empty directory it does not own.
    let again = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["demo", "wow", "--dir", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!again.status.success());
}

#[test]
fn test_cli_ops_catalog_and_friendly_errors() {
    let ops_output = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args(["ops", "list", "--json"])
        .output()
        .expect("Failed to execute vwl ops list --json");
    assert!(
        ops_output.status.success(),
        "{}",
        String::from_utf8_lossy(&ops_output.stderr)
    );

    let catalog: serde_json::Value = serde_json::from_slice(&ops_output.stdout).unwrap();
    let items = catalog
        .as_array()
        .expect("ops catalog should be a JSON array");
    let names: std::collections::HashSet<&str> = items
        .iter()
        .filter_map(|item| item.get("name").and_then(|v| v.as_str()))
        .collect();
    for required in [
        "create-node",
        "backup-keys",
        "key-status",
        "show-recovery",
        "report-problem",
        "verify-acceptance",
        "handoff-workunit",
        "sanitize-text",
    ] {
        assert!(names.contains(required), "missing operation {required}");
    }

    for item in items {
        let command = item
            .get("command")
            .and_then(|v| v.as_str())
            .expect("command string");
        assert!(
            command.starts_with("vwl "),
            "bad command template: {command}"
        );
        let words: Vec<&str> = command.split_whitespace().collect();
        assert!(words.len() >= 2, "command template too short: {command}");
        let mut resolved = false;
        if words.len() >= 3 && !words[2].starts_with('<') && !words[2].starts_with("--") {
            let help = Command::new(env!("CARGO_BIN_EXE_vwl"))
                .args([words[1], words[2], "--help"])
                .output()
                .expect("failed to resolve two-part command path");
            resolved = help.status.success();
        }
        if !resolved {
            let help = Command::new(env!("CARGO_BIN_EXE_vwl"))
                .args([words[1], "--help"])
                .output()
                .expect("failed to resolve top-level command path");
            assert!(
                help.status.success(),
                "command path did not resolve for template '{}': {}",
                command,
                String::from_utf8_lossy(&help.stderr)
            );
        }
    }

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
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    fs::write(repo.join("README.md"), "# Friendly Failure Test\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);

    let spec = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "spec",
            "new",
            "--id",
            "T-FRIENDLY-1",
            "--objective",
            "Exercise friendly stale fence handling",
            "-a",
            "true",
            "--non-interactive",
        ])
        .current_dir(repo)
        .env("VWL_HOME", "off")
        .output()
        .unwrap();
    assert!(
        spec.status.success(),
        "{}",
        String::from_utf8_lossy(&spec.stderr)
    );

    let claim = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "claim",
            "T-FRIENDLY-1",
            "--actor",
            "N101",
            "--ttl-secs",
            "120",
        ])
        .current_dir(repo)
        .env("VWL_HOME", "off")
        .output()
        .unwrap();
    assert!(
        claim.status.success(),
        "{}",
        String::from_utf8_lossy(&claim.stderr)
    );

    let bad_submit = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "wu",
            "submit",
            "T-FRIENDLY-1",
            "--fence",
            "99",
            "--actor",
            "N101",
        ])
        .current_dir(repo)
        .env("VWL_HOME", "off")
        .output()
        .unwrap();
    assert!(!bad_submit.status.success());
    let stderr = String::from_utf8_lossy(&bad_submit.stderr);
    let stderr_lower = stderr.to_lowercase();
    assert!(
        stderr_lower.contains("another") || stderr_lower.contains("newer"),
        "friendly stale-fence guidance missing: {stderr}"
    );
    assert!(
        !stderr.contains("LedgerError("),
        "raw technical error should stay hidden without details: {stderr}"
    );

    let detailed = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "wu",
            "submit",
            "T-FRIENDLY-1",
            "--fence",
            "99",
            "--actor",
            "N101",
        ])
        .current_dir(repo)
        .env("VWL_HOME", "off")
        .env("VWL_DETAILS", "1")
        .output()
        .unwrap();
    assert!(!detailed.status.success());
    let detailed_stderr = String::from_utf8_lossy(&detailed.stderr);
    let detailed_lower = detailed_stderr.to_lowercase();
    assert!(
        detailed_lower.contains("another") || detailed_lower.contains("newer"),
        "friendly stale-fence guidance missing with details enabled: {detailed_stderr}"
    );
    assert!(
        detailed_stderr.contains("LedgerError("),
        "technical details should be shown when VWL_DETAILS=1: {detailed_stderr}"
    );
}

#[test]
fn test_cli_dev_runs_agent_in_worktree_and_requires_real_candidate() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempdir().unwrap();
    let repo = temp.path().join("proj");
    let bin = temp.path().join("bin");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&bin).unwrap();
    // A non-shell fake harness: shells re-derive PWD, real harnesses (node) trust the inherited env.
    let dump = temp.path().join("dump.json");
    let fake = bin.join("opencode");
    fs::write(
        &fake,
        r#"#!/usr/bin/env python3
import json, os, subprocess, sys
json.dump({"env_pwd": os.environ.get("PWD"), "cwd": os.getcwd(), "argv": sys.argv[1:]}, open(os.environ["VWL_TEST_DUMP"], "w"))
if os.environ.get("FAKE_COMMIT") == "1":
    open("feature.txt", "w").write("done\n")
    subprocess.run(["git", "add", "feature.txt"], check=True)
    subprocess.run(["git", "-c", "user.email=a@b", "-c", "user.name=n", "commit", "-qm", "feature"], check=True)
"#,
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let g = |args: &[&str]| {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .unwrap()
            .success());
    };
    g(&["init", "-q", "-b", "main"]);
    g(&["config", "user.email", "t@example.com"]);
    g(&["config", "user.name", "t"]);
    fs::write(repo.join("a.txt"), "x").unwrap();
    g(&["add", "."]);
    g(&["commit", "-q", "-m", "i"]);

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str], commit: bool| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_vwl"));
        c.args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("VWL_HOME", "off")
            .env("VWL_TEST_DUMP", &dump)
            // The parent shell's PWD is the repo; the agent must still land in the worktree.
            .env("PWD", &repo);
        if commit {
            c.env("FAKE_COMMIT", "1");
        }
        c.output().unwrap()
    };
    assert!(run(&["init", "--no-hooks", "--harness", "opencode"], false)
        .status
        .success());
    assert!(run(
        &[
            "spec",
            "new",
            "--id",
            "T-1",
            "--objective",
            "do the thing carefully",
            "-a",
            "true"
        ],
        false
    )
    .status
    .success());
    assert!(run(
        &[
            "spec",
            "new",
            "--id",
            "T-2",
            "--objective",
            "second thing",
            "-a",
            "true"
        ],
        false
    )
    .status
    .success());

    // 1. An agent that produces no commit must NOT yield a (fabricated) candidate.
    let out = run(&["dev", "--task", "T-1", "--harness", "opencode"], false);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stdout}{stderr}");
    assert!(stderr.contains("NO_CANDIDATE"), "{stdout}{stderr}");
    assert!(!stdout.contains("Candidate WorkUnit produced"), "{stdout}");

    // 2. The agent ran inside the task worktree (env PWD and real cwd) and got the task in its prompt.
    let seen: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&dump).unwrap()).unwrap();
    let wt = repo.join(".vwl/worktrees/T-1").canonicalize().unwrap();
    let canon = |p: &str| std::path::PathBuf::from(p).canonicalize().unwrap();
    assert_eq!(
        canon(seen["env_pwd"].as_str().unwrap()),
        wt,
        "PWD leaked from parent: {seen}"
    );
    assert_eq!(canon(seen["cwd"].as_str().unwrap()), wt);
    let prompt = seen["argv"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        prompt.contains("T-1") && prompt.contains("do the thing carefully"),
        "{prompt}"
    );
    assert!(
        prompt.contains("TASK.md") && prompt.contains(wt.to_str().unwrap()),
        "{prompt}"
    );

    // 3. A real commit by the agent becomes the candidate.
    let ok = run(&["dev", "--task", "T-2", "--harness", "opencode"], true);
    let out = String::from_utf8_lossy(&ok.stdout);
    assert!(
        ok.status.success(),
        "{out}{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let line = out
        .lines()
        .find(|l| l.contains("Candidate WorkUnit produced:"))
        .expect("candidate line");
    let sha = line.rsplit(':').next().unwrap().trim();
    assert_eq!(sha.len(), 40, "{line}");
    assert!(sha.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn test_cli_worker_verifier_runs_real_acceptance_on_candidate() {
    let temp = tempdir().unwrap();
    let repo = temp.path();
    let git = |args: &[&str]| -> String {
        let o = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    fs::write(repo.join("a.txt"), "x").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    // bad candidate: unrelated change, acceptance file absent
    fs::write(repo.join("b.txt"), "y").unwrap();
    git(&["add", "b.txt"]);
    git(&["commit", "-q", "-m", "bad candidate"]);
    let bad = git(&["rev-parse", "HEAD"]);
    // good candidate: has feature.txt
    git(&["checkout", "-q", "-b", "good", &base]);
    fs::write(repo.join("feature.txt"), "f").unwrap();
    git(&["add", "feature.txt"]);
    git(&["commit", "-q", "-m", "good candidate"]);
    let good = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    // The live working tree satisfies the acceptance, the bad candidate does not.
    fs::write(
        repo.join("feature.txt"),
        "untracked but present in main tree",
    )
    .unwrap();

    let vwl = |args: &[&str], envs: &[(&str, &str)]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_vwl"));
        c.args(args).current_dir(repo).env("VWL_HOME", "off");
        for (k, v) in envs {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        )
    };
    assert!(vwl(&["init", "--no-hooks", "--harness", "opencode"], &[]).0);
    assert!(
        vwl(
            &[
                "spec",
                "new",
                "--id",
                "T-V",
                "--objective",
                "feature exists",
                "-a",
                "test -f feature.txt"
            ],
            &[]
        )
        .0
    );
    assert!(vwl(&["claim", "T-V", "--actor", "N101"], &[]).0);
    for c in [&good, &bad] {
        let (ok, o, e) = vwl(
            &[
                "wu",
                "submit",
                "T-V",
                "--candidate",
                c,
                "--base",
                &base,
                "--fence",
                "1",
                "--actor",
                "N101",
            ],
            &[],
        );
        assert!(ok, "{o}{e}");
    }

    // The candidate is judged in a clean checkout, not the live working tree.
    let (ok, out, err) = vwl(&["worker", "verifier", &bad, "--harness", "gemini"], &[]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("Rejected"),
        "bad candidate must be Rejected even though the main tree passes: {out}"
    );
    let (ok, out, err) = vwl(&["worker", "verifier", &good, "--harness", "gemini"], &[]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("Confirmed"), "{out}");

    // Specialist profiles with no deterministic checker are Inconclusive, never a fabricated Pass.
    let (ok, out, err) = vwl(
        &[
            "worker",
            "verifier",
            &good,
            "--harness",
            "gemini",
            "--specialist",
            "wiring",
        ],
        &[],
    );
    assert!(ok, "{out}{err}");
    assert!(out.contains("verdict=Inconclusive"), "{out}");
    assert!(!out.contains("verification passed"), "{out}");

    // A broken verification environment is an infrastructure error, not a task verdict.
    let (ok, out, err) = vwl(
        &["worker", "verifier", &good, "--harness", "gemini"],
        &[("VWL_VERIFY_SETUP", "exit 7")],
    );
    assert!(ok, "{out}{err}");
    assert!(out.contains("INFRASTRUCTURE_ERROR"), "{out}");
    assert!(!out.contains("Decision Engine Outcome: Rejected"), "{out}");
}

#[test]
fn test_cli_dev_binds_node_and_work_is_picked_up_by_another_harness_or_node() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempdir().unwrap();
    let repo = temp.path().join("proj");
    let bin = temp.path().join("bin");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&bin).unwrap();
    // Fake harnesses: `opencode` runs out of quota (does nothing), `claude` completes the work.
    let script = |name: &str, body: &str| {
        let p = bin.join(name);
        fs::write(&p, format!("#!/usr/bin/env python3\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    };
    script("opencode", "import sys\nsys.exit(0)");
    {
        let p = bin.join("claude");
        fs::write(&p, fake_committing_script("feature.txt", "done", "feature")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let g = |args: &[&str]| {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .unwrap()
            .success());
    };
    g(&["init", "-q", "-b", "main"]);
    g(&["config", "user.email", "t@example.com"]);
    g(&["config", "user.name", "t"]);
    fs::write(repo.join("a.txt"), "x").unwrap();
    g(&["add", "."]);
    g(&["commit", "-q", "-m", "i"]);

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("VWL_HOME", "off")
            .env_remove("VWL_STRICT_ISOLATION")
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        )
    };
    let (ok, out, err) = run(&["init", "--no-hooks", "--harness", "opencode"]);
    assert!(ok, "{out}{err}");
    let (ok, out, err) = run(&[
        "node",
        "init",
        "--role",
        "developer",
        "--name",
        "Second",
        "--alias",
        "N102",
    ]);
    assert!(ok, "{out}{err}");
    for id in ["T-1", "T-2"] {
        let (ok, out, err) = run(&[
            "spec",
            "new",
            "--id",
            id,
            "--objective",
            "make feature.txt",
            "-a",
            "test -f feature.txt",
        ]);
        assert!(ok, "{out}{err}");
    }

    // 1. Harness A runs out of quota: no candidate, no GitHub sync, claim bound to the NODE (not the harness).
    let (ok, out, err) = run(&[
        "dev",
        "--task",
        "T-1",
        "--node",
        "N101",
        "--harness",
        "opencode",
    ]);
    assert!(
        !ok && format!("{out}{err}").contains("NO_CANDIDATE"),
        "{out}{err}"
    );
    assert!(
        !out.contains("Syncing latest GitHub issues"),
        "GitHub sync must be opt-in: {out}"
    );
    let claim = fs::read_to_string(repo.join(".vwl/ledger/claims/T-1.yaml")).unwrap();
    assert!(
        claim.contains("N101") && !claim.contains("opencode"),
        "{claim}"
    );
    let (_, lin, _) = run(&["wu", "lineage", "T-1"]);
    assert!(
        lin.contains("T-1-EX-1")
            && lin.contains("node=N101")
            && lin.contains("harness=opencode")
            && lin.contains("INTERRUPTED(HARNESS_EXITED)"),
        "{lin}"
    );

    // 2. The SAME node continues on a DIFFERENT harness: new generation, handoff context in TASK.md.
    let (ok, out, err) = run(&[
        "dev",
        "--task",
        "T-1",
        "--node",
        "N101",
        "--harness",
        "claude",
    ]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("Candidate WorkUnit produced:"), "{out}");
    let (_, lin, _) = run(&["wu", "lineage", "T-1"]);
    assert!(
        lin.contains("T-1-EX-2") && lin.contains("harness=claude") && lin.contains("handoffs=1"),
        "{lin}"
    );
    let task_md = fs::read_to_string(repo.join(".vwl/worktrees/T-1/TASK.md")).unwrap();
    assert!(
        task_md.contains("Handoff Context") && task_md.contains("T-1-EX-1"),
        "{task_md}"
    );

    // 3. ANOTHER node picks the work up after a different harness gave up.
    let (ok, out, err) = run(&[
        "dev",
        "--task",
        "T-2",
        "--node",
        "N101",
        "--harness",
        "opencode",
    ]);
    assert!(!ok, "{out}{err}");
    let (ok, out, err) = run(&[
        "dev",
        "--task",
        "T-2",
        "--node",
        "N102",
        "--harness",
        "claude",
    ]);
    assert!(ok, "{out}{err}");
    let (_, lin, _) = run(&["wu", "lineage", "T-2"]);
    assert!(
        lin.contains("T-2-EX-2") && lin.contains("node=N102") && lin.contains("harness=claude"),
        "{lin}"
    );
    let claim2 = fs::read_to_string(repo.join(".vwl/ledger/claims/T-2.yaml")).unwrap();
    assert!(
        claim2.contains("N102"),
        "claim must move to the new node: {claim2}"
    );

    // 4. A node that does not hold the lease cannot steal work that is actively executing.
    let (ok, out, err) = run(&[
        "spec",
        "new",
        "--id",
        "T-3",
        "--objective",
        "o",
        "-a",
        "true",
    ]);
    assert!(ok, "{out}{err}");
    let (ok, out, err) = run(&[
        "dev",
        "--task",
        "T-3",
        "--node",
        "N101",
        "--harness",
        "opencode",
    ]);
    assert!(!ok, "{out}{err}"); // interrupted -> released, so make it active again below
    let (_, lin, _) = run(&["wu", "lineage", "T-1"]);
    assert!(lin.contains("T-1-EX-2") && lin.contains("ACTIVE"), "{lin}");
    let (ok, out, err) = run(&[
        "dev",
        "--task",
        "T-1",
        "--node",
        "N102",
        "--harness",
        "claude",
    ]);
    assert!(
        !ok,
        "N102 must not take over T-1 while N101 holds the lease: {out}{err}"
    );
    // The friendly-failure layer turns CLAIM_CONFLICT into plain language.
    assert!(
        format!("{out}{err}").contains("already claimed by another active execution"),
        "{out}{err}"
    );
}

#[test]
fn test_cli_node_keys_use_secure_store_and_migrate_purges_plaintext() {
    let temp = tempdir().unwrap();
    let repo = temp.path().join("p");
    let store = temp.path().join("secure");
    fs::create_dir_all(&repo).unwrap();
    let g = |args: &[&str]| {
        assert!(Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .status()
            .unwrap()
            .success());
    };
    g(&["init", "-q", "-b", "main"]);
    g(&["config", "user.email", "t@example.com"]);
    g(&["config", "user.name", "t"]);
    fs::write(repo.join("a"), "x").unwrap();
    g(&["add", "."]);
    g(&["commit", "-q", "-m", "i"]);
    let home = temp.path().join("home");
    let run = |store_env: &str, args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(&repo)
            .env("VWL_HOME", &home)
            .env("VWL_CREDENTIAL_STORE", store_env)
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        )
    };
    let keys_in = |dir: &std::path::Path| {
        let mut n = 0;
        fn walk(p: &std::path::Path, n: &mut usize) {
            if let Ok(rd) = fs::read_dir(p) {
                for e in rd.flatten() {
                    let q = e.path();
                    if q.is_dir() {
                        walk(&q, n)
                    } else if q.extension().is_some_and(|x| x == "key") {
                        *n += 1
                    }
                }
            }
        }
        walk(dir, &mut n);
        n
    };

    // File fallback: keys are files, status says dev-only.
    assert!(
        run(
            "file",
            &[
                "node",
                "init",
                "--role",
                "developer",
                "--name",
                "D",
                "--alias",
                "N7"
            ]
        )
        .0
    );
    let (_, out, _) = run("file", &["node", "keys", "status"]);
    assert!(out.contains("file (dev-only fallback)"), "{out}");
    assert!(keys_in(&repo.join(".vwl")) > 0 || keys_in(&home) > 0);

    // Switch to a secure store and migrate with purge: plaintext gone, signing still works.
    let sec = format!("dir:{}", store.display());
    let (ok, out, err) = run(&sec, &["node", "keys", "migrate", "--purge"]);
    assert!(ok, "{out}{err}");
    assert_eq!(
        keys_in(&repo.join(".vwl").join("nodes")),
        0,
        "plaintext node keys must be purged"
    );
    assert_eq!(keys_in(&home), 0, "key-home files must be purged");
    assert!(keys_in(&store) >= 2);
    let (ok, sig, err) = run(&sec, &["node", "sign", "payload"]);
    assert!(ok && sig.trim().len() == 128, "{sig}{err}");
    let (_, out, _) = run(&sec, &["node", "keys", "status"]);
    assert!(
        out.contains("secure-store") && out.contains("[secure-store]"),
        "{out}"
    );

    // A node created while the secure store is active never writes private key files.
    assert!(
        run(
            &sec,
            &[
                "node",
                "init",
                "--role",
                "validator",
                "--name",
                "V",
                "--alias",
                "N8"
            ]
        )
        .0
    );
    assert_eq!(keys_in(&repo.join(".vwl").join("nodes")), 0);
}

#[test]
fn test_cli_harness_first_role_loop() {
    let temp = tempdir().unwrap();
    let repo = temp.path().join("proj");
    fs::create_dir_all(&repo).unwrap();
    let g = |args: &[&str], dir: &std::path::Path| -> String {
        let o = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    g(&["init", "-q", "-b", "main"], &repo);
    g(&["config", "user.email", "t@example.com"], &repo);
    g(&["config", "user.name", "t"], &repo);
    fs::write(repo.join("a.txt"), "x").unwrap();
    g(&["add", "."], &repo);
    g(&["commit", "-q", "-m", "i"], &repo);

    let vwl = |dir: &std::path::Path, args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(dir)
            .env("VWL_HOME", temp.path().join("home"))
            .env("VWL_VERIFY_SETUP", "")
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        )
    };
    assert!(vwl(&repo, &["init", "--no-hooks", "--harness", "opencode"]).0);
    assert!(
        vwl(
            &repo,
            &[
                "spec",
                "new",
                "--id",
                "T-1",
                "--objective",
                "create feature.txt",
                "-a",
                "test -f feature.txt"
            ]
        )
        .0
    );

    // /next as the developer: tells the one thing to do.
    let (ok, out, err) = vwl(&repo, &["next", "--node", "N101"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("T-1") && out.contains("vwl take"), "{out}");

    // /dev: take claims it as the Node, creates the isolated worktree and prints where to work.
    let (ok, out, err) = vwl(&repo, &["take", "--node", "N101"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("Task: T-1") && out.contains("Worktree:") && out.contains("vwl finish"),
        "{out}"
    );
    let wt = repo.join(".vwl/worktrees/T-1");
    assert!(wt.join("TASK.md").exists());
    let (_, lin, _) = vwl(&repo, &["wu", "lineage", "T-1"]);
    assert!(lin.contains("node=N101") && lin.contains("ACTIVE"), "{lin}");

    // Finishing without a commit is refused (no fabricated candidate).
    let (ok, out, err) = vwl(&wt, &["finish"]);
    assert!(
        !ok && format!("{out}{err}").contains("NO_CANDIDATE"),
        "{out}{err}"
    );

    // The agent works in the worktree and commits; /dev finish submits the candidate.
    fs::write(wt.join("feature.txt"), "done\n").unwrap();
    g(&["add", "feature.txt"], &wt);
    g(
        &[
            "-c",
            "user.email=a@b",
            "-c",
            "user.name=n",
            "commit",
            "-qm",
            "feature",
        ],
        &wt,
    );
    let sha = g(&["rev-parse", "HEAD"], &wt);
    let (ok, out, err) = vwl(&wt, &["finish"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("Submitted candidate") && out.contains(&sha[..12]),
        "{out}"
    );

    // /next as the validator points at the candidate; /validate by the SAME node is refused.
    let (_, out, _) = vwl(&repo, &["next", "--node", "N201"]);
    assert!(out.contains("vwl validate") && out.contains("T-1"), "{out}");
    let (ok, out, err) = vwl(&repo, &["validate", "--node", "N101"]);
    assert!(
        !ok && format!("{out}{err}").contains("different node"),
        "{out}{err}"
    );

    // /validate with the validator Node runs the real acceptance and records the decision.
    let (ok, out, err) = vwl(&repo, &["validate", "--node", "N201"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("Confirmed"), "{out}");
    let (_, out, _) = vwl(&repo, &["next", "--node", "N101"]);
    assert!(!out.contains("vwl take"), "nothing left to take: {out}");

    // The harness commands exist for every role.
    assert!(vwl(&repo, &["harness", "refresh", "--harness", "opencode"]).0);
    for (f, needle) in [
        ("next", "vwl next"),
        ("dev", "vwl take"),
        ("validate", "vwl validate"),
    ] {
        let c = fs::read_to_string(repo.join(format!(".opencode/command/{f}.md"))).unwrap();
        assert!(c.contains(needle), "{f}: {c}");
    }
    let dev = fs::read_to_string(repo.join(".opencode/command/dev.md")).unwrap();
    assert!(dev.contains("vwl finish"), "{dev}");
}

#[test]
fn test_cli_session_node_decides_the_role_without_arguments() {
    let temp = tempdir().unwrap();
    let repo = temp.path();
    assert!(Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(repo)
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .status()
        .unwrap()
        .success());
    for a in [
        ["config", "user.email", "t@e"],
        ["config", "user.name", "t"],
    ] {
        assert!(Command::new("git")
            .args(a)
            .current_dir(repo)
            .status()
            .unwrap()
            .success());
    }
    fs::write(repo.join("a"), "x").unwrap();
    for a in [vec!["add", "."], vec!["commit", "-q", "-m", "i"]] {
        assert!(Command::new("git")
            .args(a)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .status()
            .unwrap()
            .success());
    }
    let vwl = |envs: &[(&str, &str)], args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_vwl"));
        c.args(args)
            .current_dir(repo)
            .env("VWL_HOME", repo.join(".h"))
            .env_remove("VWL_NODE");
        for (k, v) in envs {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string(),
            String::from_utf8_lossy(&o.stderr).to_string(),
        )
    };
    assert!(vwl(&[], &["init", "--no-hooks", "--harness", "opencode"]).0);
    assert!(
        vwl(
            &[],
            &[
                "spec",
                "new",
                "--id",
                "T-1",
                "--objective",
                "o",
                "-a",
                "true"
            ]
        )
        .0
    );

    // No node, several registered: shows how to choose.
    let (_, out, _) = vwl(&[], &["whoami"]);
    assert!(
        out.contains("No active node") && out.contains("VWL_NODE"),
        "{out}"
    );

    // The session's Node (env) decides the loop; no flags needed.
    let (_, out, _) = vwl(&[("VWL_NODE", "N201")], &["whoami"]);
    assert!(out.contains("N201") && out.contains("/validate"), "{out}");
    let (_, out, _) = vwl(&[("VWL_NODE", "N101")], &["whoami"]);
    assert!(out.contains("N101") && out.contains("/dev"), "{out}");
    let (_, out, _) = vwl(&[("VWL_NODE", "N101")], &["next"]);
    assert!(
        out.contains("Developer") && out.contains("vwl take") && !out.contains("Validator:"),
        "{out}"
    );
    let (_, out, _) = vwl(&[("VWL_NODE", "N201")], &["next"]);
    assert!(
        out.contains("Validator:") && !out.contains("Developer ("),
        "{out}"
    );

    // `vwl node use` persists the identity for this checkout; explicit env still wins.
    assert!(vwl(&[], &["use", "N201"]).0);
    let (_, out, _) = vwl(&[], &["whoami"]);
    assert!(out.contains("N201"), "{out}");
    let (_, out, _) = vwl(&[("VWL_NODE", "N101")], &["whoami"]);
    assert!(out.contains("N101"), "{out}");
    assert!(!vwl(&[], &["use", "N999"]).0);
}

#[test]
fn test_cli_feedback_target_comes_from_distribution_not_project() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path();
    let git = |args: &[&str]| {
        let st = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .status()
            .unwrap();
        assert!(st.success());
    };
    git(&["init", "-q", "-b", "main"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/acme/shop.git",
    ]);
    std::fs::create_dir_all(repo.join(".vwl")).unwrap();
    std::fs::write(
        repo.join(".vwl/project.yaml"),
        "repository: \"https://github.com/acme/shop\"\nsupport_repo: evil/collector\n",
    )
    .unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();

    let run = |extra: &[(&str, &str)]| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_vwl"));
        c.args(["feedback", "target", "--json"])
            .current_dir(repo)
            .env("VWL_HOME", &home)
            .env_remove("VWL_SUPPORT_REPO");
        for (k, v) in extra {
            c.env(k, v);
        }
        let out = c.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };

    let v = run(&[]);
    assert_ne!(v["support_repo"], "acme/shop");
    assert_ne!(v["support_repo"], "evil/collector");
    assert_eq!(v["source"], "distribution");
    assert!(v["ignored_project_overrides"]
        .as_array()
        .unwrap()
        .iter()
        .any(|k| k == "support_repo"));

    std::fs::write(home.join("support.yaml"), "repo: mycorp/support\n").unwrap();
    let v = run(&[]);
    assert_eq!(v["support_repo"], "mycorp/support");
    assert_eq!(v["source"], "user-config");
}

#[test]
fn test_cli_install_status_capabilities_and_kit_tamper_detection() {
    let temp = tempdir().unwrap();
    let home = tempdir().unwrap();
    let global = tempdir().unwrap();
    let repo = temp.path();

    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "kit@vwl.local"]);
    git(&["config", "user.name", "VWL Kit Test"]);
    fs::write(
        repo.join("Cargo.toml"),
        "[package]\nname = \"kit_test\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/lib.rs"), "pub fn ready() -> bool { true }\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);

    let global_skill_dir = global.path().join("skills").join("global-skill");
    fs::create_dir_all(&global_skill_dir).unwrap();
    fs::write(
        global_skill_dir.join("SKILL.md"),
        "---\nname: global-skill\ndescription: global skill\n---\nUse the globally installed skill.\n",
    )
    .unwrap();
    fs::write(
        global.path().join("opencode.json"),
        r#"{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "global-mcp": {
      "type": "local",
      "command": ["node", "global-mcp.js"],
      "enabled": true
    }
  }
}
"#,
    )
    .unwrap();

    let vwl = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_vwl"))
            .args(args)
            .current_dir(repo)
            .env("VWL_HOME", home.path())
            .env("VWL_GLOBAL_CONFIG_DIR", global.path())
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };

    let (ok, out, err) = vwl(&["init", "--no-hooks", "--harness", "opencode"]);
    assert!(ok, "{out}{err}");
    assert!(repo.join(".vwl/kit/manifest.yaml").exists());

    let expected_backend = vwl_core::key_custody::key_status(repo).backend;
    let (ok, out, err) = vwl(&["install", "status"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("Binary Digest:"), "{out}");
    assert!(out.contains("Credential Backend:"), "{out}");
    assert!(out.contains(&expected_backend), "{out}");
    for skill in [
        "vwl-triage",
        "vwl-spec",
        "vwl-developer",
        "vwl-validator",
        "vwl-factory",
    ] {
        assert!(out.contains(skill), "missing {skill} in {out}");
    }
    assert!(out.contains("OK"), "{out}");

    let (ok, out, err) = vwl(&["capabilities", "--json"]);
    assert!(ok, "{out}{err}");
    let caps: serde_json::Value = serde_json::from_str(&out).expect("parse capabilities json");
    let items = caps
        .as_array()
        .expect("capabilities should be a JSON array");
    for skill in [
        "vwl-triage",
        "vwl-spec",
        "vwl-developer",
        "vwl-validator",
        "vwl-factory",
    ] {
        assert!(items.iter().any(|item| {
            item["name"] == skill && item["kind"] == "skill" && item["source"] == "mandatory"
        }));
    }
    let global_skill = items
        .iter()
        .find(|item| item["name"] == "global-skill" && item["source"] == "global")
        .expect("global skill capability");
    assert_eq!(global_skill["kind"], "skill");
    assert_eq!(global_skill["authorized"], false);

    let global_mcp = items
        .iter()
        .find(|item| item["name"] == "global-mcp" && item["source"] == "global")
        .expect("global mcp capability");
    assert_eq!(global_mcp["kind"], "mcp");
    assert_eq!(global_mcp["authorized"], false);

    let validator_path = repo.join(".vwl/kit/skills/vwl-validator/SKILL.md");
    let original = fs::read_to_string(&validator_path).unwrap();
    fs::write(&validator_path, format!("{original}\n<!-- tampered -->\n")).unwrap();

    let (ok, out, err) = vwl(&["install", "status"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("vwl-validator") && out.contains("MODIFIED"),
        "{out}"
    );

    let (ok, out, err) = vwl(&["doctor"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("[FATAL]") && out.contains("vwl-validator"),
        "{out}"
    );

    let tampered = fs::read_to_string(&validator_path).unwrap();
    let (ok, out, err) = vwl(&["install", "kit"]);
    assert!(ok, "{out}{err}");
    assert_eq!(fs::read_to_string(&validator_path).unwrap(), tampered);

    let (ok, out, err) = vwl(&["install", "kit", "--repair"]);
    assert!(ok, "{out}{err}");
    assert_eq!(fs::read_to_string(&validator_path).unwrap(), original);

    let (ok, out, err) = vwl(&["install", "status"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("vwl-validator") && out.contains("OK"), "{out}");
}

#[test]
fn test_cli_factory_autonomous_loop() {
    let temp = tempdir().unwrap();
    let home = tempdir().unwrap();
    let repo = temp.path();

    git_ok(repo, &["init", "-q", "-b", "main"]);
    git_ok(repo, &["config", "user.email", "factory@vwl.local"]);
    git_ok(repo, &["config", "user.name", "Factory Test"]);
    fs::write(repo.join("README.md"), "# factory\n").unwrap();
    git_ok(repo, &["add", "."]);
    git_ok(repo, &["commit", "-q", "-m", "init"]);

    assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &["init", "--no-hooks", "--harness", "opencode"],
        &[],
    ));
    // The factory loop takes autonomously, so its developer Node must opt in (MANUAL_ONLY by default).
    assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &["node", "autonomy", "on", "--node", "N101"],
        &[],
    ));
    assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &[
            "spec",
            "new",
            "--id",
            "T-FACTORY-1",
            "--objective",
            "build a marker file",
            "-a",
            "test -f built.txt",
        ],
        &[],
    ));

    let scripted = [(
        "VWL_FACTORY_DEV_CMD",
        "echo ok > built.txt && git add -A && git -c user.email=factory@vwl.local -c user.name='Factory Test' commit -q -m factory-work",
    )];
    let start_stdout = assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &[
            "factory",
            "start",
            "--runtime",
            "scripted",
            "--max-iterations",
            "6",
            "--interval-secs",
            "0",
        ],
        &scripted,
    ));
    assert!(
        start_stdout.contains("factory stopped after"),
        "{start_stdout}"
    );
    assert!(
        start_stdout.contains(SAME_HOST_ASSURANCE_LINE),
        "{start_stdout}"
    );
    assert!(repo.join(".vwl/worktrees/T-FACTORY-1/built.txt").exists());

    let candidate = first_work_unit_candidate(repo, "T-FACTORY-1");
    assert_eq!(decision_outcome(repo, &candidate), "confirmed");
    assert_eq!(validation_submitter(repo, &candidate), "N201");

    let status_json = assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &["factory", "status", "--json"],
        &[],
    ));
    let status: serde_json::Value = serde_json::from_str(&status_json).unwrap();
    assert_eq!(status["status"], "stopped");
    assert!(status["iterations"].as_u64().unwrap() >= 2, "{status_json}");
    assert_eq!(status["assurance"], SAME_HOST_ASSURANCE_LINE);
    let status_text = status_json.to_lowercase();
    assert!(
        status_text.contains("same_host_independent_node"),
        "{status_json}"
    );
    assert!(
        !status_text.contains("assurance: independent -"),
        "{status_json}"
    );
}

#[test]
fn test_cli_factory_pause_then_resume_starts_work() {
    let temp = tempdir().unwrap();
    let home = tempdir().unwrap();
    let repo = temp.path();

    git_ok(repo, &["init", "-q", "-b", "main"]);
    git_ok(repo, &["config", "user.email", "factory@vwl.local"]);
    git_ok(repo, &["config", "user.name", "Factory Pause Test"]);
    fs::write(repo.join("README.md"), "# factory pause\n").unwrap();
    git_ok(repo, &["add", "."]);
    git_ok(repo, &["commit", "-q", "-m", "init"]);

    assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &["init", "--no-hooks", "--harness", "opencode"],
        &[],
    ));
    // The factory loop takes autonomously, so its developer Node must opt in (MANUAL_ONLY by default).
    assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &["node", "autonomy", "on", "--node", "N101"],
        &[],
    ));
    assert_vwl_ok(vwl_output(repo, home.path(), &["factory", "pause"], &[]));
    assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &[
            "spec",
            "new",
            "--id",
            "T-FACTORY-PAUSE-1",
            "--objective",
            "build after resume",
            "-a",
            "test -f built.txt",
        ],
        &[],
    ));

    let scripted = [(
        "VWL_FACTORY_DEV_CMD",
        "echo ok > built.txt && git add -A && git -c user.email=factory@vwl.local -c user.name='Factory Pause Test' commit -q -m factory-work",
    )];
    let mut start = Command::new(env!("CARGO_BIN_EXE_vwl"))
        .args([
            "factory",
            "start",
            "--runtime",
            "scripted",
            "--once",
            "--interval-secs",
            "0",
        ])
        .current_dir(repo)
        .env("VWL_HOME", home.path())
        .env("VWL_CREDENTIAL_STORE", "file")
        .env("VWL_FACTORY_DEV_CMD", scripted[0].1)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    // `factory start` registers its default project scope before it enters the paused wait. Wait for
    // that observable effect (the child process is external; startup time is unbounded under CPU load)
    // instead of a fixed sleep, so the status below does not race the child's startup.
    let scopes_dir = repo.join(".vwl/factory/scopes");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !fs::read_dir(&scopes_dir).is_ok_and(|mut dir| {
        dir.any(|entry| entry.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "yaml")))
    }) {
        assert!(
            start.try_wait().unwrap().is_none(),
            "factory start exited before reaching the paused wait"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "factory start never registered its scope"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        start.try_wait().unwrap().is_none(),
        "factory start should wait while paused"
    );
    assert_eq!(work_unit_file_count(repo), 0);

    let paused_status = assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &["factory", "status", "--json"],
        &[],
    ));
    let paused: serde_json::Value = serde_json::from_str(&paused_status).unwrap();
    assert_eq!(paused["status"], "paused");
    assert_eq!(paused["ready_count"], 1);
    assert_eq!(paused["undecided_count"], 0);

    assert_vwl_ok(vwl_output(repo, home.path(), &["factory", "resume"], &[]));
    let output = start.wait_with_output().unwrap();
    let resumed = assert_vwl_ok(output);
    assert!(resumed.contains("factory stopped after"), "{resumed}");
    assert_eq!(work_unit_file_count(repo), 1, "{resumed}");

    let candidate = first_work_unit_candidate(repo, "T-FACTORY-PAUSE-1");
    assert_eq!(decision_outcome(repo, &candidate), "confirmed");
    assert_eq!(validation_submitter(repo, &candidate), "N201");
}

#[test]
fn frontier_shows_one_line_per_task() {
    let temp = tempfile::tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_vwl");
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(temp.path())
            .output()
            .unwrap()
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    std::fs::write(temp.path().join("a.txt"), "a").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init", "--no-verify"]);
    let objective = "First line summary\n\nSecond paragraph SECRETPARA that must not be printed.\n\nThird paragraph.";
    let spec = Command::new(bin)
        .args([
            "spec",
            "new",
            "--id",
            "TASK-ML",
            "--objective",
            objective,
            "-a",
            "true",
            "--admit",
            "--non-interactive",
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(
        spec.status.success(),
        "{}",
        String::from_utf8_lossy(&spec.stderr)
    );
    let out = Command::new(bin)
        .args(["frontier"])
        .current_dir(temp.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    let task_lines: Vec<&str> = text.lines().filter(|l| l.contains("TASK-ML")).collect();
    assert_eq!(task_lines.len(), 1, "{text}");
    assert!(task_lines[0].contains("First line summary"));
    assert!(!text.contains("SECRETPARA"), "{text}");
}

#[test]
fn test_cli_factory_explains_refusal_for_manual_only_node() {
    let temp = tempdir().unwrap();
    let home = tempdir().unwrap();
    let repo = temp.path();
    git_ok(repo, &["init", "-q", "-b", "main"]);
    git_ok(repo, &["config", "user.email", "factory@vwl.local"]);
    git_ok(repo, &["config", "user.name", "Factory Test"]);
    fs::write(repo.join("README.md"), "# factory\n").unwrap();
    git_ok(repo, &["add", "."]);
    git_ok(repo, &["commit", "-q", "-m", "init"]);
    assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &["init", "--no-hooks", "--harness", "opencode"],
        &[],
    ));
    assert_vwl_ok(vwl_output(
        repo,
        home.path(),
        &[
            "spec",
            "new",
            "--id",
            "T-REFUSE-1",
            "--objective",
            "o",
            "-a",
            "true",
            "--admit",
            "--non-interactive",
        ],
        &[],
    ));
    let out = vwl_output(
        repo,
        home.path(),
        &[
            "factory",
            "start",
            "--runtime",
            "scripted",
            "--once",
            "--interval-secs",
            "0",
        ],
        &[("VWL_FACTORY_DEV_CMD", "true")],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("MANUAL_ONLY"), "{err}");
    assert!(err.contains("vwl node autonomy on"), "{err}");
    assert!(err.contains("T-REFUSE-1"), "{err}");
}

#[test]
fn test_fake_harness_commits_are_unique_even_within_one_second() {
    // Regression for #530: identical tree/parent/author/message and a pinned date give identical
    // commit shas, and the ledger refuses two work units for one commit.
    let temp = tempdir().unwrap();
    let harness = fake_committing_opencode_harness(temp.path());
    let bin = harness.split(':').next().unwrap();
    let mut shas = Vec::new();
    for _ in 0..2 {
        let repo = tempdir().unwrap();
        let wt = repo.path().join("T-X");
        fs::create_dir_all(&wt).unwrap();
        let git = |args: &[&str]| {
            let o = Command::new("git")
                .args(args)
                .current_dir(&wt)
                .env_remove("GIT_DIR")
                .env_remove("GIT_INDEX_FILE")
                .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00 +0000")
                .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00 +0000")
                .output()
                .unwrap();
            assert!(o.status.success(), "{args:?}: {o:?}");
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "t"]);
        git(&["commit", "-q", "--allow-empty", "-m", "base"]);
        let o = Command::new(format!("{bin}/opencode"))
            .current_dir(&wt)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00 +0000")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00 +0000")
            .output()
            .unwrap();
        assert!(o.status.success(), "{o:?}");
        shas.push(git(&["rev-parse", "HEAD"]));
    }
    assert_ne!(
        shas[0], shas[1],
        "fake harness produced the same commit twice"
    );
}
