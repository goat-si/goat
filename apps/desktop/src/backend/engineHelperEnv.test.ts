import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { applyEngineHelperEnv } from "./engineHelperEnv.ts";

const APP = "/Applications/GOAT 2 (Dev).app";
const RESOURCES = `${APP}/Contents/Resources`;
const EXEC = `${APP}/Contents/MacOS/GOAT 2 (Dev)`;
const ENTRY = `${RESOURCES}/engine-helper/dist/main.js`;

describe("engine helper env (P2-S launch contract)", () => {
  it("a packaged app points the host at its own helper, run by its Electron binary as Node", () => {
    const env: NodeJS.ProcessEnv = { GOAT2_ENGINE_HELPER_ENTRY: "/elsewhere/main.ts", GOAT2_ENGINE_HELPER_NODE: "node" };
    const entry = applyEngineHelperEnv(env, { packaged: true, resourcesPath: RESOURCES, execPath: EXEC, exists: (p) => p === ENTRY });
    assert.equal(entry, ENTRY);
    assert.equal(env.GOAT2_ENGINE_HELPER_ENTRY, ENTRY);
    assert.equal(env.GOAT2_ENGINE_HELPER_NODE, EXEC);
    assert.equal(env.GOAT2_ENGINE_HELPER_RUN_AS_NODE, "1");
    assert.equal(env.ELECTRON_RUN_AS_NODE, undefined, "only the helper child gets ELECTRON_RUN_AS_NODE, from the host");
  });

  it("a packaged app without the helper drops inherited values instead of using them", () => {
    const env: NodeJS.ProcessEnv = { GOAT2_ENGINE_HELPER_ENTRY: "/elsewhere/main.ts", GOAT2_ENGINE_HELPER_RUN_AS_NODE: "1" };
    assert.equal(applyEngineHelperEnv(env, { packaged: true, resourcesPath: RESOURCES, execPath: EXEC, exists: () => false }), null);
    assert.equal(env.GOAT2_ENGINE_HELPER_ENTRY, undefined);
    assert.equal(env.GOAT2_ENGINE_HELPER_NODE, undefined);
    assert.equal(env.GOAT2_ENGINE_HELPER_RUN_AS_NODE, undefined);
  });

  it("an unpackaged run keeps what the developer set", () => {
    const env: NodeJS.ProcessEnv = { GOAT2_ENGINE_HELPER_ENTRY: "/repo/apps/engine-helper/src/main.ts" };
    assert.equal(
      applyEngineHelperEnv(env, { packaged: false, resourcesPath: RESOURCES, execPath: EXEC, exists: () => true }),
      "/repo/apps/engine-helper/src/main.ts",
    );
    assert.deepEqual(env, { GOAT2_ENGINE_HELPER_ENTRY: "/repo/apps/engine-helper/src/main.ts" });
  });
});
