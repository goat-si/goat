// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { registerIdleReclaimer, type IdleReclaimPass } from "../lib/idleMemoryReclaim.ts";
import {
  hasRunningThread,
  idleReclaimSignals,
  idleReclaimViewOf,
  useDesktopIdleReclaimSignals,
  type IdleReclaimView,
} from "./desktopIdleReclaim.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ui = {
  mode: "threads" as const,
  botId: "main",
  threadId: "t1",
  panelOpen: true,
  panelThreadId: null,
  splitThreadId: null,
  nativeAgent: null,
};

afterEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

describe("desktop idle reclaim signals", () => {
  it("names a thread switch, a closed panel and the stream turning busy or idle", () => {
    const base = idleReclaimViewOf(ui, false);
    expect(idleReclaimSignals(null, base)).toEqual([]);
    expect(idleReclaimSignals(null, { ...base, busy: true })).toEqual(["stream-busy"]);
    expect(idleReclaimSignals(base, base)).toEqual([]);
    expect(idleReclaimSignals(base, idleReclaimViewOf({ ...ui, threadId: "t2" }, false))).toEqual(["thread-switch"]);
    expect(idleReclaimSignals(base, idleReclaimViewOf({ ...ui, mode: "settings" }, false))).toEqual(["thread-switch"]);
    expect(idleReclaimSignals(base, idleReclaimViewOf({ ...ui, panelOpen: false }, false))).toEqual(["panel-close"]);
    const withWorker = idleReclaimViewOf({ ...ui, mode: "bots", panelThreadId: "w1" }, false);
    expect(idleReclaimSignals(withWorker, idleReclaimViewOf({ ...ui, mode: "bots" }, false))).toEqual(["panel-close"]);
    const split = idleReclaimViewOf({ ...ui, splitThreadId: "s1" }, false);
    expect(idleReclaimSignals(split, base)).toEqual(["panel-close"]);
    expect(idleReclaimSignals(base, { ...base, busy: true })).toEqual(["stream-busy"]);
    expect(idleReclaimSignals({ ...base, busy: true }, base)).toEqual(["stream-idle"]);
    expect(idleReclaimSignals({ ...base, busy: true }, idleReclaimViewOf({ ...ui, threadId: "t3", panelOpen: false }, false))).toEqual([
      "thread-switch",
      "panel-close",
      "stream-idle",
    ]);
    // Opening a panel or a bot's other chat field changing in threads mode is no release.
    expect(idleReclaimSignals(idleReclaimViewOf({ ...ui, panelOpen: false }, false), base)).toEqual([]);
    expect(idleReclaimSignals(base, idleReclaimViewOf({ ...ui, botId: "other" }, false))).toEqual([]);
  });

  it("is busy while any thread runs", () => {
    expect(hasRunningThread({})).toBe(false);
    expect(hasRunningThread({ a: { status: "idle" }, b: { status: "running" } } as never)).toBe(true);
    expect(hasRunningThread({ a: { status: "idle" } } as never)).toBe(false);
  });

  it("sends committed changes through the desktop bridge and nothing without it", async () => {
    const sent: string[] = [];
    function Probe({ view }: { view: IdleReclaimView }) {
      useDesktopIdleReclaimSignals(view);
      return null;
    }
    const host = document.createElement("div");
    const root = createRoot(host);
    const render = async (view: IdleReclaimView) => {
      await act(async () => root.render(createElement(Probe, { view })));
    };
    await render(idleReclaimViewOf(ui, true));
    expect(sent).toEqual([]);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { platform: "darwin", noteRendererActivity: (kind: string) => sent.push(kind) };
    await render(idleReclaimViewOf({ ...ui, threadId: "t2" }, true));
    expect(sent).toEqual(["thread-switch"]);
    await render(idleReclaimViewOf({ ...ui, threadId: "t2" }, true));
    // An equal view sends nothing.
    expect(sent).toEqual(["thread-switch"]);
    await render(idleReclaimViewOf({ ...ui, threadId: "t2" }, false));
    expect(sent).toEqual(["thread-switch", "stream-idle"]);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { platform: "darwin", noteRendererActivity: () => { throw new Error("gone"); } };
    await render(idleReclaimViewOf({ ...ui, threadId: "t3" }, false));
    await act(async () => root.unmount());
  });

  it("starts the page's own reclaim pass on the same signals without the desktop bridge (P14-6)", async () => {
    const passes: Array<Pick<IdleReclaimPass, "reason" | "busy">> = [];
    const unregister = registerIdleReclaimer(({ reason, busy }) => passes.push({ reason, busy }));
    function Probe({ view }: { view: IdleReclaimView }) {
      useDesktopIdleReclaimSignals(view);
      return null;
    }
    const root = createRoot(document.createElement("div"));
    const render = async (view: IdleReclaimView) => {
      await act(async () => root.render(createElement(Probe, { view })));
    };
    try {
      await render(idleReclaimViewOf(ui, true));
      expect(passes).toEqual([]);
      await render(idleReclaimViewOf({ ...ui, threadId: "t2" }, true));
      expect(passes).toEqual([{ reason: "thread-switch", busy: true }]);
      await render(idleReclaimViewOf({ ...ui, threadId: "t2", panelOpen: false }, false));
      // jsdom has no requestIdleCallback, so each candidate runs its own pass at once.
      expect(passes.slice(1)).toEqual([{ reason: "panel-close", busy: false }, { reason: "stream-idle", busy: false }]);
    } finally {
      unregister();
      await act(async () => root.unmount());
    }
  });
});
