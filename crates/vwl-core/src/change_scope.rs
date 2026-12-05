//! M0-GATES-001: what can this change affect? Classify a diff so the gates run only what matters.
//!
//! Soundness rule: this module may only ever narrow the work when it is sure. Any failure (no git, no
//! diff, `cargo metadata` error, unknown manifest change) yields `Scope::Full`, the old behaviour.

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Docs,
    Ledger,
    CommentOnly,
    Code,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub kind: FileKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Run everything (no usable diff, or a change that can affect anything).
    Full,
    /// Only docs / ledger / comment changes: nothing executable changed.
    NonCode,
    /// Code changed in these workspace crates (reverse-dependency closure, sorted).
    Crates(Vec<String>),
    /// Only test files of one crate changed: run exactly these test targets.
    TestTargets { krate: String, tests: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeSet {
    pub files: Vec<ChangedFile>,
    pub scope: Scope,
    pub has_node_changes: bool,
    pub rust_files: Vec<String>,
    /// Changed `crates/*/src/**/*.rs` files whose change is more than a comment edit.
    pub src_files: Vec<String>,
}

impl ChangeSet {
    pub fn full(reason_files: Vec<ChangedFile>) -> Self {
        ChangeSet {
            files: reason_files,
            scope: Scope::Full,
            has_node_changes: true,
            rust_files: Vec::new(),
            src_files: Vec::new(),
        }
    }

    pub fn describe(&self) -> String {
        match &self.scope {
            Scope::Full => "full".to_string(),
            Scope::NonCode => "non-code (docs/ledger/comments only)".to_string(),
            Scope::Crates(c) => format!("crates: {}", c.join(", ")),
            Scope::TestTargets { krate, tests } => {
                format!("tests of {krate}: {}", tests.join(", "))
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// comment stripping
// ---------------------------------------------------------------------------------------------

/// Remove comments and whitespace from C-like source (Rust, JS/TS...), respecting string and char
/// literals, so two versions that differ only in comments/formatting compare equal.
pub fn strip_comments_and_ws(src: &str, rust: bool) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        // line comment
        if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // block comment (nested for Rust)
        if c == '/' && b.get(i + 1) == Some(&'*') {
            let mut depth = 1;
            i += 2;
            while i < b.len() && depth > 0 {
                if b[i] == '/' && b.get(i + 1) == Some(&'*') && rust {
                    depth += 1;
                    i += 2;
                } else if b[i] == '*' && b.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Rust raw string r"..." / r#"..."#
        if rust && c == 'r' && matches!(b.get(i + 1), Some('"') | Some('#')) {
            let mut j = i + 1;
            let mut hashes = 0;
            while b.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if b.get(j) == Some(&'"') {
                let mut k = j + 1;
                loop {
                    if k >= b.len() {
                        break;
                    }
                    if b[k] == '"' && (0..hashes).all(|h| b.get(k + 1 + h) == Some(&'#')) {
                        k += 1 + hashes;
                        break;
                    }
                    k += 1;
                }
                out.extend(&b[i..k.min(b.len())]);
                i = k;
                continue;
            }
        }
        // string / template literals
        if c == '"' || (!rust && (c == '`' || c == '\'')) {
            let quote = c;
            let mut j = i + 1;
            while j < b.len() && b[j] != quote {
                if b[j] == '\\' {
                    j += 1;
                }
                j += 1;
            }
            let end = (j + 1).min(b.len());
            out.extend(&b[i..end]);
            i = end;
            continue;
        }
        // Rust char literal: 'x' or '\n' (a lifetime 'a has no closing quote within 4 chars)
        if rust && c == '\'' {
            let close = (i + 2..(i + 6).min(b.len())).find(|&k| b[k] == '\'');
            let is_char = match (b.get(i + 1), close) {
                (Some('\\'), Some(_)) => true,
                (Some(_), Some(k)) => k == i + 2,
                _ => false,
            };
            if is_char {
                let k = close.unwrap();
                out.extend(&b[i..=k]);
                i = k + 1;
                continue;
            }
        }
        if !c.is_whitespace() {
            out.push(c);
        }
        i += 1;
    }
    out
}

fn ext(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or("")
}

fn is_docs(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    matches!(ext(&p), "md" | "txt" | "rst" | "adoc")
        || p.starts_with("docs/") && !p.starts_with("docs/data/")
        || p == "license"
        || p.starts_with("license")
}

fn is_ledger(path: &str) -> bool {
    path.starts_with(".vwl/ledger/")
        || path.starts_with(".vwl/mirror/")
        || path.starts_with(".vwl/queues/")
        || path.starts_with(".vwl/leases/")
        || path.starts_with(".vwl/cache/")
        || path.starts_with("docs/data/")
        || path == ".vwl/github_iac_plan.yaml"
        || path == ".vwl/github_state_snapshot.yaml"
}

fn is_comment_language(path: &str) -> Option<bool> {
    match ext(path) {
        "rs" => Some(true),
        "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" => Some(false),
        _ => None,
    }
}

/// Classify one file given its old and new content (None = absent).
pub fn classify_file(path: &str, old: Option<&str>, new: Option<&str>) -> FileKind {
    if is_ledger(path) {
        return FileKind::Ledger;
    }
    if is_docs(path) {
        return FileKind::Docs;
    }
    if let (Some(rust), Some(o), Some(n)) = (is_comment_language(path), old, new) {
        if strip_comments_and_ws(o, rust) == strip_comments_and_ws(n, rust) {
            return FileKind::CommentOnly;
        }
    }
    FileKind::Code
}

// ---------------------------------------------------------------------------------------------
// workspace structure
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct MetaDep {
    name: String,
}
#[derive(Debug, Deserialize)]
struct MetaPkg {
    name: String,
    manifest_path: String,
    dependencies: Vec<MetaDep>,
}
#[derive(Debug, Deserialize)]
struct Meta {
    packages: Vec<MetaPkg>,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    /// crate name -> repo-relative directory (with trailing '/')
    pub dirs: BTreeMap<String, String>,
    /// crate name -> workspace crates it depends on
    pub deps: BTreeMap<String, BTreeSet<String>>,
}

impl Workspace {
    pub fn load(repo_root: &Path) -> Option<Workspace> {
        let mut c = Command::new("cargo");
        c.args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--offline",
        ])
        .current_dir(repo_root);
        crate::git_env::scrub_git_env(&mut c);
        let out = c.output().ok()?;
        if !out.status.success() {
            return None;
        }
        let meta: Meta = serde_json::from_slice(&out.stdout).ok()?;
        Self::from_packages(
            repo_root,
            meta.packages
                .into_iter()
                .map(|p| {
                    (
                        p.name,
                        p.manifest_path,
                        p.dependencies.into_iter().map(|d| d.name).collect(),
                    )
                })
                .collect(),
        )
    }

    /// (name, absolute manifest path, dependency names)
    pub fn from_packages(
        repo_root: &Path,
        pkgs: Vec<(String, String, Vec<String>)>,
    ) -> Option<Workspace> {
        let root = repo_root.canonicalize().ok()?;
        let root_s = format!("{}/", root.to_string_lossy());
        let names: BTreeSet<String> = pkgs.iter().map(|p| p.0.clone()).collect();
        let mut dirs = BTreeMap::new();
        let mut deps = BTreeMap::new();
        for (name, manifest, d) in pkgs {
            let dir = manifest.trim_end_matches("Cargo.toml").to_string();
            let rel = dir.strip_prefix(&root_s).map(str::to_string).or_else(|| {
                // metadata may report the non-canonical spelling (/var vs /private/var)
                let alt = repo_root
                    .to_string_lossy()
                    .trim_end_matches('/')
                    .to_string()
                    + "/";
                dir.strip_prefix(&alt).map(str::to_string)
            })?;
            dirs.insert(name.clone(), rel);
            deps.insert(
                name,
                d.into_iter()
                    .filter(|n| names.contains(n))
                    .collect::<BTreeSet<_>>(),
            );
        }
        Some(Workspace { dirs, deps })
    }

    fn owner(&self, path: &str) -> Option<&String> {
        self.dirs
            .iter()
            .filter(|(_, dir)| path.starts_with(dir.as_str()))
            .max_by_key(|(_, dir)| dir.len())
            .map(|(n, _)| n)
    }

    /// The crates plus everything that (transitively) depends on them.
    pub fn reverse_closure(&self, seeds: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = seeds.clone();
        loop {
            let before = out.len();
            for (name, ds) in &self.deps {
                if ds.iter().any(|d| out.contains(d)) {
                    out.insert(name.clone());
                }
            }
            if out.len() == before {
                return out;
            }
        }
    }
}

fn forces_full(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name == "Cargo.lock"
        || name == "Cargo.toml" && !path.starts_with("crates/")
        || path.starts_with(".cargo/")
        || name.starts_with("rust-toolchain")
        || path == ".vwl/gates.yaml"
        || path == ".vwl/gate_scope.yaml"
        || path.starts_with(".github/workflows/")
}

fn is_node(path: &str) -> bool {
    matches!(
        ext(path),
        "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "json"
    ) && !path.starts_with("crates/")
        || path.starts_with("packages/")
        || path == "package.json"
        || path == "package-lock.json"
}

/// Direct child of `crates/<c>/tests/` (a test target), not a helper module in a subdirectory.
fn test_target(path: &str) -> Option<(String, String)> {
    let rest = path.strip_prefix("crates/")?;
    let (krate, tail) = rest.split_once('/')?;
    let file = tail.strip_prefix("tests/")?;
    if file.contains('/') || ext(file) != "rs" {
        return None;
    }
    Some((krate.to_string(), file.trim_end_matches(".rs").to_string()))
}

/// Build a ChangeSet from classified files. `ws` is None when the workspace could not be read.
pub fn build(files: Vec<ChangedFile>, ws: Option<&Workspace>) -> ChangeSet {
    if files.is_empty() {
        return ChangeSet::full(files);
    }
    let has_node_changes = files
        .iter()
        .any(|f| f.kind == FileKind::Code && is_node(&f.path));
    let code: Vec<&ChangedFile> = files.iter().filter(|f| f.kind == FileKind::Code).collect();
    let rust_files: Vec<String> = code
        .iter()
        .filter(|f| ext(&f.path) == "rs")
        .map(|f| f.path.clone())
        .collect();
    let src_files: Vec<String> = rust_files
        .iter()
        .filter(|p| p.starts_with("crates/") && p.contains("/src/"))
        .cloned()
        .collect();
    let mk = |scope: Scope| ChangeSet {
        files: files.clone(),
        scope,
        has_node_changes,
        rust_files: rust_files.clone(),
        src_files: src_files.clone(),
    };
    if code.is_empty() {
        return mk(Scope::NonCode);
    }
    if code.iter().any(|f| forces_full(&f.path)) {
        return mk(Scope::Full);
    }
    let Some(ws) = ws else {
        return mk(Scope::Full);
    };
    // Non-Rust code only (e.g. node packages, scripts): no crate is affected.
    let non_rust_only = code
        .iter()
        .all(|f| ext(&f.path) != "rs" && ws.owner(&f.path).is_none());
    if non_rust_only {
        return mk(Scope::Crates(Vec::new()));
    }
    // test-only change in exactly one crate
    let targets: Vec<Option<(String, String)>> =
        code.iter().map(|f| test_target(&f.path)).collect();
    if targets.iter().all(|t| t.is_some()) {
        let krates: BTreeSet<&String> = targets.iter().flatten().map(|(k, _)| k).collect();
        if krates.len() == 1 {
            let krate = krates.into_iter().next().unwrap().clone();
            if ws.dirs.contains_key(&krate) {
                let tests: BTreeSet<String> =
                    targets.iter().flatten().map(|(_, t)| t.clone()).collect();
                return mk(Scope::TestTargets {
                    krate,
                    tests: tests.into_iter().collect(),
                });
            }
        }
    }
    let mut seeds = BTreeSet::new();
    for f in &code {
        match ws.owner(&f.path) {
            Some(c) => {
                seeds.insert(c.clone());
            }
            None if ext(&f.path) == "rs" || is_node(&f.path) => {}
            None => return mk(Scope::Full), // unknown kind of code file outside any crate
        }
    }
    if seeds.is_empty() && !has_node_changes {
        return mk(Scope::Full);
    }
    mk(Scope::Crates(
        ws.reverse_closure(&seeds).into_iter().collect(),
    ))
}

// ---------------------------------------------------------------------------------------------
// git plumbing
// ---------------------------------------------------------------------------------------------

fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let mut c = Command::new("git");
    c.args(args).current_dir(repo);
    crate::git_env::scrub_git_env(&mut c);
    let out = c.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

#[derive(Debug, Clone)]
pub enum DiffSource {
    Staged,
    Range(String),
}

fn read_old(repo: &Path, src: &DiffSource, path: &str) -> Option<String> {
    match src {
        DiffSource::Staged => git(repo, &["show", &format!("HEAD:{path}")]),
        DiffSource::Range(base) => git(repo, &["show", &format!("{base}:{path}")]),
    }
}

fn read_new(repo: &Path, src: &DiffSource, path: &str) -> Option<String> {
    match src {
        DiffSource::Staged => git(repo, &["show", &format!(":{path}")]),
        DiffSource::Range(_) => std::fs::read_to_string(repo.join(path)).ok(),
    }
}

/// The merge-base of HEAD with the canonical line (`origin/main`, else `main`), if any.
pub fn canonical_base(repo: &Path) -> Option<String> {
    for r in ["origin/main", "main"] {
        if let Some(mb) = git(repo, &["merge-base", "HEAD", r]) {
            let mb = mb.trim().to_string();
            if !mb.is_empty() {
                return Some(mb);
            }
        }
    }
    None
}

/// Resolve which diff to look at: staged changes, else `--changed-since`, else the diff against
/// the canonical line's merge-base. None means "no usable diff" => FULL.
pub fn detect_source(repo: &Path, changed_since: Option<&str>) -> Option<DiffSource> {
    if let Some(r) = changed_since {
        return Some(DiffSource::Range(r.to_string()));
    }
    let staged = git(repo, &["diff", "--cached", "--name-only"])?;
    if !staged.trim().is_empty() {
        return Some(DiffSource::Staged);
    }
    let base = canonical_base(repo)?;
    let head = git(repo, &["rev-parse", "HEAD"])?;
    if head.trim() == base {
        // Nothing committed yet: the agent's natural "edit, verify, commit" flow. Uncommitted tracked edits and
        // untracked new files are still a diff (M0-GATES-003); only a clean tree has no usable diff.
        return worktree_is_dirty(repo).then_some(DiffSource::Range(base));
    }
    Some(DiffSource::Range(base))
}

/// Dirty = tracked modifications or untracked non-ignored files, ignoring the generated TASK.md.
fn worktree_is_dirty(repo: &Path) -> bool {
    git(repo, &["status", "--porcelain", "--untracked-files=all"])
        .map(|o| {
            o.lines()
                .filter(|l| l.len() > 3)
                .any(|l| l[3..].trim() != "TASK.md")
        })
        .unwrap_or(false)
}

fn untracked_paths(repo: &Path) -> Vec<String> {
    git(repo, &["ls-files", "--others", "--exclude-standard"])
        .map(|o| {
            o.lines()
                .filter(|l| !l.is_empty() && *l != "TASK.md")
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn changed_paths(repo: &Path, src: &DiffSource) -> Option<Vec<String>> {
    let raw = match src {
        DiffSource::Staged => git(repo, &["diff", "--cached", "--name-only", "--no-renames"])?,
        DiffSource::Range(base) => git(repo, &["diff", "--name-only", "--no-renames", base])?,
    };
    let mut paths: Vec<String> = raw
        .lines()
        .map(str::to_string)
        .filter(|l| !l.is_empty())
        .collect();
    if matches!(src, DiffSource::Range(_)) {
        // new files the agent has not added or committed yet still count toward the scope
        for u in untracked_paths(repo) {
            if !paths.contains(&u) {
                paths.push(u);
            }
        }
    }
    Some(paths)
}

pub fn from_git(repo: &Path, src: &DiffSource) -> ChangeSet {
    let Some(paths) = changed_paths(repo, src) else {
        return ChangeSet::full(Vec::new());
    };
    let files: Vec<ChangedFile> = paths
        .into_iter()
        .map(|p| {
            let old = read_old(repo, src, &p);
            let new = read_new(repo, src, &p);
            let kind = classify_file(&p, old.as_deref(), new.as_deref());
            ChangedFile { path: p, kind }
        })
        .collect();
    let ws = Workspace::load(repo);
    build(files, ws.as_ref())
}

/// Unified diff restricted to changed source lines (for `cargo mutants --in-diff`): only
/// `crates/*/src/**/*.rs` files whose change is not comment-only.
pub fn source_diff(repo: &Path, src: &DiffSource, set: &ChangeSet) -> Option<String> {
    if set.src_files.is_empty() {
        return None;
    }
    let mut args: Vec<String> = vec!["diff".into(), "--no-renames".into(), "-U0".into()];
    match src {
        DiffSource::Staged => args.push("--cached".into()),
        DiffSource::Range(b) => args.push(b.clone()),
    }
    args.push("--".into());
    args.extend(set.src_files.iter().cloned());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    git(repo, &refs).filter(|d| !d.trim().is_empty())
}

/// Minimal glob: `*` and `**` match any characters (including `/`).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.replace("**", "*").chars().collect();
    let t: Vec<char> = text.chars().collect();
    fn rec(p: &[char], t: &[char]) -> bool {
        match p.first() {
            None => t.is_empty(),
            Some('*') => (0..=t.len()).any(|i| rec(&p[1..], &t[i..])),
            Some(c) => t.first() == Some(c) && rec(&p[1..], &t[1..]),
        }
    }
    rec(&p, &t)
}
