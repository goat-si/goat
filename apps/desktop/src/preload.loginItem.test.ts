import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import type { DesktopLoginItemState } from "./settings/loginItemSettings.ts";
import { preloadRequire } from "./testing/preloadRequire.ts";

function runPreload(trusted: boolean) {
  const invoked: Array<{ readonly channel: string; readonly arg: unknown }> = [];
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: () =>
      trusted
        ? {
            wsUrl: "ws://127.0.0.1:3874",
            token: "tok",
            build: { commit: "abc", branch: "goat2", builtAt: null, dirty: false },
          }
        : { wsUrl: null, token: null, build: null },
    send: () => undefined,
    invoke: (channel: string, arg?: unknown) => {
      invoked.push({ channel, arg });
      return Promise.resolve({
        supported: true,
        enabled: arg === true,
        systemState: arg === true ? "enabled" : "disabled",
        unsupportedReason: null,
        ok: true,
        errorCode: null,
      } satisfies DesktopLoginItemState);
    },
    on: () => undefined,
    removeListener: () => undefined,
  };
  const source = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: {
        exposeInMainWorld: (name: string, value: unknown) => {
          exposed[name] = value;
        },
      },
      webFrame: { getZoomFactor: () => 1 },
      webUtils: {},
    })),
    process,
    Date,
  });
  return {
    desktop: exposed["goat2Desktop"] as {
      readonly getLoginItemState?: () => Promise<DesktopLoginItemState>;
      readonly setLoginItemEnabled?: (enabled: boolean) => Promise<DesktopLoginItemState>;
    },
    invoked,
  };
}

describe("preload login-item bridge", () => {
  it("exposes getLoginItemState and setLoginItemEnabled only on trusted desktop pages", async () => {
    const trusted = runPreload(true);
    assert.equal(typeof trusted.desktop.getLoginItemState, "function");
    assert.equal(typeof trusted.desktop.setLoginItemEnabled, "function");

    const state = await trusted.desktop.getLoginItemState!();
    assert.equal(state.supported, true);
    const updated = await trusted.desktop.setLoginItemEnabled!(true);
    assert.equal(updated.enabled, true);
    assert.deepEqual(trusted.invoked, [
      { channel: "goat2:login-item-get-state", arg: undefined },
      { channel: "goat2:login-item-set-enabled", arg: true },
    ]);

    const invalid = await trusted.desktop.setLoginItemEnabled!("yes" as unknown as boolean);
    assert.equal(invalid.ok, false);
    assert.equal(invalid.errorCode, "invalid_input");
    assert.equal(trusted.invoked.length, 2);
  });

  it("asks main for the Chromium sandbox status on trusted pages", async () => {
    const trusted = runPreload(true);
    await (trusted.desktop as { getChromiumSandboxStatus(): Promise<unknown> }).getChromiumSandboxStatus();
    assert.deepEqual(trusted.invoked, [{ channel: "goat2:chromium-sandbox-get-status", arg: undefined }]);
  });

  it("omits login-item bridge methods on untrusted pages", () => {
    const untrusted = runPreload(false);
    assert.equal("getChromiumSandboxStatus" in untrusted.desktop, false);
    assert.equal(untrusted.desktop.getLoginItemState, undefined);
    assert.equal(untrusted.desktop.setLoginItemEnabled, undefined);
  });
});
