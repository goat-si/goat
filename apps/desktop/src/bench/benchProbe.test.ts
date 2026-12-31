import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { preloadRequire } from "../testing/preloadRequire.ts";

// Part 14 P14-0: the preload's bench probe (bench/benchProbe.ts). The preload loads and installs it only when main's
// host-info answer says bench: true for a trusted page; otherwise the page gets no listener, observer or channel.
const source = stripTypeScriptTypes(readFileSync(new URL("../preload.cts", import.meta.url), "utf8"), { mode: "strip" });

function loadPreload(options: { trusted: boolean; bench: boolean }) {
  const required: string[] = [];
  const installs: unknown[][] = [];
  const listeners = new Map<string, unknown>();
  const ipcRenderer = {
    sendSync: () => ({
      wsUrl: "ws://127.0.0.1:1/ws", token: "t",
      build: options.trusted ? { commit: "a", branch: "b", builtAt: null, dirty: false } : null,
      ...(options.bench ? { bench: true } : {}),
    }),
    send: () => undefined,
    invoke: async () => undefined,
    on: (name: string, fn: unknown) => void listeners.set(name, fn),
    removeListener: () => undefined,
  };
  const electron = { ipcRenderer, contextBridge: { exposeInMainWorld: () => undefined }, webFrame: {}, webUtils: {} };
  const loadBundled = preloadRequire(() => electron);
  runInNewContext(source, {
    require: (id: string) => {
      required.push(id);
      if (id.includes("benchProbe")) return { installPreloadBenchProbe: (...args: unknown[]) => void installs.push(args) };
      return loadBundled(id);
    },
    process: { platform: "darwin" },
    Date,
  });
  return { required, installs, listeners };
}

describe("preload: bench probe gate", () => {
  it("loads nothing for bench mode on a normal launch", () => {
    const page = loadPreload({ trusted: true, bench: false });
    assert.equal(page.required.includes("./bench/benchProbe.ts"), false);
    assert.deepEqual(page.installs, []);
    assert.equal(page.listeners.has(IPC_CHANNELS.BENCH_COMMAND), false);
  });

  it("installs the probe for a trusted page in bench mode, never for an untrusted one", () => {
    const page = loadPreload({ trusted: true, bench: true });
    assert.equal(page.installs.length, 1);
    const [, hostStatus] = page.installs[0] as [unknown, () => string];
    assert.equal(hostStatus(), "ready", "the probe reads the preload's own host endpoint");
    const untrusted = loadPreload({ trusted: false, bench: true });
    assert.deepEqual(untrusted.installs, []);
    assert.deepEqual(untrusted.required, ["electron", "./preview/channels.ts"]);
  });
});
