import { describe, it, expect } from "vitest";
import { mkdtempSync, rmSync, existsSync, symlinkSync, mkdirSync, writeFileSync, copyFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { findVwlBinary, runCli, runNodeFallback } from "../bin/vwl.js";

describe("@horia-ai/vwl NPX CLI Runner", () => {
  it("executes vwl --help successfully returning status code 0", () => {
    const status = runCli(["--help"]);
    expect(status).toBe(0);
  });

  it("locates the compiled vwl binary in workspace target/debug", () => {
    const binary = findVwlBinary();
    expect(binary).not.toBeNull();
    expect(binary).toContain("vwl");
  });

  it("executes vwl bootstrap --help successfully returning status code 0", () => {
    const status = runCli(["bootstrap", "--help"]);
    expect(status).toBe(0);
  });

  it("executes runNodeFallback with help and status cleanly", () => {
    expect(runNodeFallback(["--help"])).toBe(0);
    expect(runNodeFallback(["status"])).toBe(0);
  });

  it("executes runNodeFallback postinstall safely skipping own repo", () => {
    expect(runNodeFallback(["postinstall"])).toBe(0);
  });

  it("executes postinstall in downstream INIT_CWD to auto-bootstrap", () => {
    const tempDir = mkdtempSync(join(tmpdir(), "vwl-postinstall-test-"));
    const origInitCwd = process.env.INIT_CWD;
    try {
      process.env.INIT_CWD = tempDir;
      const status = runNodeFallback(["postinstall"]);
      expect(status).toBe(0);
      expect(existsSync(join(tempDir, ".vwl/gates.yaml"))).toBe(true);
      expect(existsSync(join(tempDir, ".vwl/project.yaml"))).toBe(true);
      expect(existsSync(join(tempDir, "AGENTS.md"))).toBe(true);
      expect(existsSync(join(tempDir, ".opencode/skills/repo-bootstrap-initializer/SKILL.md"))).toBe(true);
      expect(existsSync(join(tempDir, ".opencode/skills/spec-writer-adversarial-skeptic/SKILL.md"))).toBe(true);
    } finally {
      process.env.INIT_CWD = origInitCwd;
      rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("executes spec new and validates falsifiable criteria in runNodeFallback", () => {
    const tempDir = mkdtempSync(join(tmpdir(), "vwl-spec-test-"));
    try {
      const validStatus = runNodeFallback(
        ["spec", "new", "--id", "NODE-TASK-1", "--objective", "Implement feature", "-a", "npm test", "--non-interactive"],
        tempDir
      );
      expect(validStatus).toBe(0);
      expect(existsSync(join(tempDir, ".vwl/ledger/tasks/NODE-TASK-1.yaml"))).toBe(true);

      const listStatus = runNodeFallback(["spec", "list"], tempDir);
      expect(listStatus).toBe(0);

      // Rejects subjective
      const subjStatus = runNodeFallback(
        ["spec", "new", "--id", "NODE-TASK-2", "--objective", "Clean feature", "-a", "clean code", "--non-interactive"],
        tempDir
      );
      expect(subjStatus).toBe(1);

      // Rejects conversational
      const convStatus = runNodeFallback(
        ["spec", "new", "--id", "NODE-TASK-3", "--objective", "Implement as discussed in our chat", "-a", "npm test", "--non-interactive"],
        tempDir
      );
      expect(convStatus).toBe(1);
    } finally {
      rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("executes spec from-issue and spec repair in runNodeFallback", () => {
    const tempDir = mkdtempSync(join(tmpdir(), "vwl-issue-spec-test-"));
    try {
      const issueStatus = runNodeFallback(["spec", "from-issue", "235"], tempDir);
      expect(issueStatus).toBe(0);
      expect(existsSync(join(tempDir, ".vwl/ledger/tasks/ISSUE-235.yaml"))).toBe(true);

      const repairStatus = runNodeFallback(["spec", "repair", "REG-001"], tempDir);
      expect(repairStatus).toBe(0);
      expect(existsSync(join(tempDir, ".vwl/ledger/tasks/REPAIR-REG-001.yaml"))).toBe(true);
    } finally {
      rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("executes wu submit, list, and show in runNodeFallback", () => {
    const tempDir = mkdtempSync(join(tmpdir(), "vwl-wu-test-"));
    try {
      const submitStatus = runNodeFallback(
        ["wu", "submit", "TASK-100", "--candidate", "cand_abc123", "--base", "base_xyz"],
        tempDir
      );
      expect(submitStatus).toBe(0);
      expect(existsSync(join(tempDir, ".vwl/ledger/work_units/cand_abc123.yaml"))).toBe(true);

      const listStatus = runNodeFallback(["wu", "list"], tempDir);
      expect(listStatus).toBe(0);

      const showStatus = runNodeFallback(["wu", "show", "cand_abc123"], tempDir);
      expect(showStatus).toBe(0);
    } finally {
      rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("executes wallet, rep, and bootstrap --ci cleanly in runNodeFallback", () => {
    const tempDir = mkdtempSync(join(tmpdir(), "vwl-aux-test-"));
    try {
      expect(runNodeFallback(["wallet"], tempDir)).toBe(0);
      expect(runNodeFallback(["wallet", "payout"], tempDir)).toBe(0);
      expect(runNodeFallback(["wallet", "deposit", "--project", "test-project", "--amount", "250"], tempDir)).toBe(0);
      expect(runNodeFallback(["rep"], tempDir)).toBe(0);

      const ciStatus = runNodeFallback(["bootstrap", "--ci"], tempDir);
      expect(ciStatus).toBe(0);
      expect(existsSync(join(tempDir, ".github/workflows/vwl-verify.yml"))).toBe(true);
    } finally {
      rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("executes spec split into sequential subtasks in runNodeFallback", () => {
    const tempDir = mkdtempSync(join(tmpdir(), "vwl-split-test-"));
    try {
      const splitStatus = runNodeFallback(
        ["spec", "split", "FEAT-10", "--subtasks", "- [ ] First part, - [ ] Second part, - [ ] Third part"],
        tempDir
      );
      expect(splitStatus).toBe(0);
      expect(existsSync(join(tempDir, ".vwl/ledger/tasks/FEAT-10-1.yaml"))).toBe(true);
      expect(existsSync(join(tempDir, ".vwl/ledger/tasks/FEAT-10-2.yaml"))).toBe(true);
      expect(existsSync(join(tempDir, ".vwl/ledger/tasks/FEAT-10-3.yaml"))).toBe(true);
    } finally {
      rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("verifies compiled Rust vwl binary SHA-256 digest and version contract", async () => {
    const { findVwlBinary, inspectVwlBinary, isNativeVwlBinary, verifyBinaryContract, runCli } = await import("../bin/vwl.js");
    const bin = findVwlBinary();
    if (bin) {
      expect(isNativeVwlBinary(bin)).toBe(true);
      expect(bin.endsWith(".js")).toBe(false);
      const info = inspectVwlBinary(bin);
      expect(info).not.toBeNull();
      expect(info.sha256).toMatch(/^sha256:[0-9a-f]{64}$/);
      expect(info.version).toContain("vwl");
      expect(info.authority).toBe("rust-vwl-core");
      expect(verifyBinaryContract(bin, { sha256: info.sha256 }).valid).toBe(true);
      expect(verifyBinaryContract(bin, { sha256: "sha256:deadbeef" }).valid).toBe(false);
      expect(runCli(["--npx-info"])).toBe(0);
    }
  });

  it("never recurses on symlinked npm bin/vwl wrapper", () => {
    const tempDir = mkdtempSync(join(tmpdir(), "vwl-symlink-test-"));
    try {
      const linkPath = join(tempDir, "vwl");
      const targetScript = join(process.cwd(), "bin/vwl.js");
      symlinkSync(targetScript, linkPath);
      const res = spawnSync(linkPath, ["--npx-info"], { encoding: "utf-8" });
      expect(res.status).toBe(0);
      const parsed = JSON.parse(res.stdout);
      expect(parsed.launcher).toBe("@horia-ai/vwl");
      if (parsed.info) {
        expect(parsed.info.binaryPath).not.toBe(linkPath);
        expect(parsed.info.binaryPath.endsWith(".js")).toBe(false);
      }
    } finally {
      rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("discovers bundled multi-OS native binary layout cleanly", async () => {
    const { findVwlBinary, getBundledBinaryPath, loadBundledManifest } = await import("../bin/vwl.js");
    const realBin = findVwlBinary();
    const fakeBinDir = mkdtempSync(join(tmpdir(), "vwl-native-bin-"));
    try {
      const platArch = `${process.platform}-${process.arch}`;
      const archDir = join(fakeBinDir, "native", platArch);
      mkdirSync(archDir, { recursive: true });
      const binName = process.platform === "win32" ? "vwl.exe" : "vwl";
      const staged = join(archDir, binName);
      if (realBin) {
        copyFileSync(realBin, staged);
        expect(getBundledBinaryPath(process.platform, process.arch, fakeBinDir)).toBe(staged);
      }
      writeFileSync(
        join(fakeBinDir, "native", "manifest.json"),
        JSON.stringify({ binaries: { [platArch]: { file: binName, sha256: "sha256:00" } } })
      );
      expect(loadBundledManifest(fakeBinDir)?.binaries?.[platArch]?.file).toBe(binName);
    } finally {
      rmSync(fakeBinDir, { recursive: true, force: true });
    }
  });
});
