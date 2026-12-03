#!/usr/bin/env node
// Stage packages/vwl for one distribution without touching the working tree.
//   node scripts/prepare-dist.mjs <internal|external> --out <dir>
// Rewrites name, registry, repository and records the support target the binary must have been built with.
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
export const DISTRIBUTIONS = JSON.parse(readFileSync(resolve(here, "distributions.json"), "utf8"));

export function prepareDist(dist, outDir, srcDir = resolve(here, "../packages/vwl")) {
  const cfg = DISTRIBUTIONS[dist];
  if (!cfg) {
    throw new Error(`UNKNOWN_DISTRIBUTION: '${dist}' (expected ${Object.keys(DISTRIBUTIONS).join("|")})`);
  }
  rmSync(outDir, { recursive: true, force: true });
  mkdirSync(outDir, { recursive: true });
  cpSync(srcDir, outDir, {
    recursive: true,
    filter: (p) => !/(^|\/)(node_modules|tests)(\/|$)/.test(p),
  });
  const pkgPath = resolve(outDir, "package.json");
  const pkg = JSON.parse(readFileSync(pkgPath, "utf8"));
  pkg.name = cfg.package;
  pkg.publishConfig = { access: cfg.access, registry: cfg.publishRegistry, provenance: cfg.provenance };
  pkg.repository = { type: "git", url: cfg.repositoryUrl, directory: "packages/vwl" };
  pkg.vwl = { distribution: dist, supportRepo: cfg.supportRepo };
  delete pkg.scripts?.postinstall;
  delete pkg.devDependencies;
  writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + "\n");
  return { cfg, pkg };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const [dist, flag, out] = process.argv.slice(2);
  if (!dist || flag !== "--out" || !out) {
    console.error("usage: prepare-dist.mjs <internal|external> --out <dir>");
    process.exit(2);
  }
  try {
    const { cfg } = prepareDist(dist, resolve(out));
    console.log(`prepared ${cfg.package} for ${dist}; support target ${cfg.supportRepo}`);
  } catch (e) {
    console.error(String(e.message || e));
    process.exit(1);
  }
}
