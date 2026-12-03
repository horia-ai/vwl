use crate::error::{Result, VwlError};
use std::fs;
use std::path::{Path, PathBuf};

pub struct SkillDef {
    pub name: &'static str,
    pub description: &'static str,
    pub content: &'static str,
}

pub const SKILLS: &[SkillDef] = &[
    SkillDef {
        name: "tdd-mutation-testing",
        description: "Enforce strict Test-Driven Development and Stryker mutation testing (>=80%)",
        content: "# TDD & Mutation Testing Protocol\n1. RED: Failing test first.\n2. GREEN: Minimal production code.\n3. REFACTOR: Clean code & types.\n4. MUTATE: Stryker mutation score >= 80% with zero surviving mutants.",
    },
    SkillDef {
        name: "bounded-verifier",
        description: "Execute independent verification receiving zero implementer conversational context",
        content: "# Independent Verifier Protocol\n1. Receive only Task, acceptance, base commit, and candidate diff.\n2. Zero implementer chat delivered.\n3. Execute acceptance commands and output structured Proof DTO.",
    },
    SkillDef {
        name: "economic-conservation",
        description: "Enforce WORK token conservation invariants across all transitions (Gate 5)",
        content: "# Economic Conservation Rules\nTotal WORK = Liquid + ProjectLocked + Reserved + Earned + Vesting.\nNo unauthorized inflation or discretionary balance changes.",
    },
    SkillDef {
        name: "dex-liquidity-rules",
        description: "Uniswap v3 concentrated liquidity pairing and Gate 10 public liquidity checks",
        content: "# DEX Liquidity Rules\n1 USD = 1,000 WORK (0.001 USD per WORK).\nPublic liquidity requires formal verification and decoupled floating rates.",
    },
    SkillDef {
        name: "repo-bootstrap-initializer",
        description: "Autonomous agent skill to initialize VWL, inspect languages, generate and validate .vwl/gates.yaml, setup git pre-commit hooks, and commit baseline configuration",
        content: "# VWL Repository Bootstrap & Initializer Protocol\n\n## 1. Readiness Detection\nCheck whether the current repository has VWL initialized and verified:\n- If '.vwl/gates.yaml' is missing or baseline gates are unverified, run 'vwl bootstrap --harness <harness>'.\n- Verify '.git/hooks/pre-commit' is present and executable.\n- Verify node credential exists in '.vwl/identity/credential.yaml'.\n\n## 2. Deterministic Static Gate Validation\n- Inspect discovered gates in '.vwl/gates.yaml'. Ensure every precommit gate executes a static, predictable toolchain command.\n- Run 'vwl verify precommit' on the current codebase to validate that all manual gates pass on the clean base.\n- If any gate fails, adjust '.vwl/gates.yaml' or fix repository baseline defects before proceeding.\n\n## 3. Baseline Commit & Task Execution\n- Once all gates pass cleanly, stage and commit the bootstrap files ('git add .vwl .git/hooks/pre-commit && git commit -m \"chore(vwl): bootstrap VWL protocol gates and skills\"').\n- Ingest verified tasks with 'vwl task add <spec.yaml> --skeptic'.\n- Launch worker loop with 'vwl worker run --role developer'.",
    },
    SkillDef {
        name: "validator-wiring",
        description: "Specialist validator proving real runtime path reachability, route registration, and module linkage (Gate 14)",
        content: "# Validator Skill: Wiring Proof (Gate 14)\n\n## Purpose\nProves implementation is actively wired and reachable through the intended runtime path, not merely invoked in isolated synthetic unit tests.\n\n## Verification Rules\n1. Inspect candidate diff for real wiring points (route registration, dependency injection, CLI commands, event listeners).\n2. Execute end-to-end wiring tests or symbol link checks.\n3. Fail if behavior exists in isolation without active integration.\n4. Emit structured Proof with gate='wiring' and plane=Deterministic.",
    },
    SkillDef {
        name: "validator-test-integrity",
        description: "Specialist validator detecting test/oracle relaxation, weakened assertions, and mock abuse (Gate 15)",
        content: "# Validator Skill: Test Integrity Gate (Gate 15)\n\n## Purpose\nSurfaces and prevents test or oracle relaxation where tests are weakened simply to let an improper candidate pass.\n\n## Detection Invariants\n1. Check for deleted or commented-out assertion statements.\n2. Flag inflated timeouts, loosened property ranges, or catch-all exception swallows.\n3. Verify test assertions check real invariants rather than echo implementation output.\n4. Emit structured Proof or Challenge with reproducer artifact if tests are degraded.",
    },
    SkillDef {
        name: "validator-targeted-mutation",
        description: "Specialist validator executing targeted mutation analysis against modified lines and evaluating survivors (Gate 16)",
        content: "# Validator Skill: Targeted Mutation (Gate 16)\n\n## Purpose\nValidates test rigor against candidate diffs using automated fault injection (Stryker / cargo-mutants).\n\n## Protocol\n1. Target mutation strictly to modified lines, branches, and affected test suites.\n2. Require minimum mutation score threshold (>=80%).\n3. Analyze surviving mutants: distinguish genuine behavioral escapes from equivalent mutants.\n4. Emit structured Proof with gate='mutation-targeted' and survivor analysis.",
    },
    SkillDef {
        name: "validator-adversarial-skeptic",
        description: "Specialist validator performing adversarial judgment evaluation for edge cases and spec drift (Plane 1)",
        content: "# Validator Skill: Adversarial Skeptic (Plane 1 Judgment)\n\n## Purpose\nAdversarial evaluation testing boundary conditions, unstated assumptions, and conversational leakage.\n\n## Checklist\n1. Task self-containment: Reject dependencies on implementer chat or session memory.\n2. Boundary probing: Test zero/nil/empty, overflow, concurrency, and timeout conditions.\n3. Candidate isolation: Never rewrite candidate code; report defects through structured Challenge.\n4. Emit structured Proof with plane=Judgment.",
    },
    SkillDef {
        name: "validator-shadow-smoke",
        description: "Specialist validator executing read-only shadow traffic and isolated deployment smoke verification (Gate 18 & 19)",
        content: "# Validator Skill: Shadow Traffic & Smoke Contract (Gate 18 & 19)\n\n## Purpose\nValidate candidate in containerized smoke/deployment and mirrored traffic without production state mutation.\n\n## Safety Invariants\n1. Read-only execution: Mutation calls MUST be rejected or mocked.\n2. Side-effect suppression: External webhooks, emails, and database writes suppressed.\n3. Bounded execution: Enforce request limit and duration timeouts.\n4. Emit structured Proof with gate='deployment-shadow'.",
    },
    SkillDef {
        name: "spec-writer-adversarial-skeptic",
        description: "Adversarial spec writer that grills user with rigorous questions or auto-reviews reproducible issues into verifiable tasks",
        content: "# Adversarial Spec Writer & Skeptic Protocol (Gate 0)\n\n## 1. Dual-Path Specification Protocol\n- **Path A (New Features & Ambiguous Specs)**: Grilling Interview. The agent refuses subjective or conversational drift ('clean code', 'as discussed') and grills the user until falsifiable commands and system invariants are defined.\n- **Path B (Reproducible Bugs & GitHub Issues)**: Ingest via `vwl spec from-issue <id>`. If reproducible with clear test commands (`cargo test`, `npm test`), auto-admit via Skeptic self-review with zero human interrogation.\n- **Path C (Roll-Forward Regressions)**: Ingest via `vwl spec repair <incident-id>`. Self-reviews the reproducer test and admits to the Work Frontier.\n\n## 2. Invariant Checklist\n1. Falsifiability: Deterministic command assertion.\n2. Invariants: Explicit data constraints that must not break.\n3. Base SHA: Canonical Git base SHA (HEAD).\n4. Self-Containment: Zero conversational dependencies.\n\n## 3. Spec Ingestion\nWrite `.vwl/ledger/tasks/<task_id>.yaml` and admit via `vwl task add <file> --skeptic` or `vwl spec new`.",
    },
    SkillDef {
        name: "triage-intake",
        description: "Validator:Triage front-door protocol (/triage) for grounded IssueIntakeProof classification and segregated queue routing",
        content: "# Validator:Triage Front-Door (/triage)\n\n1. Never route external issues straight to Development.\n2. Claim a `TriageSlot` via `vwl triage <issue> [--file ...] [--repro ...]`.\n3. Ground classification against existing repository files or reproducer commands and emit `IssueIntakeProof` + `vwl.triage/v1` `RoleWorkLedger`.\n4. Route `READY_FOR_SPEC` strictly to `SPEC_QUEUE` and ambiguous intent to `HUMAN_QUEUE` (`HumanEscalation`).",
    },
    SkillDef {
        name: "init-readiness",
        description: "Harness-first /init initialization pipeline (Discover -> Plan -> Approve -> Apply -> Verify) with zero financial side effects",
        content: "# Harness-First /init Readiness Pipeline (/init)\n\n1. Run `vwl init [--org <org>]` to execute idempotent `Discover -> Plan -> Apply`.\n2. Prepare hierarchical `Org -> Repo -> Project` bindings, `GitHubPrincipal`, `AutonomyMode`, `GitPublicationPolicy` (`agent-main`), in-memory PDK + `KeyEnvelope`s, and non-destructive `GitHubIacPlan`.\n3. Verify zero plaintext PDK files and zero financial fund movement during initialization.",
    },
    SkillDef {
        name: "doctor-check",
        description: "12-predicate VWL operational readiness diagnostic gate (/doctor -> READY_FOR_GOVERNED_WORK)",
        content: "# VWL /doctor Readiness Gate (/doctor)\n\nRun `vwl doctor` before autonomous execution to verify all 12 readiness predicates (ProtocolProfile, CryptoSuite/PDK, OrgRecovery unwrap, encrypted RuntimeLedger, Checkpoint replay, Queues/FSM, Claims/CAS, 8 Base RolePlans, GitHub IaC projection-is-not-authority, Escalations, Harness adapters, Node eligibility) report `READY_FOR_GOVERNED_WORK`.",
    },
    SkillDef {
        name: "promote-release",
        description: "Human-governed promotion protocol (/promote, /branch) advancing main linearly from agent-main",
        content: "# Human-Governed Promotion & Linear Git (/promote & /branch)\n\n1. Canonicalizer advances `agent-main` exclusively via atomic expected-parent linear CAS (`STALE_PARENT` triggers `RE_EXECUTE`, never rebase or merge commit).\n2. Inspect policy with `vwl branch` and promote confirmed work (`agent-main -> main`) only with explicit human approval (`vwl promote --yes --actor human:<login>`).",
    },
];

pub fn list_skills() -> Vec<(&'static str, &'static str)> {
    SKILLS.iter().map(|s| (s.name, s.description)).collect()
}

/// Replace an existing fenced block `[start_marker .. end_marker]` or append it idempotently,
/// preserving all surrounding user-authored content untouched.
pub fn upsert_fenced_section(
    existing: &str,
    start_marker: &str,
    end_marker: &str,
    body: &str,
) -> String {
    let clean_body = body.trim();
    let fenced = format!("{}\n{}\n{}\n", start_marker, clean_body, end_marker);
    if let Some(start_idx) = existing.find(start_marker) {
        if let Some(rel_end) = existing[start_idx..].find(end_marker) {
            let end_idx = start_idx + rel_end + end_marker.len();
            let before = existing[..start_idx].trim_end_matches('\n');
            let after = existing[end_idx..].trim_start_matches('\n');
            let mut out = String::new();
            if !before.is_empty() {
                out.push_str(before);
                out.push_str("\n\n");
            }
            out.push_str(&fenced);
            if !after.is_empty() {
                out.push('\n');
                out.push_str(after);
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            return out;
        }
    }

    if existing.trim().is_empty() {
        fenced
    } else {
        let mut out = existing.trim_end().to_string();
        out.push_str("\n\n");
        out.push_str(&fenced);
        out
    }
}

pub fn install_skill(repo_root: &Path, skill_name: &str, harness: &str) -> Result<Vec<PathBuf>> {
    if skill_name == "all" {
        return install_all_skills(repo_root, harness);
    }
    let skill = SKILLS
        .iter()
        .find(|s| s.name == skill_name)
        .ok_or_else(|| VwlError::InvalidTask(format!("Unknown skill '{}'", skill_name)))?;

    let mut installed = Vec::new();
    let harnesses: Vec<&str> = if harness == "all" {
        vec!["opencode", "claude", "copilot", "gemini", "antigravity"]
    } else {
        vec![harness]
    };
    let doc = format!(
        "---\nname: {}\ndescription: {}\n---\n\n{}\n",
        skill.name, skill.description, skill.content
    );
    let write_skill_md = |dir: PathBuf| -> Result<PathBuf> {
        fs::create_dir_all(&dir)?;
        let file = dir.join("SKILL.md");
        fs::write(&file, &doc)?;
        Ok(file)
    };

    for h in harnesses {
        match h {
            "opencode" => {
                // Install into .vwl/skills/<name>/SKILL.md & .opencode/skills/<name>/SKILL.md
                installed.push(write_skill_md(
                    repo_root.join(".vwl").join("skills").join(skill.name),
                )?);
                installed.push(write_skill_md(
                    repo_root.join(".opencode").join("skills").join(skill.name),
                )?);
            }
            "claude" => {
                installed.push(write_skill_md(
                    repo_root.join(".claude").join("skills").join(skill.name),
                )?);
            }
            "gemini" => {
                installed.push(write_skill_md(
                    repo_root.join(".gemini").join("skills").join(skill.name),
                )?);
                if harness != "all" {
                    // When targeting Gemini/Antigravity explicitly, also populate .agents/skills/
                    installed.push(write_skill_md(
                        repo_root.join(".agents").join("skills").join(skill.name),
                    )?);
                }
            }
            "antigravity" | "codex" => {
                installed.push(write_skill_md(
                    repo_root.join(".agents").join("skills").join(skill.name),
                )?);
            }
            "copilot" => {
                let target_dir = repo_root.join(".github");
                fs::create_dir_all(&target_dir)?;
                let file = target_dir.join("copilot-instructions.md");
                let existing = if file.exists() {
                    fs::read_to_string(&file)?
                } else {
                    String::new()
                };
                let start = format!("<!-- VWL:SKILL:{}:START -->", skill.name);
                let end = format!("<!-- VWL:SKILL:{}:END -->", skill.name);
                let body = format!("## Skill: {}\n{}", skill.name, skill.content);
                let updated = upsert_fenced_section(&existing, &start, &end, &body);
                fs::write(&file, updated)?;
                installed.push(file);
            }
            _ => {
                let target_dir = repo_root
                    .join(".vwl")
                    .join("custom-skills")
                    .join(skill.name);
                fs::create_dir_all(&target_dir)?;
                let file = target_dir.join("SKILL.md");
                fs::write(&file, skill.content)?;
                installed.push(file);
            }
        }
    }

    Ok(installed)
}

pub fn install_all_skills(repo_root: &Path, harness: &str) -> Result<Vec<PathBuf>> {
    let mut all_installed = Vec::new();
    for skill in SKILLS {
        let mut paths = install_skill(repo_root, skill.name, harness)?;
        all_installed.append(&mut paths);
    }
    Ok(all_installed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_list_skills() {
        let skills = list_skills();
        assert_eq!(skills.len(), 15);
        assert!(skills
            .iter()
            .any(|(name, _)| *name == "tdd-mutation-testing"));
        assert!(skills
            .iter()
            .any(|(name, _)| *name == "repo-bootstrap-initializer"));
        assert!(skills.iter().any(|(name, _)| *name == "bounded-verifier"));
        assert!(skills.iter().any(|(name, _)| *name == "validator-wiring"));
        assert!(skills
            .iter()
            .any(|(name, _)| *name == "validator-test-integrity"));
        assert!(skills
            .iter()
            .any(|(name, _)| *name == "validator-targeted-mutation"));
        assert!(skills
            .iter()
            .any(|(name, _)| *name == "validator-adversarial-skeptic"));
        assert!(skills
            .iter()
            .any(|(name, _)| *name == "validator-shadow-smoke"));
        assert!(skills
            .iter()
            .any(|(name, _)| *name == "spec-writer-adversarial-skeptic"));
    }

    #[test]
    fn test_install_unknown_skill() {
        let temp = tempdir().unwrap();
        let err = install_skill(temp.path(), "non-existent-skill", "all");
        assert!(err.is_err());
    }

    #[test]
    fn test_install_opencode_skill() {
        let temp = tempdir().unwrap();
        let paths = install_skill(temp.path(), "tdd-mutation-testing", "opencode").unwrap();
        assert_eq!(paths.len(), 2);
        let content = fs::read_to_string(&paths[0]).unwrap();
        assert!(content.contains("name: tdd-mutation-testing"));
        assert!(content.contains("Stryker mutation score"));
        let oc_content = fs::read_to_string(&paths[1]).unwrap();
        assert!(oc_content.contains("name: tdd-mutation-testing"));
    }

    #[test]
    fn test_install_claude_skill() {
        let temp = tempdir().unwrap();
        let paths = install_skill(temp.path(), "bounded-verifier", "claude").unwrap();
        assert_eq!(paths.len(), 1);
        let content = fs::read_to_string(&paths[0]).unwrap();
        assert!(content.contains("name: bounded-verifier"));
        assert!(content.contains("Zero implementer chat"));
    }

    #[test]
    fn test_install_gemini_skill() {
        let temp = tempdir().unwrap();
        let paths = install_skill(temp.path(), "economic-conservation", "gemini").unwrap();
        assert_eq!(paths.len(), 2);
        let content = fs::read_to_string(&paths[0]).unwrap();
        assert!(content.contains("name: economic-conservation"));
        assert!(content.contains("Total WORK = Liquid"));
        assert!(temp
            .path()
            .join(".agents/skills/economic-conservation/SKILL.md")
            .exists());
    }

    #[test]
    fn test_install_antigravity_skill() {
        let temp = tempdir().unwrap();
        let paths = install_skill(temp.path(), "doctor-check", "antigravity").unwrap();
        assert_eq!(paths.len(), 1);
        assert!(paths[0].ends_with(".agents/skills/doctor-check/SKILL.md"));
        let content = fs::read_to_string(&paths[0]).unwrap();
        assert!(content.contains("READY_FOR_GOVERNED_WORK"));
    }

    #[test]
    fn test_install_copilot_skill() {
        let temp = tempdir().unwrap();
        let paths = install_skill(temp.path(), "economic-conservation", "copilot").unwrap();
        assert_eq!(paths.len(), 1);
        let content = fs::read_to_string(&paths[0]).unwrap();
        assert!(content.contains("## Skill: economic-conservation"));
        assert!(content.contains("Total WORK = Liquid"));
    }

    #[test]
    fn test_install_all_and_custom_skill() {
        let temp = tempdir().unwrap();
        let paths = install_skill(temp.path(), "dex-liquidity-rules", "all").unwrap();
        assert_eq!(paths.len(), 6);

        let custom_paths = install_skill(temp.path(), "dex-liquidity-rules", "my-custom").unwrap();
        assert_eq!(custom_paths.len(), 1);
        assert!(custom_paths[0].ends_with(".vwl/custom-skills/dex-liquidity-rules/SKILL.md"));

        let all_skills = install_all_skills(temp.path(), "gemini").unwrap();
        assert_eq!(all_skills.len(), 30);

        let all_via_name = install_skill(temp.path(), "all", "antigravity").unwrap();
        assert_eq!(all_via_name.len(), 15);
    }
}
