// Lane P3-B slice 2a packaging: dist/node_modules/@goat2/secret-redaction (scripts/emit-secret-redaction.ts) must
// carry the ruleset of packages/secret-redaction unchanged, and dist code must resolve that copy. Skips when the app
// was not built (no dist); scripts/build-dev-app.sh runs it right after the desktop build.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { it } from "node:test";
import { fileURLToPath } from "node:url";

const desktop = fileURLToPath(new URL("../..", import.meta.url));
const distPackage = `${desktop}dist/node_modules/@goat2/secret-redaction`;
const built = existsSync(`${desktop}dist/preview/CaptureRedaction.js`);

it("ships the package's own ruleset in dist", { skip: built ? false : "apps/desktop/dist is absent (not built)" }, async () => {
  const shipped = readFileSync(`${distPackage}/rules.json`, "utf8");
  const source = readFileSync(`${desktop}../../packages/secret-redaction/rules.json`, "utf8");
  assert.deepEqual(JSON.parse(shipped), JSON.parse(source));
  // dist/preview/*.js resolves the compiled copy, never the workspace sources.
  const resolved = createRequire(`${desktop}dist/preview/CaptureRedaction.js`).resolve("@goat2/secret-redaction");
  assert.equal(resolved, `${distPackage}/src/index.js`);
  const compiled = (await import(resolved)) as typeof import("@goat2/secret-redaction");
  assert.equal(compiled.isSensitiveField({ type: "password" }), true);
  assert.equal(compiled.redactText("Bearer abcdefghijklmnop"), `Bearer ${compiled.REDACTION_REPLACEMENT}`);
});
