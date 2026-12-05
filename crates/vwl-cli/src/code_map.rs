//! M0-COST-001: deterministic navigation anchors for the Developer's TASK.md.
//!
//! Trace evidence (issue #499): agent cost is dominated by context growth x steps; one VWL session read a
//! 10,034-line file nine times in 2000-line windows. The code map points at the relevant lines so the agent
//! reads ~150-line windows instead. It is advisory only: it never changes the objective and never grants
//! authority, and it is capped so the projection stays bounded.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

pub const MAP_CAP_BYTES: usize = 3000;
const LARGE_LINES: usize = 1000;
const MAX_HITS_PER_SYMBOL: usize = 3;
const MAX_ANCHORS: usize = 40;

/// One rule for who runs the gates: the commit hook runs them once; the agent running them too paid for them
/// 2-3x per session (#515, trace of #510).
pub const GATES_RULE: &str = "Do NOT run `vwl verify precommit` yourself: `git commit` runs the same scoped gates once through the pre-commit hook. Run only the acceptance command(s) and the test files you touched, then commit; if the commit is rejected, fix exactly the failures it names. If no pre-commit hook is installed, run `vwl verify precommit` once, immediately before the commit.";

pub const READING_RULES: &str = "\n## Reading rules (advisory)\n- Use `grep -n` and the code map first; read windows of at most 200 lines around an anchor.\n- Never read a file marked LARGE in one go or in windows over 300 lines.\n- Do not re-read a file you already read unless it changed.\n";

fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let mut c = Command::new("git");
    c.args(args).current_dir(repo);
    vwl_core::git_env::scrub_git_env(&mut c);
    let o = c.output().ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).to_string())
}

fn is_ident(s: &str) -> bool {
    s.len() >= 4
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == ':')
        && s.chars().any(|c| c.is_alphabetic())
}

/// Path-like tokens (`crates/x/src/a.rs`, `disk.rs`) and backticked identifiers found in `text`.
fn tokens(text: &str) -> (Vec<String>, Vec<String>) {
    let mut paths = BTreeSet::new();
    let mut symbols = BTreeSet::new();
    for raw in text.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                ',' | ';' | '(' | ')' | '"' | '\'' | '{' | '}' | '[' | ']'
            )
    }) {
        let t = raw.trim_matches(|c: char| matches!(c, '`' | '.' | ':' | '*'));
        if t.is_empty() {
            continue;
        }
        let looks_path = [".rs", ".toml", ".md", ".yaml", ".js", ".ts", ".py", ".sh"]
            .iter()
            .any(|e| t.ends_with(e));
        if looks_path
            && t.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
        {
            paths.insert(t.to_string());
        } else if raw.starts_with('`') || raw.ends_with('`') {
            let id = t.trim_end_matches("()");
            if is_ident(id) {
                symbols.insert(id.to_string());
            }
        } else {
            // unbackticked Rust-style paths: `WorktreeCommands::List`, `WorktreeInfo::reclaimable()`
            let id = t.trim_end_matches("()");
            if id.contains("::")
                && id.chars().next().is_some_and(|c| c.is_uppercase())
                && is_ident(id)
            {
                symbols.insert(id.to_string());
            }
        }
    }
    (paths.into_iter().collect(), symbols.into_iter().collect())
}

fn line_count(repo: &Path, rel: &str) -> Option<usize> {
    std::fs::read_to_string(repo.join(rel))
        .ok()
        .map(|s| s.lines().count())
}

fn resolve_path(repo: &Path, token: &str, context: &str) -> Option<String> {
    if repo.join(token).is_file() {
        return Some(token.to_string());
    }
    let listing = git(repo, &["ls-files", &format!("*{token}")])?;
    let hits: Vec<&str> = listing
        .lines()
        .filter(|l| !l.is_empty() && (*l == token || l.ends_with(&format!("/{token}"))))
        .collect();
    if hits.len() == 1 {
        return Some(hits[0].to_string());
    }
    // several files share this partial path: keep those whose directory prefix the objective also names
    let named: Vec<&str> = hits
        .iter()
        .copied()
        .filter(|h| {
            let dir = &h[..h.len() - token.len()];
            let dir = dir.trim_end_matches('/');
            !dir.is_empty() && context.contains(dir)
        })
        .collect();
    // still ambiguous (or nothing named): not anchored
    (named.len() == 1).then(|| named[0].to_string())
}

fn symbol_hits(repo: &Path, symbol: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let wanted: Vec<String> = symbol
        .split("::")
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    for (idx, w) in wanted.iter().enumerate() {
        // POSIX ERE (git grep -E on macOS) has no \b or \s: spell the word boundary out.
        let end = "([^A-Za-z0-9_]|$)";
        let mut pat =
            format!("(fn|struct|enum|trait|const|static|mod|type|impl|macro_rules!)[ <]+{w}{end}");
        if idx > 0 {
            // a later `A::B` segment may be an enum variant / associated item on its own line
            pat.push_str(&format!("|^[[:space:]]+{w}([ ,({{=]|$)"));
        }
        if let Some(text) = git(repo, &["grep", "-n", "-E", &pat, "--", "*.rs"]) {
            for line in text.lines().take(MAX_HITS_PER_SYMBOL) {
                let mut it = line.splitn(3, ':');
                if let (Some(f), Some(n)) = (it.next(), it.next()) {
                    if let Ok(n) = n.parse::<usize>() {
                        out.push((f.to_string(), n));
                    }
                }
            }
        }
        if out.len() >= MAX_HITS_PER_SYMBOL {
            break;
        }
    }
    out.truncate(MAX_HITS_PER_SYMBOL);
    out
}

/// The `## Code map` section (empty string when there is nothing to anchor).
pub fn code_map(repo: &Path, objective: &str, acceptance: &[String]) -> String {
    let mut text = objective.to_string();
    for a in acceptance {
        text.push('\n');
        text.push_str(a);
    }
    let (paths, symbols) = tokens(&text);
    let mut lines: Vec<String> = Vec::new();
    let mut seen_files = BTreeSet::new();
    for p in paths {
        if let Some(rel) = resolve_path(repo, &p, &text) {
            if seen_files.insert(rel.clone()) {
                if let Some(n) = line_count(repo, &rel) {
                    let tag = if n > LARGE_LINES { ", LARGE" } else { "" };
                    lines.push(format!("- {rel}: {n} lines{tag}"));
                }
            }
        }
    }
    for s in symbols {
        for (f, n) in symbol_hits(repo, &s) {
            lines.push(format!("- `{s}` -> {f}:{n}"));
            if seen_files.insert(f.clone()) {
                if let Some(c) = line_count(repo, &f) {
                    if c > LARGE_LINES {
                        lines.push(format!("- {f}: {c} lines, LARGE"));
                    }
                }
            }
        }
    }
    lines.truncate(MAX_ANCHORS);
    if lines.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n## Code map (advisory)\n");
    for l in lines {
        if out.len() + l.len() + 1 > MAP_CAP_BYTES {
            out.push_str("- ... (truncated)\n");
            break;
        }
        out.push_str(&l);
        out.push('\n');
    }
    out
}

/// Everything appended to TASK.md: the map (if any) plus the reading rules.
pub fn guidance(repo: &Path, objective: &str, acceptance: &[String]) -> String {
    format!("{}{}", code_map(repo, objective, acceptance), READING_RULES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_finds_paths_and_backticked_symbols() {
        let (p, s) = tokens(
            "Change crates/x/src/big.rs: use `reclaimable` and `WorktreeCommands::List`; see x.rs",
        );
        assert_eq!(
            p,
            vec!["crates/x/src/big.rs".to_string(), "x.rs".to_string()]
        );
        assert_eq!(
            s,
            vec![
                "WorktreeCommands::List".to_string(),
                "reclaimable".to_string()
            ]
        );
    }
}
