import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { CHILD_NODE_OPTIONS, prepareChildEnv } from "../src/runtimeEnv.ts";

describe("helper runtime env", () => {
  it("drops ELECTRON_RUN_AS_NODE so engines and the agents they start never inherit it", () => {
    const env: NodeJS.ProcessEnv = { ELECTRON_RUN_AS_NODE: "1", PATH: "/bin" };
    prepareChildEnv(env);
    assert.deepEqual(env, { PATH: "/bin" });
  });

  it("hands the host's NODE_OPTIONS, carried past the helper's own Node, back to its children", () => {
    const env: NodeJS.ProcessEnv = { [CHILD_NODE_OPTIONS]: "--use-system-ca" };
    prepareChildEnv(env);
    assert.deepEqual(env, { NODE_OPTIONS: "--use-system-ca" });
  });

  it("keeps a NODE_OPTIONS the host set for the helper itself", () => {
    const env: NodeJS.ProcessEnv = { [CHILD_NODE_OPTIONS]: "--use-system-ca", NODE_OPTIONS: "--max-old-space-size=64" };
    prepareChildEnv(env);
    assert.deepEqual(env, { NODE_OPTIONS: "--max-old-space-size=64" });
  });

  it("leaves NODE_OPTIONS alone when nothing was carried", () => {
    const env: NodeJS.ProcessEnv = { NODE_OPTIONS: "--trace-warnings" };
    prepareChildEnv(env);
    assert.deepEqual(env, { NODE_OPTIONS: "--trace-warnings" });
  });
});
