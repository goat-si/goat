// P3-S: the preload hands a relayed agent-tab request to the renderer only before its deadline (preload.cts onAgentTab).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { it } from "node:test";
import { runInNewContext } from "node:vm";
import { preloadRequire } from "./testing/preloadRequire.ts";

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
    require: preloadRequire(() => ({ ipcRenderer, contextBridge: { exposeInMainWorld: (name: string, value: unknown) => { exposed[name] = value; } }, webUtils: {} })),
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

// Browser 4.1 (#4842): screen.openTab({ url, incognito | profileId }) relays the profile on the open request; the
// renderer needs it to open the guest in that profile, or the port waits for a partition that never comes.
it("forwards an open request's profileId and drops a malformed one", () => {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const exposed: Record<string, any> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build: { commit: "a", branch: "b", builtAt: null, dirty: false } }),
    send: () => undefined,
    invoke: () => Promise.resolve(),
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => listeners.set(name, fn),
    removeListener: () => undefined,
  };
  const source = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: preloadRequire(() => ({ ipcRenderer, contextBridge: { exposeInMainWorld: (name: string, value: unknown) => { exposed[name] = value; } }, webUtils: {} })),
    process,
    Date,
  });
  const received: unknown[] = [];
  exposed.goat2Desktop.preview.onAgentTab((request: unknown) => received.push(request));
  const channel = [...listeners.keys()].find((name) => name.includes("agent-tab"))!;
  const open = (tabId: string, extra: Record<string, unknown>) =>
    listeners.get(channel)!({}, { action: "open", threadKey: "env:t", tabId, url: "about:blank", ...extra });
  open("incognito", { profileId: "incognito" });
  open("named", { profileId: "work_1" });
  open("plain", {});
  open("not-a-string", { profileId: 7 });
  open("bad-chars", { profileId: "../default" });
  open("too-long", { profileId: "x".repeat(65) });
  listeners.get(channel)!({}, { action: "close", threadKey: "env:t", tabId: "closed", profileId: "incognito" });
  // Plain objects from the vm context compare by shape after a JSON round trip.
  assert.deepEqual(JSON.parse(JSON.stringify(received)), [
    { action: "open", threadKey: "env:t", tabId: "incognito", url: "about:blank", profileId: "incognito" },
    { action: "open", threadKey: "env:t", tabId: "named", url: "about:blank", profileId: "work_1" },
    { action: "open", threadKey: "env:t", tabId: "plain", url: "about:blank" },
    { action: "close", threadKey: "env:t", tabId: "closed" },
  ]);
});
