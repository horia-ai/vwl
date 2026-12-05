use crate::error::{Result, VwlError};
use crate::git::GitInspector;
use crate::skills::{install_all_skills, upsert_fenced_section};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// One rule for who runs the pre-commit gates: the commit hook runs them once; the agent running them too
/// paid for them 2-3x per session (#515). A literal macro so `concat!` can embed it in static role prompts.
#[macro_export]
macro_rules! developer_gates_rule {
    () => {
        "Do NOT run `vwl verify precommit` yourself: `git commit` runs the same scoped gates once through the pre-commit hook. Run only the acceptance command(s) and the test files you touched, then commit; if the commit is rejected, fix exactly the failures it names. If no pre-commit hook is installed, run `vwl verify precommit` once, immediately before the commit."
    };
}

pub const DEVELOPER_GATES_RULE: &str = developer_gates_rule!();

/// Supported VWL Node roles whose harness artifacts are provisioned during refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshNodeRole {
    SpecWriter,
    Developer,
    Validator,
}

impl RefreshNodeRole {
    pub fn all() -> Vec<Self> {
        vec![Self::SpecWriter, Self::Developer, Self::Validator]
    }

    pub fn parse_filter(raw: &str) -> Result<Vec<Self>> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "all" => Ok(Self::all()),
            "spec" | "specwriter" | "spec_writer" | "triage" => Ok(vec![Self::SpecWriter]),
            "dev" | "developer" | "worker" => Ok(vec![Self::Developer]),
            "validator" | "verifier" => Ok(vec![Self::Validator]),
            other => Err(VwlError::InvalidTask(format!(
                "Unsupported node role filter '{}'. Expected: all, spec_writer, developer, validator",
                other
            ))),
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::SpecWriter => "spec-writer",
            Self::Developer => "developer",
            Self::Validator => "validator",
        }
    }

    pub fn prompt_markdown(self) -> &'static str {
        match self {
            Self::SpecWriter => {
                "# VWL SpecWriter & Triage Node Role\n\n\
                 - Intake issues with `vwl triage <issue>` (`Validator:triage`) or interactive grilling (`vwl spec new`).\n\
                 - Reject vague/conversational acceptance criteria; require deterministic commands + base commit SHA.\n\
                 - Never access Org recovery keys or Stripe/treasury signing MCPs.\n"
            }
            Self::Developer => concat!(
                "# VWL Developer Node Role\n\n",
                "- Claim frontier tasks (`vwl frontier` -> `vwl dev --task <ID>` / `vwl work <ID>`).\n",
                "- Strictly follow TDD RED -> GREEN -> REFACTOR (`tdd-mutation-testing`, mutation >= 80%).\n",
                "- ",
                developer_gates_rule!(),
                "\n",
                "- Submit via `vwl wu submit <ID> --candidate <SHA>`.\n",
                "- Explicitly isolated from hidden held-out tests, Org recovery keys, and `@vwl/stripe-mcp`.\n"
            ),
            Self::Validator => {
                "# VWL Validator Node Role (6 Specialist Roles)\n\n\
                 - Operates with **0 implementer chat tokens** (`bounded-verifier`).\n\
                 - Covers `triage`, `regression` (`vwl regression analyze`), `integration`, `spec_drift` (`validator-adversarial-skeptic`), `security`, and `challenger` (`vwl verifier --specialist challenger`).\n\
                 - Also enforces `validator-wiring`, `validator-test-integrity`, `validator-targeted-mutation`, and `validator-shadow-smoke`.\n\
                 - Never mutates candidate commits and never attaches payment or implementer memory MCPs.\n"
            }
        }
    }
}

/// Supported harnesses for unified workspace refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshHarnessTarget {
    OpenCode,
    Claude,
    Gemini,
    Antigravity,
    Copilot,
    Codex,
}

impl RefreshHarnessTarget {
    pub fn expand(harness: &str) -> Result<Vec<Self>> {
        match harness.trim().to_ascii_lowercase().as_str() {
            "all" | "" => Ok(vec![
                Self::OpenCode,
                Self::Claude,
                Self::Gemini,
                Self::Antigravity,
                Self::Copilot,
                Self::Codex,
            ]),
            "opencode" => Ok(vec![Self::OpenCode]),
            "claude" => Ok(vec![Self::Claude]),
            "gemini" => Ok(vec![Self::Gemini]),
            "antigravity" => Ok(vec![Self::Antigravity]),
            "copilot" => Ok(vec![Self::Copilot]),
            "codex" => Ok(vec![Self::Codex]),
            other => Err(VwlError::InvalidTask(format!(
                "Unsupported harness '{}'. Supported: opencode, claude, gemini, antigravity, copilot, codex, all",
                other
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::Claude => "claude",
            Self::Gemini => "gemini",
            Self::Antigravity => "antigravity",
            Self::Copilot => "copilot",
            Self::Codex => "codex",
        }
    }
}

/// Options controlling unified `vwl harness refresh`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessRefreshOptions {
    pub harness: String,
    pub role: String,
    pub include_skills: bool,
    pub include_prompts: bool,
    pub include_subagents: bool,
    pub include_hooks: bool,
    pub include_git_hook: bool,
    pub include_mcp: bool,
}

impl Default for HarnessRefreshOptions {
    fn default() -> Self {
        Self {
            harness: "all".to_string(),
            role: "all".to_string(),
            include_skills: true,
            include_prompts: true,
            include_subagents: true,
            include_hooks: true,
            include_git_hook: true,
            include_mcp: true,
        }
    }
}

/// Deterministic summary of artifacts refreshed by `HarnessRefreshEngine`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HarnessRefreshReport {
    pub harnesses: Vec<String>,
    pub roles: Vec<String>,
    pub skills_paths: Vec<PathBuf>,
    pub prompts_paths: Vec<PathBuf>,
    pub subagents_paths: Vec<PathBuf>,
    pub hooks_paths: Vec<PathBuf>,
    pub mcp_paths: Vec<PathBuf>,
    pub secret_isolation_enforced: bool,
}

struct SlashCommandSpec {
    name: &'static str,
    description: &'static str,
    body: &'static str,
}

const SLASH_COMMANDS: &[SlashCommandSpec] = &[
    SlashCommandSpec {
        name: "spec",
        description: "Adversarial Spec Writer & Skeptic protocol (`vwl spec new|from-issue|review`)",
        body: "# /spec — VWL Adversarial Specification Gate\n\n\
               1. Grill requirements until acceptance criteria are executable shell/test commands.\n\
               2. Reject vague phrases ('clean code', 'looks good', 'as discussed').\n\
               3. Admit via `vwl spec new --id <ID> --objective \"...\" -a \"<cmd>\"` or `vwl spec from-issue <num>`.\n",
    },
    SlashCommandSpec {
        name: "triage",
        description: "Validator:Triage front-door intake (`vwl triage <issue>`)",
        body: "# /triage — VWL Issue Intake & Grounding\n\n\
               1. Ground issue references against real repo paths & reproducer commands.\n\
               2. Mint an ExecutionIdentity & IssueIntakeProof via `vwl triage <issue>`.\n",
    },
    SlashCommandSpec {
        name: "next",
        description: "What should I do next? (`vwl next`) role-aware next action",
        body: "# /next — What Is Next For My Role\n\n\
               Run `vwl whoami` (which Node and loop this session is) and `vwl next` and do exactly the one action it recommends; no arguments needed once the session has a Node (start the harness with `VWL_NODE=<alias>` or run `vwl node use <alias>`). Developer: `vwl take`; validator: `vwl validate`; spec writer: `/spec`.\n",
    },
    SlashCommandSpec {
        name: "dev",
        description: "Developer loop: claim, work in the isolated worktree, finish (`vwl take` / `vwl finish`)",
        body: "# /dev — VWL Developer Loop (you are the Developer Node)\n\n\
               1. `vwl take` (uses this session's Node; add `--node <alias>` only to override) claims the next ready task, creates the isolated worktree and prints its path plus the objective and acceptance commands.\n\
               2. Work ONLY in that worktree: write the failing test first, implement, keep fmt/clippy clean, commit with git. Read `TASK.md` there (it contains handoff notes if you continue someone else's work; treat those as unverified).\n\
               3. Run the acceptance commands yourself, then `vwl finish` (inside the worktree) to submit the candidate. It refuses if you made no commit.\n\
               4. Do NOT validate your own work: switch to /validate with a different Node.\n",
    },
    SlashCommandSpec {
        name: "validate",
        description: "Validator loop: independently verify the next candidate (`vwl validate`)",
        body: "# /validate — VWL Validator Loop (you are a Validator Node, never the developer)\n\n\
               1. `vwl next` shows candidates waiting for validation.\n\
               2. `vwl validate [--task <id>]` (as this session's validator Node) runs the task acceptance commands on the candidate in a clean checkout and records the Decision. It refuses if you are the Node that produced the work.\n\
               3. Never edit the candidate. Report the Decision (Confirmed / Rejected / Pending with INFRASTRUCTURE_ERROR) and, if Rejected, hand back to /dev with the failing command.\n",
    },
    SlashCommandSpec {
        name: "doctor",
        description: "Run all 12 VWL operational readiness predicates (`vwl doctor`)",
        body: "# /doctor — VWL Operational Readiness Gate\n\n\
               Run `vwl doctor` (or `vwl doctor --json`) and confirm `READY_FOR_GOVERNED_WORK` with `funds_moved=0`.\n",
    },
    SlashCommandSpec {
        name: "promote",
        description: "Human-governed canonical promotion (`vwl promote --yes`)",
        body: "# /promote — Linear Canonical Promotion Gate\n\n\
               Inspect `vwl branch` and `vwl status`; only advance `agent-main -> main` after explicit human sign-off (`vwl promote --yes`).\n",
    },
];

/// Non-destructive, idempotent workspace refresh engine for harnesses, skills, role prompts,
/// subagents, hooks, and role-scoped MCP templates.
pub struct HarnessRefreshEngine;

impl HarnessRefreshEngine {
    pub fn refresh(repo_root: &Path, opts: &HarnessRefreshOptions) -> Result<HarnessRefreshReport> {
        let targets = RefreshHarnessTarget::expand(&opts.harness)?;
        let roles = RefreshNodeRole::parse_filter(&opts.role)?;

        let mut report = HarnessRefreshReport {
            harnesses: targets.iter().map(|t| t.as_str().to_string()).collect(),
            roles: roles.iter().map(|r| r.slug().to_string()).collect(),
            secret_isolation_enforced: true,
            ..Default::default()
        };

        let mut skill_seen = BTreeSet::new();
        let mut prompt_seen = BTreeSet::new();
        let mut subagent_seen = BTreeSet::new();
        let mut hook_seen = BTreeSet::new();
        let mut mcp_seen = BTreeSet::new();

        for target in &targets {
            if opts.include_skills {
                for p in install_all_skills(repo_root, target.as_str())? {
                    if skill_seen.insert(p.clone()) {
                        report.skills_paths.push(p);
                    }
                }
            }

            if opts.include_prompts {
                for p in write_prompts_for_target(repo_root, *target, &roles)? {
                    if prompt_seen.insert(p.clone()) {
                        report.prompts_paths.push(p);
                    }
                }
            }

            if opts.include_subagents {
                for p in write_subagents_for_target(repo_root, *target, &roles)? {
                    if subagent_seen.insert(p.clone()) {
                        report.subagents_paths.push(p);
                    }
                }
            }

            if opts.include_mcp {
                for p in merge_mcp_for_target(repo_root, *target)? {
                    if mcp_seen.insert(p.clone()) {
                        report.mcp_paths.push(p);
                    }
                }
            }
        }

        if opts.include_hooks {
            let p = merge_agents_hooks(repo_root)?;
            if hook_seen.insert(p.clone()) {
                report.hooks_paths.push(p);
            }
            if opts.include_git_hook && repo_root.join(".git").exists() {
                if let Some(git_hook) = merge_git_precommit_hook(repo_root)? {
                    if hook_seen.insert(git_hook.clone()) {
                        report.hooks_paths.push(git_hook);
                    }
                }
            }
        }

        if opts.include_mcp {
            for p in write_role_scoped_mcp_templates(repo_root, &roles)? {
                if mcp_seen.insert(p.clone()) {
                    report.mcp_paths.push(p);
                }
            }
        }

        Ok(report)
    }
}

fn write_if_changed(path: &Path, content: &str) -> Result<PathBuf> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let unchanged = fs::read_to_string(path).is_ok_and(|cur| cur == content);
    if !unchanged {
        fs::write(path, content)?;
    }
    Ok(path.to_path_buf())
}

fn render_role_summary_block(roles: &[RefreshNodeRole]) -> String {
    let mut out = String::from("## VWL Node Roles & Slash Commands\n\n");
    for role in roles {
        out.push_str(role.prompt_markdown());
        out.push('\n');
    }
    out.push_str("## Protocol Commands\n");
    for cmd in SLASH_COMMANDS {
        out.push_str(&format!("- `/{}`: {}\n", cmd.name, cmd.description));
    }
    out
}

fn write_prompts_for_target(
    repo_root: &Path,
    target: RefreshHarnessTarget,
    roles: &[RefreshNodeRole],
) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    match target {
        RefreshHarnessTarget::Claude => {
            for cmd in SLASH_COMMANDS {
                let p = repo_root
                    .join(".claude")
                    .join("commands")
                    .join(format!("{}.md", cmd.name));
                paths.push(write_if_changed(&p, cmd.body)?);
            }
        }
        RefreshHarnessTarget::OpenCode => {
            for cmd in SLASH_COMMANDS {
                let p = repo_root
                    .join(".opencode")
                    .join("command")
                    .join(format!("{}.md", cmd.name));
                let content = format!(
                    "---\ndescription: \"{}\"\n---\n\n{}",
                    cmd.description, cmd.body
                );
                paths.push(write_if_changed(&p, &content)?);
            }
        }
        RefreshHarnessTarget::Gemini => {
            for cmd in SLASH_COMMANDS {
                let p = repo_root
                    .join(".gemini")
                    .join("commands")
                    .join(format!("vwl-{}.toml", cmd.name));
                let escaped = cmd.body.replace("\"\"\"", "\\\"\\\"\\\"");
                let content = format!(
                    "description = \"{}\"\nprompt = \"\"\"\n{}\n\"\"\"\n",
                    cmd.description, escaped
                );
                paths.push(write_if_changed(&p, &content)?);
            }
        }
        RefreshHarnessTarget::Antigravity | RefreshHarnessTarget::Codex => {
            for cmd in SLASH_COMMANDS {
                let p = repo_root
                    .join(".agents")
                    .join("commands")
                    .join(format!("{}.md", cmd.name));
                paths.push(write_if_changed(&p, cmd.body)?);
            }
            for role in roles {
                let p = repo_root
                    .join(".agents")
                    .join("prompts")
                    .join(format!("{}.md", role.slug()));
                paths.push(write_if_changed(&p, role.prompt_markdown())?);
            }
            if target == RefreshHarnessTarget::Codex {
                let agents_md = repo_root.join("AGENTS.md");
                let existing = if agents_md.exists() {
                    fs::read_to_string(&agents_md)?
                } else {
                    String::new()
                };
                let updated = upsert_fenced_section(
                    &existing,
                    "<!-- VWL:CODEX:START -->",
                    "<!-- VWL:CODEX:END -->",
                    &render_role_summary_block(roles),
                );
                paths.push(write_if_changed(&agents_md, &updated)?);
            }
        }
        RefreshHarnessTarget::Copilot => {
            for cmd in SLASH_COMMANDS {
                let p = repo_root
                    .join(".github")
                    .join("prompts")
                    .join(format!("{}.prompt.md", cmd.name));
                let content = format!(
                    "---\ndescription: \"{}\"\n---\n\n{}",
                    cmd.description, cmd.body
                );
                paths.push(write_if_changed(&p, &content)?);
            }
            for role in roles {
                let p = repo_root
                    .join(".github")
                    .join("instructions")
                    .join(format!("vwl-{}.instructions.md", role.slug()));
                let content = format!("---\napplyTo: \"**\"\n---\n\n{}", role.prompt_markdown());
                paths.push(write_if_changed(&p, &content)?);
            }
            let copilot_md = repo_root.join(".github").join("copilot-instructions.md");
            let existing = if copilot_md.exists() {
                fs::read_to_string(&copilot_md)?
            } else {
                String::new()
            };
            let updated = upsert_fenced_section(
                &existing,
                "<!-- VWL:HARNESS-REFRESH:START -->",
                "<!-- VWL:HARNESS-REFRESH:END -->",
                &render_role_summary_block(roles),
            );
            paths.push(write_if_changed(&copilot_md, &updated)?);
        }
    }
    Ok(paths)
}

fn write_subagents_for_target(
    repo_root: &Path,
    target: RefreshHarnessTarget,
    roles: &[RefreshNodeRole],
) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let dir = match target {
        RefreshHarnessTarget::Claude => repo_root.join(".claude").join("agents"),
        RefreshHarnessTarget::OpenCode => repo_root.join(".opencode").join("agent"),
        RefreshHarnessTarget::Antigravity
        | RefreshHarnessTarget::Gemini
        | RefreshHarnessTarget::Codex => repo_root.join(".agents").join("subagents"),
        RefreshHarnessTarget::Copilot => repo_root.join(".github").join("agents"),
    };

    for role in roles {
        let filename = match target {
            RefreshHarnessTarget::Copilot => format!("vwl-{}.agent.md", role.slug()),
            _ => format!("vwl-{}.md", role.slug()),
        };
        let content = format!(
            "---\nname: vwl-{}\ndescription: \"Isolated VWL {} Node subagent\"\n---\n\n{}",
            role.slug(),
            role.slug(),
            role.prompt_markdown()
        );
        paths.push(write_if_changed(&dir.join(filename), &content)?);
    }
    Ok(paths)
}

fn merge_agents_hooks(repo_root: &Path) -> Result<PathBuf> {
    let hooks_path = repo_root.join(".agents").join("hooks.json");
    let mut root: Value = if hooks_path.exists() {
        let raw = fs::read_to_string(&hooks_path)?;
        let parsed: Value = serde_json::from_str(&raw).map_err(|e| {
            VwlError::SerializationError(format!(
                "Refusing to overwrite malformed .agents/hooks.json: {}",
                e
            ))
        })?;
        if !parsed.is_object() {
            return Err(VwlError::SerializationError(
                "Refusing to overwrite non-object .agents/hooks.json".to_string(),
            ));
        }
        parsed
    } else {
        json!({})
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| VwlError::SerializationError("Expected JSON object".to_string()))?;

    obj.insert(
        "vwl-readiness-check".to_string(),
        json!({
            "SessionStart": [
                {
                    "type": "command",
                    "command": "command -v vwl >/dev/null 2>&1 && vwl doctor || echo 'VWL: run npx @horia-ai/vwl doctor'",
                    "timeout": 15
                }
            ]
        }),
    );

    let pretty = serde_json::to_string_pretty(&root)
        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
    write_if_changed(&hooks_path, &(pretty + "\n"))
}

fn merge_git_precommit_hook(repo_root: &Path) -> Result<Option<PathBuf>> {
    let hook_path = repo_root.join(".git").join("hooks").join("pre-commit");
    if !hook_path.exists() {
        let installed = GitInspector::install_precommit_hook(repo_root)?;
        return Ok(Some(installed));
    }

    let existing = fs::read_to_string(&hook_path)?;
    if existing.contains("vwl verify precommit") && !existing.contains("# VWL:PRECOMMIT:START") {
        // Legacy VWL-owned hook without user customization: upgrade atomically.
        let installed = GitInspector::install_precommit_hook(repo_root)?;
        return Ok(Some(installed));
    }

    let vwl_block =
        "vwl verify precommit || { echo '[VWL] Pre-commit verification gate failed!'; exit 1; }";
    let updated = if existing.trim().is_empty() {
        format!(
            "#!/bin/sh\nset -e\n{}",
            upsert_fenced_section(
                "",
                "# VWL:PRECOMMIT:START",
                "# VWL:PRECOMMIT:END",
                vwl_block
            )
        )
    } else {
        upsert_fenced_section(
            &existing,
            "# VWL:PRECOMMIT:START",
            "# VWL:PRECOMMIT:END",
            vwl_block,
        )
    };
    write_if_changed(&hook_path, &updated)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&hook_path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&hook_path, perms)?;
    }
    Ok(Some(hook_path))
}

fn write_role_scoped_mcp_templates(
    repo_root: &Path,
    roles: &[RefreshNodeRole],
) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    let mcp_dir = repo_root.join(".vwl").join("mcp");

    for role in roles {
        let (filename, payload) = match role {
            RefreshNodeRole::SpecWriter => (
                "spec-writer.json",
                json!({
                    "role": "spec_writer",
                    "isolatedDisallowed": ["vwl-stripe", "org-recovery-key"],
                    "mcpServers": {
                        "github": {
                            "command": "npx",
                            "args": ["-y", "@modelcontextprotocol/server-github"],
                            "env": { "GITHUB_PERSONAL_ACCESS_TOKEN": "${GH_TOKEN}" }
                        }
                    }
                }),
            ),
            RefreshNodeRole::Developer => (
                "developer.json",
                json!({
                    "role": "developer",
                    "isolatedDisallowed": ["vwl-stripe", "held-out-tests", "org-recovery-key"],
                    "mcpServers": {}
                }),
            ),
            RefreshNodeRole::Validator => (
                "validator.json",
                json!({
                    "role": "validator",
                    "isolatedDisallowed": ["vwl-stripe", "implementer-chat-memory", "org-recovery-key"],
                    "mcpServers": {}
                }),
            ),
        };
        let mut payload = payload;
        let profile =
            crate::extensions::ExtensionRegistry::new(repo_root).role_profile(match role {
                RefreshNodeRole::SpecWriter => "spec_writer",
                RefreshNodeRole::Developer => "developer",
                RefreshNodeRole::Validator => "validator",
            })?;
        if !profile.mcps.is_empty() || !profile.skills.is_empty() {
            let obj = payload.as_object_mut().expect("role profile is an object");
            if !profile.mcps.is_empty() {
                let servers = obj
                    .entry("mcpServers")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .expect("mcpServers is an object");
                for m in &profile.mcps {
                    let (cmd, args) = m.command.split_first().expect("non-empty command");
                    servers.insert(
                        m.name.clone(),
                        json!({ "command": cmd, "args": args, "env": m.env }),
                    );
                }
            }
            if !profile.skills.is_empty() {
                obj.insert("extensionSkills".to_string(), json!(profile.skills));
            }
        }
        let pretty = serde_json::to_string_pretty(&payload)
            .map_err(|e| VwlError::SerializationError(e.to_string()))?;
        paths.push(write_if_changed(&mcp_dir.join(filename), &(pretty + "\n"))?);
    }

    let operator = json!({
        "role": "treasury_operator_only",
        "warning": "NEVER attach vwl-stripe inside Developer or Validator sandboxes.",
        "mcpServers": {
            "vwl-stripe": {
                "command": "node",
                "args": ["packages/stripe-mcp/dist/index.js"],
                "env": { "STRIPE_SECRET_KEY": "${STRIPE_SECRET_KEY}" }
            }
        }
    });
    let pretty_op = serde_json::to_string_pretty(&operator)
        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
    paths.push(write_if_changed(
        &mcp_dir.join("operator-treasury.json"),
        &(pretty_op + "\n"),
    )?);

    Ok(paths)
}

fn merge_json_mcp_file(
    path: &Path,
    top_key: &str,
    server_name: &str,
    entry: Value,
) -> Result<PathBuf> {
    let mut root: Value = if path.exists() {
        let raw = fs::read_to_string(path)?;
        let parsed: Value = serde_json::from_str(&raw).map_err(|e| {
            VwlError::SerializationError(format!(
                "Refusing to overwrite malformed {}: {}",
                path.display(),
                e
            ))
        })?;
        if !parsed.is_object() {
            return Err(VwlError::SerializationError(format!(
                "Refusing to overwrite non-object {}",
                path.display()
            )));
        }
        parsed
    } else {
        json!({})
    };

    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| VwlError::SerializationError("Expected JSON object".to_string()))?;
    if !root_obj.get(top_key).is_some_and(|v| v.is_object()) {
        root_obj.insert(top_key.to_string(), json!({}));
    }
    if let Some(servers) = root_obj.get_mut(top_key).and_then(|v| v.as_object_mut()) {
        // Non-destructive: keep user's custom servers and never overwrite existing entry of another type;
        // upsert VWL's safe github read entry cleanly.
        servers.entry(server_name.to_string()).or_insert(entry);
    }

    let pretty = serde_json::to_string_pretty(&root)
        .map_err(|e| VwlError::SerializationError(e.to_string()))?;
    write_if_changed(path, &(pretty + "\n"))
}

fn merge_mcp_for_target(repo_root: &Path, target: RefreshHarnessTarget) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    match target {
        RefreshHarnessTarget::Claude => {
            paths.push(merge_json_mcp_file(
                &repo_root.join(".mcp.json"),
                "mcpServers",
                "github",
                json!({
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-github"],
                    "env": { "GITHUB_PERSONAL_ACCESS_TOKEN": "${GH_TOKEN}" }
                }),
            )?);
        }
        RefreshHarnessTarget::OpenCode => {
            paths.push(merge_json_mcp_file(
                &repo_root.join("opencode.json"),
                "mcp",
                "github",
                json!({
                    "type": "local",
                    "command": ["npx", "-y", "@modelcontextprotocol/server-github"],
                    "enabled": true
                }),
            )?);
        }
        RefreshHarnessTarget::Copilot => {
            paths.push(merge_json_mcp_file(
                &repo_root.join(".vscode").join("mcp.json"),
                "servers",
                "github",
                json!({
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-github"],
                    "env": { "GITHUB_PERSONAL_ACCESS_TOKEN": "${GH_TOKEN}" }
                }),
            )?);
        }
        RefreshHarnessTarget::Codex => {
            let codex_cfg = repo_root.join(".codex").join("config.toml");
            let existing = if codex_cfg.exists() {
                fs::read_to_string(&codex_cfg)?
            } else {
                String::new()
            };
            let toml_block = "[mcp_servers.github]\ncommand = \"npx\"\nargs = [\"-y\", \"@modelcontextprotocol/server-github\"]\nenv_vars = [\"GH_TOKEN\"]\n";
            let updated =
                upsert_fenced_section(&existing, "# VWL:MCP:START", "# VWL:MCP:END", toml_block);
            paths.push(write_if_changed(&codex_cfg, &updated)?);
        }
        RefreshHarnessTarget::Gemini | RefreshHarnessTarget::Antigravity => {
            paths.push(merge_json_mcp_file(
                &repo_root.join(".vwl").join("mcp").join("gemini-mcp.json"),
                "mcpServers",
                "github",
                json!({
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-github"],
                    "env": { "GITHUB_PERSONAL_ACCESS_TOKEN": "${GH_TOKEN}" }
                }),
            )?);
        }
    }
    Ok(paths)
}
