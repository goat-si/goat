import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { applyForgeHelperEnv, FORGE_HELPER_ENV_NAMES } from "./forgeHelperEnv.ts";

const APP = "/Applications/GOAT 2 (Dev).app";
const RESOURCES = `${APP}/Contents/Resources`;
const EXEC = `${APP}/Contents/MacOS/GOAT 2 (Dev)`;
const ENTRY = `${RESOURCES}/forge-helper/dist/main.js`;

describe("forge helper env (bundled launch contract)", () => {
  it("a packaged app points the host at its own forge helper, run by the bundled Node", () => {
    const env: NodeJS.ProcessEnv = {
      GOAT2_FORGE_HELPER_ENTRY: "/elsewhere/main.ts",
      GOAT2_FORGE_HELPER_NODE: "node",
      GOAT2_FORGE_HELPER_RUN_AS_NODE: "0",
    };
    const entry = applyForgeHelperEnv(env, {
      packaged: true,
      resourcesPath: RESOURCES,
      execPath: EXEC,
      exists: (p) => p === ENTRY || p === `${RESOURCES}/node/bin/node`,
    });
    assert.equal(entry, ENTRY);
    assert.equal(env.GOAT2_FORGE_HELPER_ENTRY, ENTRY);
    assert.equal(env.GOAT2_FORGE_HELPER_NODE, `${RESOURCES}/node/bin/node`);
    assert.equal(env.GOAT2_FORGE_HELPER_RUN_AS_NODE, undefined);
    assert.equal(env.ELECTRON_RUN_AS_NODE, undefined, "the host does not need Electron Node mode");
  });

  it("a packaged app without the forge helper drops all inherited values instead of using them", () => {
    const env: NodeJS.ProcessEnv = {
      GOAT2_FORGE_HELPER_ENTRY: "/elsewhere/main.ts",
      GOAT2_FORGE_HELPER_NODE: "/usr/local/bin/node",
      GOAT2_FORGE_HELPER_RUN_AS_NODE: "1",
      PATH: "/usr/bin",
    };
    assert.equal(
      applyForgeHelperEnv(env, { packaged: true, resourcesPath: RESOURCES, execPath: EXEC, exists: () => false }),
      null,
    );
    for (const name of FORGE_HELPER_ENV_NAMES) {
      assert.equal(env[name], undefined);
    }
    assert.equal(env.PATH, "/usr/bin");
  });

  it("an unpackaged run preserves developer overrides without mutating env", () => {
    const env: NodeJS.ProcessEnv = {
      GOAT2_FORGE_HELPER_ENTRY: "/repo/apps/forge-helper/dist/main.js",
      GOAT2_FORGE_HELPER_NODE: "/opt/homebrew/bin/node",
    };
    assert.equal(
      applyForgeHelperEnv(env, { packaged: false, resourcesPath: RESOURCES, execPath: EXEC, exists: () => true }),
      "/repo/apps/forge-helper/dist/main.js",
    );
    assert.deepEqual(env, {
      GOAT2_FORGE_HELPER_ENTRY: "/repo/apps/forge-helper/dist/main.js",
      GOAT2_FORGE_HELPER_NODE: "/opt/homebrew/bin/node",
    });

    const emptyEnv: NodeJS.ProcessEnv = {};
    assert.equal(
      applyForgeHelperEnv(emptyEnv, { packaged: false, resourcesPath: RESOURCES, execPath: EXEC, exists: () => true }),
      null,
    );
    assert.deepEqual(emptyEnv, {});
  });
});
