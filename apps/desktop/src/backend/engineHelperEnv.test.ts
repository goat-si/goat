import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { applyEngineHelperEnv, engineHelperRuntime } from "./engineHelperEnv.ts";
import { bundledHelperNodePath } from "./helperNodeRuntime.ts";

const APP = "/Applications/GOAT 2 (Dev).app";
const RESOURCES = `${APP}/Contents/Resources`;
const EXEC = `${APP}/Contents/MacOS/GOAT 2 (Dev)`;
const ENTRY = `${RESOURCES}/engine-helper/dist/main.js`;
const NODE = `${RESOURCES}/node/bin/node`;

describe("engine helper env (P2-S launch contract)", () => {
  it("a packaged app without its own Node falls back to its Electron binary as Node", () => {
    const env: NodeJS.ProcessEnv = { GOAT2_ENGINE_HELPER_ENTRY: "/elsewhere/main.ts", GOAT2_ENGINE_HELPER_NODE: "node" };
    const entry = applyEngineHelperEnv(env, { packaged: true, resourcesPath: RESOURCES, execPath: EXEC, exists: (p) => p === ENTRY });
    assert.equal(entry, ENTRY);
    assert.equal(env.GOAT2_ENGINE_HELPER_ENTRY, ENTRY);
    assert.equal(env.GOAT2_ENGINE_HELPER_NODE, EXEC);
    assert.equal(env.GOAT2_ENGINE_HELPER_RUN_AS_NODE, "1");
    assert.equal(env.ELECTRON_RUN_AS_NODE, undefined, "only the helper child gets ELECTRON_RUN_AS_NODE, from the host");
    assert.equal(engineHelperRuntime(env), "electron-run-as-node");
  });

  it("a packaged app with its own Node runs the helper on it, without ELECTRON_RUN_AS_NODE", () => {
    const env: NodeJS.ProcessEnv = { GOAT2_ENGINE_HELPER_RUN_AS_NODE: "1", GOAT2_ENGINE_HELPER_NODE: "node" };
    const exists = (p: string) => p === ENTRY || p === NODE;
    assert.equal(applyEngineHelperEnv(env, { packaged: true, resourcesPath: RESOURCES, execPath: EXEC, exists, platform: "darwin" }), ENTRY);
    assert.equal(env.GOAT2_ENGINE_HELPER_ENTRY, ENTRY);
    assert.equal(env.GOAT2_ENGINE_HELPER_NODE, NODE);
    assert.equal(env.GOAT2_ENGINE_HELPER_RUN_AS_NODE, undefined, "an inherited RUN_AS_NODE never survives");
    assert.equal(engineHelperRuntime(env), "standalone-node");
  });

  it("the shipped Node sits at node/bin/node, or node\\node.exe on Windows", () => {
    assert.equal(bundledHelperNodePath("/r", "darwin"), "/r/node/bin/node");
    assert.equal(bundledHelperNodePath("/r", "linux"), "/r/node/bin/node");
    assert.match(bundledHelperNodePath("/r", "win32"), /node[\\/]node\.exe$/u);
    const winEnv: NodeJS.ProcessEnv = {};
    const winNode = bundledHelperNodePath(RESOURCES, "win32");
    applyEngineHelperEnv(winEnv, { packaged: true, resourcesPath: RESOURCES, execPath: EXEC, exists: (p) => p === ENTRY || p === winNode, platform: "win32" });
    assert.equal(winEnv.GOAT2_ENGINE_HELPER_NODE, winNode);
    assert.equal(engineHelperRuntime(winEnv), "standalone-node");
  });

  it("a packaged app without the helper drops inherited values instead of using them", () => {
    const env: NodeJS.ProcessEnv = { GOAT2_ENGINE_HELPER_ENTRY: "/elsewhere/main.ts", GOAT2_ENGINE_HELPER_RUN_AS_NODE: "1" };
    assert.equal(applyEngineHelperEnv(env, { packaged: true, resourcesPath: RESOURCES, execPath: EXEC, exists: (p) => p === NODE }), null);
    assert.equal(env.GOAT2_ENGINE_HELPER_ENTRY, undefined);
    assert.equal(env.GOAT2_ENGINE_HELPER_NODE, undefined);
    assert.equal(env.GOAT2_ENGINE_HELPER_RUN_AS_NODE, undefined);
    assert.equal(engineHelperRuntime(env), null);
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
