//! M0-ROLEFILE-001 (#528): one rule for who runs the pre-commit gates, in every generated Developer text.
use std::fs;
use std::path::Path;
use tempfile::tempdir;
use vwl_core::taxonomy::Mode;
use vwl_core::{
    BoundedContextProjection, HarnessRefreshEngine, HarnessRefreshOptions, RefreshNodeRole,
    DEVELOPER_GATES_RULE,
};

const CONTRADICTION: &str = "- Run `vwl verify precommit`";

#[test]
fn developer_prompt_uses_the_shared_gates_rule() {
    let text = RefreshNodeRole::Developer.prompt_markdown();
    assert!(text.contains(DEVELOPER_GATES_RULE), "{text}");
    assert!(!text.contains(CONTRADICTION), "{text}");
    assert!(
        text.contains("Submit via `vwl wu submit <ID> --candidate <SHA>`"),
        "{text}"
    );
    assert!(text.contains("Claim frontier tasks"), "{text}");
    assert!(text.contains("TDD RED -> GREEN -> REFACTOR"), "{text}");
}

#[test]
fn gates_rule_text_is_unchanged() {
    assert_eq!(
        DEVELOPER_GATES_RULE,
        "Do NOT run `vwl verify precommit` yourself: `git commit` runs the same scoped gates once through the pre-commit hook. Run only the acceptance command(s) and the test files you touched, then commit; if the commit is rejected, fix exactly the failures it names. If no pre-commit hook is installed, run `vwl verify precommit` once, immediately before the commit."
    );
    assert_eq!(DEVELOPER_GATES_RULE, vwl_core::developer_gates_rule!());
}

#[test]
fn other_roles_are_untouched() {
    assert!(!RefreshNodeRole::Validator
        .prompt_markdown()
        .contains(DEVELOPER_GATES_RULE));
    assert!(!RefreshNodeRole::SpecWriter
        .prompt_markdown()
        .contains(DEVELOPER_GATES_RULE));
}

#[test]
fn empty_acceptance_placeholder_does_not_tell_agent_to_run_precommit() {
    let p = BoundedContextProjection {
        execution_id: "exec-1".into(),
        node_id: "node-1".into(),
        mode: Mode::Developer,
        validator_role: None,
        task_id: "T-1".into(),
        objective: "obj".into(),
        acceptance: vec![],
        worktree_path: None,
        allowed_files: vec![],
        ledger_slice: vec![],
        held_out_cases: vec![],
        candidate_sha: None,
        receipt_digests: vec![],
    };
    let md = p.render_markdown();
    assert!(!md.contains(CONTRADICTION), "{md}");
    assert!(
        md.contains("- The pre-commit gates pass (run by `git commit`)"),
        "{md}"
    );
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
fn refresh_writes_no_developer_file_with_the_contradicting_instruction() {
    let temp = tempdir().unwrap();
    let opts = HarnessRefreshOptions {
        include_git_hook: false,
        ..Default::default()
    };
    HarnessRefreshEngine::refresh(temp.path(), &opts).unwrap();

    let mut files = Vec::new();
    collect(temp.path(), &mut files);
    let mut with_rule = 0;
    for f in files {
        let Ok(body) = fs::read_to_string(&f) else {
            continue;
        };
        assert!(
            !body.contains("Run `vwl verify precommit` and submit"),
            "{} still tells the Developer to run precommit",
            f.display()
        );
        if body.contains(DEVELOPER_GATES_RULE) {
            with_rule += 1;
        }
    }
    assert!(with_rule >= 3, "expected role files to carry the rule");
}
