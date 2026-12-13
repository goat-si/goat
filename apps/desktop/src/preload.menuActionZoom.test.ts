// Verifies preload.cts exposes onMenuAction (subscribing to desktop:menu-action) and getWindowZoomFactor
// (reading webFrame.getZoomFactor()) on window.goat2Desktop for trusted pages only.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { it } from "node:test";
import { runInNewContext } from "node:vm";
import { MENU_ACTION_CHANNEL } from "./preview/channels.ts";
import { preloadRequire } from "./testing/preloadRequire.ts";

function loadPreload(options: {
  readonly build: { commit: string; branch: string; builtAt: string | null; dirty: boolean } | null;
  readonly zoomFactor?: () => number;
}) {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build: options.build }),
    send: () => undefined,
    invoke: () => Promise.resolve(),
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => {
      listeners.set(name, fn);
    },
    removeListener: (name: string, fn: unknown) => {
      if (listeners.get(name) === fn) listeners.delete(name);
    },
  };
  const webFrame = {
    getZoomFactor: options.zoomFactor ?? (() => 1),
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
      webFrame,
      webUtils: {},
    })),
    process,
    Date,
  });
  return {
    desktop: exposed["goat2Desktop"] as {
      readonly onMenuAction?: (listener: (action: string) => void) => () => void;
      readonly getWindowZoomFactor?: () => number;
    },
    listeners,
  };
}

it("exposes onMenuAction on MENU_ACTION_CHANNEL with string validation and clean unsubscribe", () => {
  const { desktop, listeners } = loadPreload({
    build: { commit: "abc", branch: "goat2", builtAt: null, dirty: false },
  });
  assert.equal(typeof desktop.onMenuAction, "function");

  const received: string[] = [];
  const off = desktop.onMenuAction!((action) => received.push(action));
  const emit = (payload: unknown) => listeners.get(MENU_ACTION_CHANNEL)?.({}, payload);

  emit("preview.focusUrl");
  emit("rightPanel.new");
  emit(42);
  emit(null);
  emit({ action: "ignored" });
  assert.deepEqual(received, ["preview.focusUrl", "rightPanel.new"]);

  off();
  emit("preview.zoomIn");
  assert.deepEqual(received, ["preview.focusUrl", "rightPanel.new"]);
  assert.equal(listeners.has(MENU_ACTION_CHANNEL), false);
});

it("exposes getWindowZoomFactor reading live webFrame.getZoomFactor()", () => {
  let zoom = 1.25;
  const { desktop } = loadPreload({
    build: { commit: "abc", branch: "goat2", builtAt: null, dirty: false },
    zoomFactor: () => zoom,
  });
  assert.equal(typeof desktop.getWindowZoomFactor, "function");
  assert.equal(desktop.getWindowZoomFactor!(), 1.25);
  zoom = 1.5;
  assert.equal(desktop.getWindowZoomFactor!(), 1.5);
});

it("withholds onMenuAction and getWindowZoomFactor from untrusted pages", () => {
  const { desktop } = loadPreload({ build: null });
  assert.equal(desktop.onMenuAction, undefined);
  assert.equal(desktop.getWindowZoomFactor, undefined);
});
