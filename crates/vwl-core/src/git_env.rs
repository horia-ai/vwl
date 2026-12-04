//! Single source of truth for the git environment variables that must never leak into a child
//! process that runs `git` (tests, gates, acceptance commands, harness scripts).
//!
//! git exports `GIT_DIR`, `GIT_INDEX_FILE`, ... to hooks. A child that inherits them operates on the
//! *host* repository instead of its own: a test that does `git init && git commit` then writes a commit,
//! the index and `.git/config` of the developer's real repository (reproduced for M0-ISOLATE-001).

use std::process::Command;

pub const GIT_ENV_VARS: &[&str] = &[
    "GIT_DIR",
    "GIT_INDEX_FILE",
    "GIT_WORK_TREE",
    "GIT_PREFIX",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_QUARANTINE_PATH",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
];

/// Remove every repository-selecting git variable from the child's environment.
pub fn scrub_git_env(cmd: &mut Command) -> &mut Command {
    for var in GIT_ENV_VARS {
        cmd.env_remove(var);
    }
    cmd
}
