import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { preloadRequire } from "./testing/preloadRequire.ts";

type DeepLinkListener = (event: unknown) => void;

/** The preload in its own context with a fake ipcRenderer: what main sends on a channel, and what the page hears. */
function loadPreload() {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const sent: string[] = [];
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build: { commit: "c", branch: "b", builtAt: "t", dirty: false } }),
    send: (channel: string) => {
      sent.push(channel);
    },
    invoke: () => Promise.resolve(undefined),
    on: (channel: string, listener: (event: unknown, payload: unknown) => void) => {
      listeners.set(channel, listener);
    },
    removeListener: (channel: string) => {
      listeners.delete(channel);
    },
  };
  const source = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: { exposeInMainWorld: (name: string, value: unknown) => (exposed[name] = value) },
      webUtils: {},
    })),
    process,
    Date,
  });
  const desktop = exposed["goat2Desktop"] as { readonly onDeepLink: (listener: DeepLinkListener) => () => void };
  return { desktop, listeners, sent };
}

describe("preload deep links", () => {
  // #5621: a settings link main queued for the page must reach it; the preload passed thread links only.
  it("hands the page thread and settings links, and nothing malformed", () => {
    const { desktop, listeners, sent } = loadPreload();
    const heard: unknown[] = [];
    desktop.onDeepLink((event) => heard.push(event));
    assert.ok(sent.includes("goat2:deep-link-ready"));
    const deliver = listeners.get("goat2:deep-link");
    assert.ok(deliver !== undefined);
    deliver({}, { kind: "thread", threadId: "t-1", url: "goat-thread://v1/t-1" });
    deliver({}, { kind: "settings", path: "/settings/providers", url: "goat2-nightly://settings/providers" });
    deliver({}, { kind: "settings", path: "/elsewhere", url: "goat2-nightly://settings" });
    deliver({}, { kind: "settings", path: 7, url: "goat2-nightly://settings" });
    deliver({}, { kind: "app", url: "goat2-nightly://app/" });
    assert.deepEqual(JSON.parse(JSON.stringify(heard)), [
      { kind: "thread", threadId: "t-1", url: "goat-thread://v1/t-1" },
      { kind: "settings", path: "/settings/providers", url: "goat2-nightly://settings/providers" },
    ]);
  });
});
