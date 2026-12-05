import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { applySpeechHelperEnv, SPEECH_HELPER_ENV_NAMES } from "./speechHelperEnv.ts";

const APP = "/Applications/GOAT 2 (Dev).app";
const RESOURCES = `${APP}/Contents/Resources`;
const EXEC = `${APP}/Contents/MacOS/GOAT 2 (Dev)`;
const ENTRY = `${RESOURCES}/speech-helper/dist/main.js`;

describe("speech helper env (bundled launch contract)", () => {
  it("a packaged app points the host at its own speech helper, run by its Electron binary as Node", () => {
    const env: NodeJS.ProcessEnv = {
      GOAT2_SPEECH_HELPER_ENTRY: "/elsewhere/main.ts",
      GOAT2_SPEECH_HELPER_NODE: "node",
      GOAT2_SPEECH_HELPER_RUN_AS_NODE: "0",
    };
    const entry = applySpeechHelperEnv(env, {
      packaged: true,
      resourcesPath: RESOURCES,
      execPath: EXEC,
      exists: (p) => p === ENTRY,
    });
    assert.equal(entry, ENTRY);
    assert.equal(env.GOAT2_SPEECH_HELPER_ENTRY, ENTRY);
    assert.equal(env.GOAT2_SPEECH_HELPER_NODE, EXEC);
    assert.equal(env.GOAT2_SPEECH_HELPER_RUN_AS_NODE, "1");
    assert.equal(env.ELECTRON_RUN_AS_NODE, undefined, "only the helper child gets ELECTRON_RUN_AS_NODE, from the host");
  });

  it("a packaged app without the speech helper drops all inherited values instead of using them", () => {
    const env: NodeJS.ProcessEnv = {
      GOAT2_SPEECH_HELPER_ENTRY: "/elsewhere/main.ts",
      GOAT2_SPEECH_HELPER_NODE: "/usr/local/bin/node",
      GOAT2_SPEECH_HELPER_RUN_AS_NODE: "1",
      PATH: "/usr/bin",
    };
    assert.equal(
      applySpeechHelperEnv(env, { packaged: true, resourcesPath: RESOURCES, execPath: EXEC, exists: () => false }),
      null,
    );
    for (const name of SPEECH_HELPER_ENV_NAMES) {
      assert.equal(env[name], undefined);
    }
    assert.equal(env.PATH, "/usr/bin");
  });

  it("an unpackaged run preserves developer overrides without mutating env", () => {
    const env: NodeJS.ProcessEnv = {
      GOAT2_SPEECH_HELPER_ENTRY: "/repo/apps/speech-helper/dist/main.js",
      GOAT2_SPEECH_HELPER_NODE: "/opt/homebrew/bin/node",
    };
    assert.equal(
      applySpeechHelperEnv(env, { packaged: false, resourcesPath: RESOURCES, execPath: EXEC, exists: () => true }),
      "/repo/apps/speech-helper/dist/main.js",
    );
    assert.deepEqual(env, {
      GOAT2_SPEECH_HELPER_ENTRY: "/repo/apps/speech-helper/dist/main.js",
      GOAT2_SPEECH_HELPER_NODE: "/opt/homebrew/bin/node",
    });

    const emptyEnv: NodeJS.ProcessEnv = {};
    assert.equal(
      applySpeechHelperEnv(emptyEnv, { packaged: false, resourcesPath: RESOURCES, execPath: EXEC, exists: () => true }),
      null,
    );
    assert.deepEqual(emptyEnv, {});
  });
});
