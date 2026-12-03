//! `vwl demo wow`: a narrated, self-asserting, zero-backend tour of the M0 promise. It drives the
//! real `vwl` binary against a throwaway project with scripted "agents" (no LLM, no network), so a
//! red step means a real regression. Every claim printed is backed by an assertion on real output.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use vwl_core::error::{Result, VwlError};

struct Out {
    ok: bool,
    stdout: String,
    stderr: String,
}

struct Demo {
    exe: PathBuf,
    dir: PathBuf,
    home: PathBuf,
    log: String,
    step: usize,
}

const TOTAL: usize = 10;

fn fail(msg: impl Into<String>) -> VwlError {
    VwlError::VerificationFailed(format!("DEMO STEP FAILED: {}", msg.into()))
}

impl Demo {
    fn say(&mut self, line: impl AsRef<str>) {
        println!("{}", line.as_ref());
        self.log.push_str(line.as_ref());
        self.log.push('\n');
    }

    fn begin(&mut self, title: &str) {
        self.step += 1;
        let l = format!("\n[{}/{}] {}", self.step, TOTAL, title);
        self.say(l);
    }

    fn expect(&mut self, cond: bool, what: &str) -> Result<()> {
        if cond {
            self.say(format!("  ok  {what}"));
            Ok(())
        } else {
            Err(fail(what))
        }
    }

    fn vwl_in(&self, cwd: &Path, home: &Path, args: &[&str]) -> Out {
        let mut cmd = Command::new(&self.exe);
        cmd.args(args).current_dir(cwd).env("VWL_HOME", home).env(
            "VWL_CREDENTIAL_STORE",
            format!("dir:{}", self.home.join("secure-store").display()),
        );
        for var in [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "STRIPE_SECRET_KEY",
            "GIT_DIR",
            "GIT_INDEX_FILE",
            "GIT_WORK_TREE",
        ] {
            cmd.env_remove(var);
        }
        match cmd.output() {
            Ok(o) => Out {
                ok: o.status.success(),
                stdout: String::from_utf8_lossy(&o.stdout).to_string(),
                stderr: String::from_utf8_lossy(&o.stderr).to_string(),
            },
            Err(e) => Out {
                ok: false,
                stdout: String::new(),
                stderr: e.to_string(),
            },
        }
    }

    fn vwl(&self, args: &[&str]) -> Out {
        self.vwl_in(&self.dir, &self.home, args)
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> Result<String> {
        let out = Command::new("git")
            .args([
                "-c",
                "user.email=demo@vwl.local",
                "-c",
                "user.name=vwl-demo",
            ])
            .args(args)
            .current_dir(cwd)
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .map_err(|e| fail(e.to_string()))?;
        if !out.status.success() {
            return Err(fail(format!(
                "git {:?}: {}",
                args,
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn must(&self, out: Out, what: &str) -> Result<Out> {
        if out.ok {
            Ok(out)
        } else {
            Err(fail(format!(
                "{what}: {}{}",
                out.stdout.trim(),
                out.stderr.trim()
            )))
        }
    }
}

fn count_signing_keys(home: &Path) -> usize {
    fn walk(p: &Path, n: &mut usize) {
        if let Ok(rd) = fs::read_dir(p) {
            for e in rd.flatten() {
                let path = e.path();
                if path.is_dir() {
                    walk(&path, n);
                } else if path.file_name().is_some_and(|f| f == "signing.key") {
                    *n += 1;
                }
            }
        }
    }
    let mut n = 0;
    walk(home, &mut n);
    n
}

fn field_after(text: &str, label: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.trim().strip_prefix(label).map(|r| r.trim().to_string()))
}

pub fn run_wow(dir: Option<PathBuf>, keep: bool) -> Result<()> {
    let exe = std::env::current_exe()?;
    let owned_tmp = dir.is_none();
    let dir =
        dir.unwrap_or_else(|| std::env::temp_dir().join(format!("vwl-wow-{}", std::process::id())));
    if dir.exists() && fs::read_dir(&dir)?.next().is_some() {
        return Err(VwlError::InvalidTask(format!(
            "{} is not empty; the demo only runs in a fresh directory",
            dir.display()
        )));
    }
    fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    let mut d = Demo {
        exe,
        home: dir.join(".demo-home"),
        dir: dir.clone(),
        log: String::new(),
        step: 0,
    };
    d.say("# VWL WOW demo - zero backend, no network, no LLM, every line asserted");
    d.say(format!("project: {}", dir.display()));

    // 1 -------------------------------------------------------------------------------------
    d.begin("A small project with a bug and a falsifiable test");
    d.git(&dir, &["init", "-q", "-b", "main"])?;
    fs::write(dir.join("calc.sh"), "#!/bin/sh\necho $(($1 - $2))\n")?;
    fs::write(
        dir.join("test.sh"),
        "#!/bin/sh\n[ \"$(sh ./calc.sh 2 3)\" = \"5\" ]\n",
    )?;
    d.git(&dir, &["add", "-A"])?;
    d.git(&dir, &["commit", "-q", "-m", "base: add() subtracts"])?;
    let red = d.vwl(&["--help"]);
    d.expect(red.ok, "vwl binary runs")?;
    let sh = Command::new("sh")
        .arg("test.sh")
        .current_dir(&dir)
        .status()?;
    d.expect(!sh.success(), "test.sh FAILS on the base commit (RED)")?;

    // 2 -------------------------------------------------------------------------------------
    d.begin("Install VWL, register SpecWriter / Developer / Validator nodes, keep keys out of git");
    let init = d.must(
        d.vwl(&["init", "--no-hooks", "--harness", "opencode"]),
        "vwl init",
    )?;
    d.expect(
        init.stdout.contains("gates") || init.stdout.contains("Bootstrap") || init.ok,
        "vwl init completed",
    )?;
    d.must(
        d.vwl(&[
            "node",
            "init",
            "--role",
            "spec_writer",
            "--name",
            "Demo SpecWriter",
            "--alias",
            "N001",
        ]),
        "node init spec_writer",
    )?;
    let nodes = d.vwl(&["node", "list"]);
    for n in ["N001", "N101", "N201"] {
        d.expect(nodes.stdout.contains(n), &format!("node {n} registered"))?;
    }
    let keys = count_signing_keys(&d.home.join("secure-store"));
    d.expect(
        keys >= 3,
        &format!(
            "{keys} distinct signing keys live in the credential store {} (not in git)",
            d.home.join("secure-store").display()
        ),
    )?;
    d.git(&dir, &["add", "-A"])?;
    let tracked = d.git(&dir, &["ls-files"])?;
    d.expect(
        !tracked.contains(".key"),
        "git add -A staged NO private key file (init protects them)",
    )?;
    d.expect(
        !tracked.contains(".vwl/worktrees"),
        "transient worktrees are not tracked",
    )?;
    // The canonical line (agent-main) was created by `vwl init` at this commit; the task is based on it.
    let base = d.git(&dir, &["rev-parse", "HEAD"])?;
    let canon_head = d.git(&dir, &["rev-parse", "agent-main"])?;
    d.expect(
        canon_head == base,
        "canonical line agent-main starts at the project base commit",
    )?;

    // 3 -------------------------------------------------------------------------------------
    d.begin("SpecWriter admits a falsifiable task into the ledger");
    let spec = d.must(
        d.vwl(&[
            "spec",
            "new",
            "--id",
            "DEMO-1",
            "--objective",
            "add() must add",
            "-a",
            "sh test.sh",
        ]),
        "spec new",
    )?;
    d.expect(
        spec.stdout.contains("admitted"),
        "task DEMO-1 admitted with acceptance `sh test.sh`",
    )?;

    // 4 -------------------------------------------------------------------------------------
    d.begin("Developer claims DEMO-1 on harness A; harness A runs out of quota mid-way");
    let claim = d.must(d.vwl(&["claim", "DEMO-1", "--actor", "N101"]), "claim")?;
    d.expect(claim.stdout.contains("fence=1"), "claim granted at fence 1")?;
    d.must(
        d.vwl(&[
            "wu",
            "begin",
            "DEMO-1",
            "--node",
            "N101",
            "--harness",
            "opencode",
            "--model",
            "scripted-a",
        ]),
        "wu begin",
    )?;
    let red_run = d.vwl(&[
        "verify",
        "acceptance",
        "DEMO-1",
        "--candidate",
        &base,
        "--json",
    ]);
    d.expect(
        !red_run.ok,
        "independent acceptance run proves RED on the base (verifier exits non-zero)",
    )?;
    let digest = red_run
        .stdout
        .lines()
        .find_map(|l| {
            l.trim()
                .strip_prefix("\"stdout_digest\": \"")
                .map(|r| r.trim_end_matches(&['"', ','][..]).to_string())
        })
        .unwrap_or_default();
    d.expect(
        digest.len() == 64,
        "RED receipt digest captured from the real run",
    )?;
    let receipt = format!("sha256:{digest}");
    let cp = d.must(
        d.vwl(&[
            "wu",
            "checkpoint",
            "DEMO-1",
            "--reason",
            "QUOTA_EXHAUSTED",
            "--verified",
            &format!("reproduce={receipt}"),
            "--verified",
            &format!("prove_RED={receipt}"),
            "--partial",
            "implement",
            "--note",
            "found the bug in calc.sh, fix not written yet",
        ]),
        "wu checkpoint",
    )?;
    d.expect(
        cp.stdout.contains("QUOTA_EXHAUSTED") && cp.stdout.contains("lease released"),
        "EX-1 interrupted with QUOTA_EXHAUSTED; lease released",
    )?;

    // 5 -------------------------------------------------------------------------------------
    d.begin(
        "Another harness continues: new generation, new fence, only receipt-backed work reused",
    );
    let ho = d.must(
        d.vwl(&[
            "wu",
            "handoff",
            "DEMO-1",
            "--node",
            "N101",
            "--harness",
            "claude",
            "--model",
            "scripted-b",
        ]),
        "wu handoff",
    )?;
    d.expect(
        ho.stdout.contains("Generation:        2") && ho.stdout.contains("Fence:             2"),
        "EX-2 started: generation 2 at fence 2 on harness claude",
    )?;
    d.expect(
        ho.stdout
            .contains("Reused (verified): reproduce, prove_RED"),
        "verified RED evidence reused (not re-done)",
    )?;
    d.expect(
        ho.stdout.contains("Context (unverified)"),
        "partial work is context only, never evidence",
    )?;
    let stale = d.vwl(&[
        "wu",
        "submit",
        "DEMO-1",
        "--candidate",
        &base,
        "--base",
        &base,
        "--fence",
        "1",
        "--actor",
        "N101",
    ]);
    d.expect(
        !stale.ok
            && (stale.stderr.to_lowercase().contains("another")
                || stale.stderr.to_lowercase().contains("newer")),
        "late write from the old harness is rejected with friendly stale-fence guidance",
    )?;

    // 6 -------------------------------------------------------------------------------------
    d.begin("Independent verification on a clean checkout: a bad candidate is REJECTED, the fix is CONFIRMED");
    d.must(d.vwl(&["work", "DEMO-1"]), "vwl work")?;
    let wt = dir.join(".vwl").join("worktrees").join("DEMO-1");
    fs::write(
        wt.join("calc.sh"),
        "#!/bin/sh\n# TODO fix later\necho $(($1 - $2))\n",
    )?;
    d.git(&wt, &["add", "calc.sh"])?;
    d.git(
        &wt,
        &[
            "commit",
            "-q",
            "--no-verify",
            "-m",
            "attempt 1: comment only",
        ],
    )?;
    let bad = d.git(&wt, &["rev-parse", "HEAD"])?;
    d.must(
        d.vwl(&[
            "wu",
            "submit",
            "DEMO-1",
            "--candidate",
            &bad,
            "--base",
            &base,
            "--fence",
            "2",
            "--actor",
            "N101",
        ]),
        "submit bad",
    )?;
    let rej = d.vwl(&["verify", "acceptance", "DEMO-1", "--candidate", &bad]);
    d.expect(
        !rej.ok && rej.stdout.contains("[FAIL] sh test.sh") && rej.stdout.contains("Rejected"),
        "candidate 1 REJECTED by real acceptance proof (exit 1)",
    )?;
    fs::write(wt.join("calc.sh"), "#!/bin/sh\necho $(($1 + $2))\n")?;
    d.git(&wt, &["add", "calc.sh"])?;
    d.git(
        &wt,
        &["commit", "-q", "--no-verify", "-m", "attempt 2: fix add()"],
    )?;
    let good = d.git(&wt, &["rev-parse", "HEAD"])?;
    d.must(
        d.vwl(&[
            "wu",
            "submit",
            "DEMO-1",
            "--candidate",
            &good,
            "--base",
            &base,
            "--fence",
            "2",
            "--actor",
            "N101",
        ]),
        "submit fix",
    )?;
    let ok = d.must(
        d.vwl(&["verify", "acceptance", "DEMO-1", "--candidate", &good]),
        "acceptance of fix",
    )?;
    d.expect(
        ok.stdout.contains("[PASS] sh test.sh") && ok.stdout.contains("Confirmed"),
        "candidate 2 Confirmed with a real PASS proof",
    )?;

    // 7 -------------------------------------------------------------------------------------
    d.begin("Compose and canonicalize onto agent-main (strict linear CAS)");
    d.must(d.vwl(&["compose", &good, "--base", &base]), "compose")?;
    let canon = d.must(
        d.vwl(&[
            "canonicalize",
            &good,
            "--expected-parent",
            &base,
            "--task",
            "DEMO-1",
        ]),
        "canonicalize",
    )?;
    d.expect(
        canon.stdout.contains("Advanced") && canon.stdout.contains("agent-main"),
        "agent-main advanced atomically to the confirmed candidate",
    )?;

    // 8 -------------------------------------------------------------------------------------
    d.begin("Delete everything but git: a fresh clone replays the same authoritative state");
    d.git(&dir, &["add", "-A"])?;
    let tracked = d.git(&dir, &["ls-files"])?;
    d.expect(
        !tracked.contains(".key"),
        "ledger committed without any private key",
    )?;
    d.git(
        &dir,
        &[
            "commit",
            "-q",
            "--no-verify",
            "-m",
            "ledger: DEMO-1 lineage, proofs, decisions",
        ],
    )?;
    let clone = dir.with_file_name(format!(
        "{}-clone",
        dir.file_name().and_then(|n| n.to_str()).unwrap_or("wow")
    ));
    if clone.exists() {
        fs::remove_dir_all(&clone)?;
    }
    d.git(
        &dir,
        &[
            "clone",
            "-q",
            dir.to_str().unwrap_or("."),
            clone.to_str().unwrap_or("."),
        ],
    )?;
    let empty_home = dir.join(".empty-home");
    let replay = d.must(
        d.vwl_in(&clone, &empty_home, &["replay"]),
        "replay in fresh clone",
    )?;
    d.expect(
        replay.stdout.contains(&good),
        "fresh clone replay reconstructs the Confirmed WorkUnit (no chat, cache or keys needed)",
    )?;

    // 9 -------------------------------------------------------------------------------------
    d.begin("Explain it: why / lineage / Pages projection");
    let why = d.must(d.vwl_in(&clone, &empty_home, &["why", &good]), "why")?;
    d.expect(
        why.stdout.contains("CONFIRMED"),
        &format!(
            "`vwl why` shows the commit became canonical because of a CONFIRMED decision\n--- why output ---\n{}",
            why.stdout.trim()
        ),
    )?;
    let lin = d.must(d.vwl(&["wu", "lineage", "DEMO-1"]), "lineage")?;
    d.expect(
        lin.stdout.contains("INTERRUPTED(QUOTA_EXHAUSTED)") && lin.stdout.contains("handoffs=1"),
        "execution lineage EX-1 -> EX-2 with handoff telemetry",
    )?;
    d.must(d.vwl(&["pages", "install"]), "pages install")?;
    d.must(d.vwl(&["pages", "sync"]), "pages sync")?;
    let ps = d.must(d.vwl(&["pages", "status"]), "pages status")?;
    d.expect(
        ps.stdout.contains("parity=sha256:"),
        "Repo Pages projection is in parity with the ledger",
    )?;

    // 10 ------------------------------------------------------------------------------------
    d.begin("Something went wrong? /report prepares a sanitized, local, previewable report");
    let fake_token = format!("{}_{}", "ghp", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let cmdline = format!("vwl dev --token={fake_token} /Users/alice/private-project");
    let rep = d.must(
        d.vwl(&[
            "feedback",
            "prepare",
            "--category",
            "bug",
            "--command",
            &cmdline,
            "--error-code",
            "STALE_FENCE",
            "--harness",
            "claude",
        ]),
        "feedback prepare",
    )?;
    d.expect(
        !rep.stdout.contains(&fake_token) && !rep.stdout.contains("alice"),
        "seeded token and home path are gone from the preview",
    )?;
    d.expect(
        rep.stdout.contains("REDACTED") && rep.stdout.contains("Nothing was uploaded"),
        "preview shows REDACTED markers; nothing was uploaded",
    )?;
    let rid = field_after(&rep.stdout, "Exported:").unwrap_or_default();
    d.expect(
        !rid.is_empty(),
        "report exported locally under .vwl/reports/",
    )?;

    d.say("");
    d.say(format!("WOW DEMO PASSED ({TOTAL}/{TOTAL} steps) - zero backend, no network, no LLM; project kept at {}", dir.display()));
    fs::write(dir.join("WOW.md"), format!("```text\n{}```\n", d.log))?;
    let _ = fs::remove_dir_all(&clone);
    if owned_tmp && !keep {
        let _ = fs::remove_dir_all(&dir);
    }
    Ok(())
}
