import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { applyBrowserHelperEnv, BROWSER_HELPER_ENV_NAMES } from "./browserHelperEnv.ts";

const APP = "/Applications/GOAT 2 (Dev).app";
const RESOURCES = `${APP}/Contents/Resources`;
const EXEC = `${APP}/Contents/MacOS/GOAT 2 (Dev)`;
const ENTRY = `${RESOURCES}/browser-helper/dist/main.js`;

describe("browser helper env (bundled launch contract)", () => {
  it("a packaged app points the host at its own browser helper, run by the bundled Node", () => {
    const env: NodeJS.ProcessEnv = {
      GOAT2_BROWSER_HELPER_ENTRY: "/elsewhere/main.ts",
      GOAT2_BROWSER_HELPER_NODE: "node",
      GOAT2_BROWSER_HELPER_RUN_AS_NODE: "0",
    };
    const entry = applyBrowserHelperEnv(env, {
      packaged: true,
      resourcesPath: RESOURCES,
      execPath: EXEC,
      exists: (p) => p === ENTRY || p === `${RESOURCES}/node/bin/node`,
    });
    assert.equal(entry, ENTRY);
    assert.equal(env.GOAT2_BROWSER_HELPER_ENTRY, ENTRY);
    assert.equal(env.GOAT2_BROWSER_HELPER_NODE, `${RESOURCES}/node/bin/node`);
    assert.equal(env.GOAT2_BROWSER_HELPER_RUN_AS_NODE, undefined);
    assert.equal(env.ELECTRON_RUN_AS_NODE, undefined, "the host does not need Electron Node mode");
  });

  it("a packaged app without the browser helper drops all inherited values instead of using them", () => {
    const env: NodeJS.ProcessEnv = {
      GOAT2_BROWSER_HELPER_ENTRY: "/elsewhere/main.ts",
      GOAT2_BROWSER_HELPER_NODE: "/usr/local/bin/node",
      GOAT2_BROWSER_HELPER_RUN_AS_NODE: "1",
      PATH: "/usr/bin",
    };
    assert.equal(
      applyBrowserHelperEnv(env, { packaged: true, resourcesPath: RESOURCES, execPath: EXEC, exists: () => false }),
      null,
    );
    for (const name of BROWSER_HELPER_ENV_NAMES) {
      assert.equal(env[name], undefined);
    }
    assert.equal(env.PATH, "/usr/bin");
  });

  it("an unpackaged run preserves developer overrides without mutating env", () => {
    const env: NodeJS.ProcessEnv = {
      GOAT2_BROWSER_HELPER_ENTRY: "/repo/apps/browser-helper/dist/main.js",
      GOAT2_BROWSER_HELPER_NODE: "/opt/homebrew/bin/node",
    };
    assert.equal(
      applyBrowserHelperEnv(env, { packaged: false, resourcesPath: RESOURCES, execPath: EXEC, exists: () => true }),
      "/repo/apps/browser-helper/dist/main.js",
    );
    assert.deepEqual(env, {
      GOAT2_BROWSER_HELPER_ENTRY: "/repo/apps/browser-helper/dist/main.js",
      GOAT2_BROWSER_HELPER_NODE: "/opt/homebrew/bin/node",
    });

    const emptyEnv: NodeJS.ProcessEnv = {};
    assert.equal(
      applyBrowserHelperEnv(emptyEnv, { packaged: false, resourcesPath: RESOURCES, execPath: EXEC, exists: () => true }),
      null,
    );
    assert.deepEqual(emptyEnv, {});
  });
});
