//! M0-TARGETDIR-001: the agent never inherits the parent's CARGO_TARGET_DIR.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::{tempdir, TempDir};

struct Ctx {
    repo: PathBuf,
    home: PathBuf,
    bin: TempDir,
    _a: TempDir,
    _b: TempDir,
}

fn vwl(c: &Ctx, args: &[&str], env: &[(&str, &str)]) -> (bool, String) {
    let path = format!(
        "{}:{}",
        c.bin.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vwl"));
    cmd.args(args)
        .current_dir(&c.repo)
        .env("VWL_HOME", &c.home)
        .env("VWL_CREDENTIAL_STORE", "file")
        .env("PATH", path)
        .env_remove("VWL_NODE")
        .env_remove("VWL_SHARED_TARGET")
        .env_remove("VWL_TARGET_DIR")
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let o = cmd.output().unwrap();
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
    let bin = tempdir().unwrap();
    let script = bin.path().join("opencode");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '%s' \"${CARGO_TARGET_DIR-UNSET}\" > seen_target.txt\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let c = Ctx {
        repo: a.path().to_path_buf(),
        home: b.path().to_path_buf(),
        bin,
        _a: a,
        _b: b,
    };
    git(&c.repo, &["init", "-q", "-b", "main"]);
    fs::write(c.repo.join("README.md"), "# t\n").unwrap();
    git(&c.repo, &["add", "."]);
    git(&c.repo, &["commit", "-qm", "init"]);
    let (ok, out) = vwl(&c, &["init", "--no-hooks", "--harness", "opencode"], &[]);
    assert!(ok, "{out}");
    let (ok, out) = vwl(
        &c,
        &[
            "spec",
            "new",
            "--id",
            "T-TD",
            "--objective",
            "o",
            "-a",
            "true",
            "--admit",
            "--non-interactive",
        ],
        &[],
    );
    assert!(ok, "{out}");
    for step in [
        vec!["claim", "T-TD", "--actor", "N101"],
        vec![
            "wu",
            "begin",
            "T-TD",
            "--node",
            "N101",
            "--harness",
            "opencode",
        ],
    ] {
        let (ok, out) = vwl(&c, &step, &[]);
        assert!(ok, "{out}");
    }
    c
}

fn seen(c: &Ctx, env: &[(&str, &str)]) -> String {
    let _ = vwl(
        c,
        &[
            "dev",
            "--task",
            "T-TD",
            "--node",
            "N101",
            "--harness",
            "opencode",
        ],
        env,
    );
    fs::read_to_string(c.repo.join(".vwl/worktrees/T-TD/seen_target.txt")).unwrap_or_default()
}

#[test]
fn an_inherited_cargo_target_dir_is_replaced_by_the_shared_cache() {
    let c = setup();
    let got = seen(&c, &[("CARGO_TARGET_DIR", "/definitely/not/this")]);
    assert!(
        !got.contains("/definitely/not/this"),
        "inherited value leaked: {got}"
    );
    assert!(
        got.ends_with(".vwl/cache/target"),
        "agent sees the shared per-repo cache: {got}"
    );
}

#[test]
fn opting_out_of_sharing_removes_the_variable() {
    let c = setup();
    let got = seen(
        &c,
        &[
            ("CARGO_TARGET_DIR", "/definitely/not/this"),
            ("VWL_SHARED_TARGET", "0"),
        ],
    );
    assert_eq!(got, "UNSET", "{got}");
}
