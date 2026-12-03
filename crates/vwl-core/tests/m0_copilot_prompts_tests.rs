use std::fs;
use tempfile::tempdir;
use vwl_core::{HarnessRefreshEngine, HarnessRefreshOptions};

#[test]
fn test_copilot_refresh_generates_slash_command_prompt_files() {
    let temp = tempdir().unwrap();
    let opts = HarnessRefreshOptions {
        harness: "copilot".to_string(),
        include_git_hook: false,
        ..Default::default()
    };
    HarnessRefreshEngine::refresh(temp.path(), &opts).unwrap();
    HarnessRefreshEngine::refresh(temp.path(), &opts).unwrap();

    for (name, needle) in [
        ("next", "vwl next"),
        ("dev", "vwl take"),
        ("validate", "vwl validate"),
        ("spec", "vwl spec"),
    ] {
        let p = temp
            .path()
            .join(".github/prompts")
            .join(format!("{name}.prompt.md"));
        let body = fs::read_to_string(&p).unwrap_or_else(|_| panic!("missing {}", p.display()));
        assert!(body.starts_with("---\ndescription:"), "{name} frontmatter");
        assert!(body.contains(needle), "{name} must mention {needle}");
        assert_eq!(body.matches("---\n").count(), 2, "{name} idempotent");
    }
}
