use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use vwl_core::git::GitInspector;
use vwl_core::key_custody;
use vwl_core::kit::{Kit, KitInstallState};
use vwl_core::pages::{PagesConfig, PagesInstallOptions, PagesInstaller};
use vwl_core::project_repo::ProjectRepo;
use vwl_core::readiness::{
    AutonomyMode, DoctorEngine, DoctorStatus, GitHubPrincipal, InitOptions, InitPipeline,
};
use vwl_core::taxonomy::{Mode, NodeRegistryStore, ValidatorRole};
use vwl_core::{HarnessRefreshEngine, HarnessRefreshOptions, HostProvenance, Result, VwlError};

const TOTAL_STEPS: usize = 9;

#[derive(Clone)]
enum StepStatus {
    Done,
    AlreadyDone,
    Skipped(String),
}

impl StepStatus {
    fn render(&self) -> String {
        match self {
            Self::Done => "done".to_string(),
            Self::AlreadyDone => "already done".to_string(),
            Self::Skipped(reason) => format!("skipped ({reason})"),
        }
    }
}

pub(crate) fn run(start_dir: &Path, yes: bool, harness: &str, profile: &str) -> Result<()> {
    let setup_preexisting = GitInspector::find_repo_root(start_dir)
        .ok()
        .is_some_and(|root| root.join(".vwl").join("gates.yaml").exists());
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    print_step(
        1,
        &format!("detect os/arch ({os}/{arch}, profile={profile})"),
        if setup_preexisting {
            StepStatus::AlreadyDone
        } else {
            StepStatus::Done
        },
    );

    let (repo_root, git_status) = ensure_git_repo(start_dir, yes)?;
    print_step(2, "git repository", git_status.clone());

    let _ = key_custody::ensure_private_material_ignored(&repo_root);

    let init_needed = !repo_root.join(".vwl").join("gates.yaml").exists();
    if init_needed {
        let _ = InitPipeline::run(
            &repo_root,
            &InitOptions {
                org_name: None,
                repo_name: repo_root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name.to_string()),
                principal: GitHubPrincipal {
                    github_user_id: 1,
                    login: "operator".to_string(),
                    role: "owner".to_string(),
                    recorded_at: now_secs(),
                },
                autonomy_mode: AutonomyMode::Assisted,
                force: false,
                install_hooks: true,
                now: now_secs(),
            },
        )?;
    }
    let default_name = repo_root.file_name().and_then(|name| name.to_str());
    let _ = ProjectRepo::ensure_project_yaml_repository(&repo_root, default_name)?;
    print_step(
        3,
        &format!("initialize VWL (harness={harness})"),
        if init_needed {
            StepStatus::Done
        } else {
            StepStatus::AlreadyDone
        },
    );

    let nodes_created = ensure_required_nodes(&repo_root, now_secs())?;
    print_step(
        4,
        "ensure nodes (spec_writer, developer, validator)",
        if nodes_created.is_empty() {
            StepStatus::AlreadyDone
        } else {
            StepStatus::Done
        },
    );

    let refresh_already_done = harness_artifacts_ready(&repo_root, harness);
    let _ = key_custody::ensure_private_material_ignored(&repo_root);
    let _ = HarnessRefreshEngine::refresh(
        &repo_root,
        &HarnessRefreshOptions {
            harness: harness.to_string(),
            role: "all".to_string(),
            ..Default::default()
        },
    )?;
    print_step(
        5,
        &format!("harness refresh ({harness})"),
        if refresh_already_done {
            StepStatus::AlreadyDone
        } else {
            StepStatus::Done
        },
    );

    let pages_cfg = PagesConfig::load(&repo_root)?;
    let pages_already_installed = pages_cfg.is_some();
    if !pages_already_installed {
        let _ = PagesInstaller::install(
            &repo_root,
            &PagesInstallOptions {
                with_workflow: true,
                now: now_secs(),
                ..Default::default()
            },
        )?;
    }
    let _ = PagesInstaller::sync_projection(&repo_root)?.ok_or_else(|| {
        VwlError::InvalidTask("Repo Pages not installed (run `vwl pages install`)".to_string())
    })?;
    print_step(
        6,
        "repo pages (docs/vwl + workflow)",
        if pages_already_installed {
            StepStatus::AlreadyDone
        } else {
            StepStatus::Done
        },
    );

    let kit_report = Kit::install(&repo_root, false)?;
    let kit_already_done = kit_report.manifest.state == KitInstallState::Unchanged
        && kit_report
            .skills
            .iter()
            .all(|item| item.state == KitInstallState::Unchanged);
    print_step(
        7,
        "project VWL kit (.vwl/kit)",
        if kit_already_done {
            StepStatus::AlreadyDone
        } else {
            StepStatus::Done
        },
    );

    let doctor_report = DoctorEngine::check(&repo_root, now_secs())?;
    if doctor_report.status == DoctorStatus::ReadyForGovernedWork {
        let setup_already_done = matches!(git_status, StepStatus::AlreadyDone)
            && !init_needed
            && nodes_created.is_empty()
            && refresh_already_done
            && pages_already_installed
            && kit_already_done;
        print_step(
            8,
            &format!("doctor ({})", doctor_report.status.label()),
            if setup_already_done {
                StepStatus::AlreadyDone
            } else {
                StepStatus::Done
            },
        );
        print_step(
            9,
            "summary",
            if setup_already_done {
                StepStatus::AlreadyDone
            } else {
                StepStatus::Done
            },
        );
    } else {
        print_step(
            8,
            &format!("doctor ({})", doctor_report.status.label()),
            StepStatus::Skipped("repository is not ready".to_string()),
        );
        return Err(VwlError::VerificationFailed(
            "`vwl setup` completed, but doctor did not report READY_FOR_GOVERNED_WORK".to_string(),
        ));
    }

    print_summary(&repo_root);
    Ok(())
}

fn ensure_git_repo(start_dir: &Path, yes: bool) -> Result<(PathBuf, StepStatus)> {
    match GitInspector::find_repo_root(start_dir) {
        Ok(repo_root) => Ok((repo_root, StepStatus::AlreadyDone)),
        Err(VwlError::NotAGitRepository(_)) if yes => {
            let output = Command::new("git")
                .arg("init")
                .current_dir(start_dir)
                .output()
                .map_err(|e| VwlError::GitCommandFailed(e.to_string()))?;
            if !output.status.success() {
                return Err(VwlError::GitCommandFailed(format!(
                    "git init failed: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            Ok((GitInspector::find_repo_root(start_dir)?, StepStatus::Done))
        }
        Err(VwlError::NotAGitRepository(_)) => {
            print_step(
                2,
                "git repository",
                StepStatus::Skipped("run `git init` first, or re-run with `--yes`".to_string()),
            );
            Err(VwlError::InvalidTask(
                "This directory is not a Git repository. Run `git init` first, then re-run `vwl setup` (or pass `--yes` to let VWL initialize Git for you).".to_string(),
            ))
        }
        Err(err) => Err(err),
    }
}

fn ensure_required_nodes(repo_root: &Path, now: u64) -> Result<Vec<String>> {
    let registry = NodeRegistryStore::new(repo_root);
    let nodes = registry.list_nodes()?;
    let mut used_aliases: HashSet<String> = nodes.iter().map(|node| node.alias.clone()).collect();
    let mut created = Vec::new();
    let host = HostProvenance::detect();

    for mode in [Mode::SpecWriter, Mode::Developer, Mode::Validator] {
        if nodes.iter().any(|node| node.mode == mode) {
            continue;
        }
        let alias = next_available_alias(mode, &used_aliases);
        let profile = registry.register_node(
            &alias,
            mode,
            match mode {
                Mode::Validator => ValidatorRole::all(),
                _ => Vec::new(),
            },
            display_name(mode),
            Some(host.host_id.clone()),
            now,
        )?;
        used_aliases.insert(alias.clone());
        created.push(profile.alias);
    }

    Ok(created)
}

fn next_available_alias(mode: Mode, used_aliases: &HashSet<String>) -> String {
    let mut next = match mode {
        Mode::SpecWriter => 1,
        Mode::Developer => 101,
        Mode::Validator => 201,
    };

    loop {
        let alias = format!("N{next:03}");
        if !used_aliases.contains(&alias) {
            return alias;
        }
        next += 1;
    }
}

fn display_name(mode: Mode) -> &'static str {
    match mode {
        Mode::SpecWriter => "Setup Spec Writer",
        Mode::Developer => "Setup Developer",
        Mode::Validator => "Setup Validator",
    }
}

fn harness_artifacts_ready(repo_root: &Path, harness: &str) -> bool {
    let mut required = vec![repo_root.join(".vwl").join("mcp").join("developer.json")];
    match harness.trim().to_ascii_lowercase().as_str() {
        "opencode" => required.push(
            repo_root
                .join(".opencode")
                .join("agent")
                .join("vwl-developer.md"),
        ),
        "claude" => required.push(
            repo_root
                .join(".claude")
                .join("agents")
                .join("vwl-developer.md"),
        ),
        "gemini" | "antigravity" | "codex" => required.push(
            repo_root
                .join(".agents")
                .join("subagents")
                .join("vwl-developer.md"),
        ),
        "copilot" => required.push(
            repo_root
                .join(".github")
                .join("agents")
                .join("vwl-developer.agent.md"),
        ),
        "all" => {
            required.push(
                repo_root
                    .join(".opencode")
                    .join("agent")
                    .join("vwl-developer.md"),
            );
            required.push(
                repo_root
                    .join(".claude")
                    .join("agents")
                    .join("vwl-developer.md"),
            );
            required.push(
                repo_root
                    .join(".agents")
                    .join("subagents")
                    .join("vwl-developer.md"),
            );
            required.push(
                repo_root
                    .join(".github")
                    .join("agents")
                    .join("vwl-developer.agent.md"),
            );
        }
        _ => return false,
    }
    required.into_iter().all(|path| path.exists())
}

fn print_summary(repo_root: &Path) {
    let key_status = key_custody::key_status(repo_root);
    println!(
        "Private keys live under: {}",
        key_status.key_home.as_deref().unwrap_or("(disabled)")
    );
    println!(
        "Nothing is uploaded anywhere by `vwl setup`; it only writes local files in this repository and your VWL home."
    );
    println!("Try next:");
    println!("  vwl demo wow");
    println!("  vwl spec new --id TASK-001 --objective \"Describe the task\" -a \"cargo test\"");
    println!("  vwl feedback prepare");
}

fn print_step(step: usize, what: &str, status: StepStatus) {
    println!("[{step}/{TOTAL_STEPS}] {what}: {}", status.render());
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
