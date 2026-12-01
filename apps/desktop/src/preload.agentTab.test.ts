// P3-S: the preload hands a relayed agent-tab request to the renderer only before its deadline (preload.cts onAgentTab).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { it } from "node:test";
import { runInNewContext } from "node:vm";

it("drops an agent-tab request delivered past its deadline or under a stepped-back clock", () => {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const exposed: Record<string, any> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build: { commit: "a", branch: "b", builtAt: null, dirty: false } }),
    send: () => undefined,
    invoke: () => Promise.resolve(),
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => listeners.set(name, fn),
    removeListener: () => undefined,
  };
  let wall = 1_000_000;
  // A Date whose now() is the test's wall clock (the preload reads only Date.now()).
  class FakeDate extends Date {
    static override now(): number {
      return wall;
    }
  }
  const source = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: () => ({ ipcRenderer, contextBridge: { exposeInMainWorld: (name: string, value: unknown) => { exposed[name] = value; } }, webUtils: {} }),
    process,
    Date: FakeDate,
  });
  const received: string[] = [];
  exposed.goat2Desktop.preview.onAgentTab((request: { action: string; tabId: string }) => received.push(`${request.action} ${request.tabId}`));
  const channel = [...listeners.keys()].find((name) => name.includes("agent-tab"))!;
  const deliver = (request: Record<string, unknown>) => listeners.get(channel)!({}, request);
  const open = (tabId: string, extra: Record<string, unknown>) => deliver({ action: "open", threadKey: "env:t", tabId, url: "http://x.test", ...extra });
  open("plain", {});
  open("in-time", { expiresInMs: 1_000, deadlineAtMs: wall + 1_000 });
  open("late", { expiresInMs: 1_000, deadlineAtMs: wall - 1 });
  // The wall clock stepped back 10 s after main stamped it: more time left than main gave, so it is dropped.
  open("stepped-back", { expiresInMs: 1_000, deadlineAtMs: wall + 11_000 });
  open("half-stamped", { expiresInMs: 1_000 });
  deliver({ action: "close", threadKey: "env:t", tabId: "close-late", expiresInMs: 500, deadlineAtMs: wall });
  wall += 2_000;
  deliver({ action: "close", threadKey: "env:t", tabId: "close-after-stall", expiresInMs: 1_000, deadlineAtMs: wall - 1_500 });
  assert.deepEqual(received, ["open plain", "open in-time"]);
});
