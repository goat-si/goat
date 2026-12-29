// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { registerIdleReclaimer, type IdleReclaimPass } from "../lib/idleMemoryReclaim.ts";
import {
  hasVisibleRunningThread,
  idleReclaimSignals,
  idleReclaimViewOf,
  useDesktopIdleReclaimSignals,
  visibleReclaimThreadIds,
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

  it("scopes visible busy state to currently open thread(s) so background/remote fleet runs never starve reclaim", () => {
    expect(hasVisibleRunningThread({}, ui)).toBe(false);
    const cards = {
      t1: { status: "idle" },
      "remote-node-2::t-bg-1": { status: "running" },
      "remote-node-3::t-bg-2": { status: "running" },
      split1: { status: "running" },
      panel1: { status: "running" },
      botThread1: { status: "running" },
    } as never;

    // Viewing idle local thread t1 while 2 remote machines are running -> NOT busy.
    expect(visibleReclaimThreadIds(ui)).toEqual(["t1"]);
    expect(hasVisibleRunningThread(cards, ui)).toBe(false);

    // Viewing settings or fleet while remote threads run -> NOT busy.
    expect(hasVisibleRunningThread(cards, { ...ui, mode: "fleet" as never, panelOpen: false })).toBe(false);

    // Viewing a split pane or panel thread that IS running -> busy.
    expect(hasVisibleRunningThread(cards, { ...ui, splitThreadId: "split1" })).toBe(true);
    expect(hasVisibleRunningThread(cards, { ...ui, panelOpen: true, panelThreadId: "panel1" })).toBe(true);
    // Closed panel with running panelThreadId -> NOT busy.
    expect(hasVisibleRunningThread(cards, { ...ui, panelOpen: false, panelThreadId: "panel1" })).toBe(false);

    // Bots mode checks only the active bot's thread (not unrelated background threads).
    expect(hasVisibleRunningThread(cards, { ...ui, mode: "bots", panelOpen: false }, "botThread1")).toBe(true);
    expect(hasVisibleRunningThread(cards, { ...ui, mode: "bots", panelOpen: false }, "t1")).toBe(false);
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
