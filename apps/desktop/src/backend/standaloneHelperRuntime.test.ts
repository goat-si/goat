import assert from "node:assert/strict";
import { test } from "node:test";
import { applyBrowserHelperEnv } from "./browserHelperEnv.ts";
import { applyEngineHelperEnv } from "./engineHelperEnv.ts";
import { applyForgeHelperEnv } from "./forgeHelperEnv.ts";

for (const [name, apply] of [["engine", applyEngineHelperEnv], ["forge", applyForgeHelperEnv], ["browser", applyBrowserHelperEnv]] as const) {
  test(`packaged ${name} helper uses only the bundled standalone Node`, () => {
    const env: NodeJS.ProcessEnv = { [`GOAT2_${name.toUpperCase()}_HELPER_RUN_AS_NODE`]: "1" };
    const resourcesPath = "/app/Contents/Resources";
    const entry = `${resourcesPath}/${name}-helper/dist/main.js`;
    const node = `${resourcesPath}/node/bin/node`;
    assert.equal(apply(env, { packaged: true, resourcesPath, execPath: "/app/electron", exists: (p) => p === entry || p === node }), entry);
    assert.equal(env[`GOAT2_${name.toUpperCase()}_HELPER_NODE`], node);
    assert.equal(env[`GOAT2_${name.toUpperCase()}_HELPER_RUN_AS_NODE`], undefined);
  });

  test(`packaged ${name} helper fails closed when bundled Node is missing`, () => {
    const env: NodeJS.ProcessEnv = {};
    const resourcesPath = "/app/Contents/Resources";
    const entry = `${resourcesPath}/${name}-helper/dist/main.js`;
    assert.throws(() => apply(env, { packaged: true, resourcesPath, execPath: "/app/electron", exists: (p) => p === entry }), /Bundled Node runtime is missing/u);
    assert.equal(env[`GOAT2_${name.toUpperCase()}_HELPER_ENTRY`], undefined);
  });
}
