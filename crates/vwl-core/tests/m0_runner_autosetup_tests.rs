use std::fs;
use tempfile::tempdir;
use vwl_core::acceptance::detect_auto_setup;

#[test]
fn lockfile_without_node_modules_triggers_npm_ci() {
    let t = tempdir().unwrap();
    fs::write(t.path().join("package.json"), "{}").unwrap();
    fs::write(t.path().join("package-lock.json"), "{}").unwrap();
    assert_eq!(
        detect_auto_setup(t.path()),
        vec!["npm ci --no-audit --no-fund".to_string()]
    );
}

#[test]
fn existing_node_modules_or_no_lockfile_needs_no_setup() {
    let t = tempdir().unwrap();
    fs::write(t.path().join("package.json"), "{}").unwrap();
    assert!(detect_auto_setup(t.path()).is_empty());
    fs::write(t.path().join("package-lock.json"), "{}").unwrap();
    fs::create_dir(t.path().join("node_modules")).unwrap();
    assert!(detect_auto_setup(t.path()).is_empty());
}

#[test]
fn rust_only_project_needs_no_setup() {
    let t = tempdir().unwrap();
    fs::write(t.path().join("Cargo.toml"), "[package]").unwrap();
    assert!(detect_auto_setup(t.path()).is_empty());
}
