import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";
import { prepareDist, DISTRIBUTIONS } from "./prepare-dist.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const tmp = mkdtempSync(join(tmpdir(), "vwl-dist-"));

const internal = prepareDist("internal", join(tmp, "internal"));
assert.equal(internal.pkg.name, "@aep/vwl");
assert.equal(internal.pkg.publishConfig.registry, "https://artifactory.corp.adobe.com/artifactory/api/npm/npm-aep-release-local/");
assert.equal(internal.pkg.vwl.supportRepo, "Adobe-Experience-Platform/vwl");
assert.ok(internal.pkg.repository.url.includes("Adobe-Experience-Platform/vwl"));
assert.equal(internal.pkg.scripts.postinstall, undefined);

const external = prepareDist("external", join(tmp, "external"));
assert.equal(external.pkg.name, "@horia-ai/vwl");
assert.equal(external.pkg.publishConfig.registry, "https://registry.npmjs.org/");
assert.equal(external.pkg.vwl.supportRepo, "horia-ai/vwl");

// the two distributions never share a package name, registry or support target
for (const k of ["package", "publishRegistry", "supportRepo"]) {
  assert.notEqual(DISTRIBUTIONS.internal[k], DISTRIBUTIONS.external[k], k);
}
// the working tree package.json is untouched
assert.equal(JSON.parse(readFileSync(resolve(here, "../packages/vwl/package.json"), "utf8")).name, "@horia-ai/vwl");
assert.ok(!existsSync(join(tmp, "internal", "node_modules")));
assert.throws(() => prepareDist("nope", join(tmp, "x")), /UNKNOWN_DISTRIBUTION/);

// publish script: dry run prints the plan, never publishes, never prints a token
const r = spawnSync("bash", [resolve(here, "publish-dist.sh"), "internal", "--dry-run", "--skip-build"], {
  encoding: "utf8",
  env: { ...process.env, NPM_TOKEN: "npm_SECRETSECRETSECRETSECRETSECRETSECRET", ARTIFACTORY_API_TOKEN: "AKCpSECRETSECRETSECRET" },
});
const out = r.stdout + r.stderr;
assert.equal(r.status, 0, out);
assert.match(out, /DRY RUN/);
assert.match(out, /@aep\/vwl/);
assert.match(out, /npm-aep-release-local/);
assert.ok(!out.includes("SECRETSECRET"), "tokens must never be printed");
const bad = spawnSync("bash", [resolve(here, "publish-dist.sh"), "bogus", "--dry-run", "--skip-build"], { encoding: "utf8" });
assert.notEqual(bad.status, 0);
const sync = spawnSync("bash", [resolve(here, "test-sync-remotes.sh")], { encoding: "utf8" });
assert.equal(sync.status, 0, sync.stdout + sync.stderr);
console.log("prepare-dist/publish-dist/sync-remotes: all checks passed");
