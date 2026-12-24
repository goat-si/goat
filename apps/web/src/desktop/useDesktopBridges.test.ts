// @vitest-environment jsdom
import { installRightPanelHost } from "../rightPanel/panelHost.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DesktopSnapShotEvent, DesktopSnapShotState } from "../env.d.ts";
import { getSnapShotUiState, resetSnapShotStoreForTest } from "./snapShot.ts";
import type { ThreadCard } from "../host/wire.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { forgetLinkedThreadKey, isLinkedThreadKey } from "../threads/linkedThreadKeys.ts";
import {
  ACTIVE_LOCAL_RUNS_POWER_KEY,
  acquirePowerSaveHold,
  getDesktopPathForFile,
  hasActiveLocalRunningThread,
  pickDesktopFolder,
  pickDesktopFolders,
  registerOpenFileInThreadHandler,
  resetDesktopBridgesForTest,
  resolveOpenFileTarget,
  sanitizeDeepLinkThreadId,
  startDesktopFileDrag,
  useDesktopBridges,
  useLocalKeepAwakeSetting,
  type DesktopThreadDeepLink,
  type Goat2DesktopBridge,
  type UseDesktopBridgesOptions,
} from "./useDesktopBridges.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function makeCard(overrides: Partial<ThreadCard> & { id: string }): ThreadCard {
  return {
    kind: "user",
    title: "Test thread",
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId: "codex",
      modelSelection: { instanceId: "codex", model: "gpt-5" },
      runtimeMode: "full-access",
      cwd: "/repo/app",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { running: 0, waiting: 0, total: 0 },
    followUpMode: "queue",
    archivedAt: null,
    updatedAt: "2026-11-30T00:00:00Z",
    epoch: 1,
    appliedSeq: 1,
    cardSeq: 1,
    ...overrides,
  } as ThreadCard;
}

let unmount: (() => void) | null = null;

afterEach(() => {
  unmount?.();
  unmount = null;
  resetDesktopBridgesForTest();
  delete (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop;
  document.body.innerHTML = "";
});

function mountHook(props: UseDesktopBridgesOptions) {
  function Harness(current: UseDesktopBridgesOptions) {
    useDesktopBridges(current);
    return null;
  }
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(createElement(Harness, props)));
  unmount = () => {
    act(() => root.unmount());
    host.remove();
  };
  return {
    rerender(next: UseDesktopBridgesOptions) {
      act(() => root.render(createElement(Harness, next)));
    },
    unmount() {
      unmount?.();
      unmount = null;
    },
  };
}

describe("useDesktopBridges", () => {
  it("subscribes to onDeepLink and navigates to threads or bots", () => {
    let deepLinkListener: ((event: DesktopThreadDeepLink) => void) | null = null;
    const unsubscribe = vi.fn();
    const revealWindow = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
      onDeepLink: (listener) => {
        deepLinkListener = listener;
        return unsubscribe;
      },
      revealWindow,
    };

    const setUi = vi.fn();
    const mounted = mountHook({
      cards: {
        "t-bot": makeCard({ id: "t-bot", kind: "bot", botId: "bot-main" }),
        "t-worker": makeCard({ id: "t-worker", kind: "worker", parent: { threadId: "t-bot" } as ThreadCard["parent"] }),
      },
      readBots: () => ({ "bot-main": { botId: "bot-main", name: "Main", sessionThreadId: "t-bot" } as never }),
      rows: [{ botId: "bot-main", threadId: "t-bot" }],
      activeThreadId: null,
      setUi,
      ready: true,
      keepAwakeWhileAgentsWork: true,
    });

    expect(deepLinkListener).not.toBeNull();
    act(() => {
      deepLinkListener!({ kind: "thread", threadId: "t-user-1", url: "goat-thread://v1/t-user-1" });
    });
    expect(setUi).toHaveBeenCalledWith({ mode: "threads", threadId: "t-user-1" });
    expect(revealWindow).toHaveBeenCalledTimes(1);

    act(() => {
      deepLinkListener!({ kind: "thread", threadId: "t-bot", url: "goat-thread://v1/t-bot" });
    });
    expect(setUi).toHaveBeenCalledWith({ mode: "bots", botId: "bot-main", panelThreadId: null });
    expect(revealWindow).toHaveBeenCalledTimes(2);

    act(() => {
      deepLinkListener!({ kind: "thread", threadId: "t-worker", url: "goat-thread://v1/t-worker" });
    });
    expect(setUi).toHaveBeenCalledWith({ mode: "bots", botId: "bot-main", panelThreadId: "t-worker", panelOpen: true });
    expect(revealWindow).toHaveBeenCalledTimes(3);

    mounted.unmount();
    expect(unsubscribe).toHaveBeenCalledTimes(1);
  });

  it("opens a tab a popout handed over in its thread's panel, and still marks an unknown thread", () => {
    let deepLinkListener: ((event: DesktopThreadDeepLink) => void) | null = null;
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = { onDeepLink: (listener) => { deepLinkListener = listener; return () => {}; } };
    const openThread = vi.fn();
    const uninstall = installRightPanelHost({ panelRef: () => null, reveal: () => {}, view: () => ({ key: "", panel: true }), openThread });
    const setUi = vi.fn();
    const mounted = mountHook({ cards: { "t-known": makeCard({ id: "t-known" }) }, rows: [], activeThreadId: null, setUi, ready: true, keepAwakeWhileAgentsWork: true });
    const tab = JSON.stringify({ id: "file:/etc/hosts", kind: "file", relativePath: "/etc/hosts", revealLine: 3, revealRequestId: 1 });
    act(() => {
      deepLinkListener!({ kind: "thread", threadId: "t-known", url: "goat-thread://v1/t-known", panelTab: tab });
      deepLinkListener!({ kind: "thread", threadId: "t-gone", url: "goat-thread://v1/t-gone", panelTab: "not a tab" });
    });
    expect(openThread.mock.calls.map(([ref]) => ref.threadId)).toEqual(["t-known", "t-gone"]);
    expect(setUi).not.toHaveBeenCalled();
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-known")).activeSurfaceId).toBe("file:/etc/hosts");
    expect([isLinkedThreadKey("t-known"), isLinkedThreadKey("t-gone")]).toEqual([false, true]);
    forgetLinkedThreadKey("t-gone");
    uninstall();
    mounted.unmount();
  });

  // #5910: a link to an id this app holds no card for is recorded, so thread mode shows not-found for it instead of the
  // new-thread composer; a link to a thread it holds is not.
  it("records deep-linked thread ids that have no card", () => {
    let deepLinkListener: ((event: DesktopThreadDeepLink) => void) | null = null;
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
      onDeepLink: (listener) => {
        deepLinkListener = listener;
        return () => {};
      },
    };
    const setUi = vi.fn();
    const mounted = mountHook({
      cards: { "t-known": makeCard({ id: "t-known" }) },
      rows: [],
      activeThreadId: null,
      setUi,
      ready: true,
      keepAwakeWhileAgentsWork: true,
    });
    act(() => {
      deepLinkListener!({ kind: "thread", threadId: "thr_00000000000000000000000000000000", url: "goat2://threads/env/thr_00000000000000000000000000000000" });
      deepLinkListener!({ kind: "thread", threadId: "t-known", url: "goat2://threads/env/t-known" });
    });
    expect(setUi).toHaveBeenCalledWith({ mode: "threads", threadId: "thr_00000000000000000000000000000000" });
    expect(isLinkedThreadKey("thr_00000000000000000000000000000000")).toBe(true);
    expect(isLinkedThreadKey("t-known")).toBe(false);
    forgetLinkedThreadKey("thr_00000000000000000000000000000000");
    mounted.unmount();
  });

  // #5665: a remote thread's link carries its machine as its own field; the renderer builds the cards key, so two ids at
  // the 256-character bound still open (a key built in main would be over the bound).
  it("opens another machine's thread from a link whose machine travels as its own field", () => {
    let deepLinkListener: ((event: DesktopThreadDeepLink) => void) | null = null;
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = { onDeepLink: (listener) => { deepLinkListener = listener; return () => {}; } };
    const setUi = vi.fn();
    mountHook({ cards: {}, rows: [], activeThreadId: null, setUi, ready: true, keepAwakeWhileAgentsWork: null });
    const threadId = "t".repeat(256);
    const nodeId = "n".repeat(256);
    act(() => deepLinkListener!({ kind: "thread", threadId, machineId: nodeId, url: "goat2-nightly://threads/x" }));
    expect(setUi).toHaveBeenLastCalledWith({ mode: "threads", threadId: threadKey(threadId, { nodeId }) });
    act(() => deepLinkListener!({ kind: "thread", threadId: "thr_1", machineId: "a/b", url: "goat2-nightly://threads/x" }));
    act(() => deepLinkListener!({ kind: "thread", threadId: "thr_1", machineId: "", url: "goat2-nightly://threads/x" }));
    expect(setUi).toHaveBeenCalledTimes(1);
    // A channel link's id is already decoded: a literal percent is part of the id, never decoded a second time.
    act(() => deepLinkListener!({ kind: "thread", threadId: "x%2Fy", url: "goat2-nightly://threads/x%252Fy" }));
    act(() => deepLinkListener!({ kind: "thread", threadId: "100%done", url: "goat2-nightly://threads/100%25done" }));
    expect(setUi.mock.calls.slice(1)).toEqual([[{ mode: "threads", threadId: "x%2Fy" }], [{ mode: "threads", threadId: "100%done" }]]);
    // A goat-thread link keeps its id as written and its encoded-traversal check.
    act(() => deepLinkListener!({ kind: "thread", threadId: "a%2Fb", url: "goat-thread://v1/a%2Fb" }));
    expect(setUi).toHaveBeenCalledTimes(3);
  });

  // #5665: a page opened at /threads/<id> (a thread link copied in a browser, or the desktop's app-route form) opens that
  // thread once the cards are in, and the address goes back to the app root.
  it("opens the thread a /threads/<id> start address names, also without the desktop app", () => {
    window.history.replaceState(null, "", "/threads/t-user-9?machine=node-b&fake=1#top");
    const setUi = vi.fn();
    const props: UseDesktopBridgesOptions = { cards: {}, rows: [], activeThreadId: null, setUi, ready: false, keepAwakeWhileAgentsWork: null };
    const mounted = mountHook(props);
    expect(window.location.pathname + window.location.search + window.location.hash).toBe("/?fake=1#top");
    expect(setUi).not.toHaveBeenCalled();
    mounted.rerender({ ...props, ready: true });
    expect(setUi).toHaveBeenCalledTimes(1);
    expect(setUi).toHaveBeenCalledWith({ mode: "threads", threadId: threadKey("t-user-9", { nodeId: "node-b" }) });
    window.history.replaceState(null, "", "/");
  });

  // #5621: goat2-nightly://settings reaches the page as a settings link and opens Settings at the page it names, at once
  // even before the host's cards caught up (Settings needs none); behind an earlier queued link it keeps the order.
  it("opens Settings at the page a settings deep link names, also before the host caught up", () => {
    let deepLinkListener: ((event: unknown) => void) | null = null;
    const revealWindow = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
      onDeepLink: (listener) => {
        deepLinkListener = listener as (event: unknown) => void;
        return () => {};
      },
      revealWindow,
    };
    const setUi = vi.fn();
    const base = { cards: {}, rows: [], activeThreadId: null, setUi, keepAwakeWhileAgentsWork: true };
    const mounted = mountHook({ ...base, ready: false });
    act(() => deepLinkListener!({ kind: "settings", path: "/settings/computer-use", url: "goat2-nightly://settings/computer-use" }));
    expect(setUi).toHaveBeenCalledWith({ mode: "settings", settingsPath: "/settings/computer-use", settingsSearch: {} });
    expect(revealWindow).toHaveBeenCalledTimes(1);
    // A thread link queued first (a cold start): the settings link waits behind it, then both open in arrival order.
    act(() => deepLinkListener!({ kind: "thread", threadId: "t-earlier", url: "goat-thread://v1/t-earlier" }));
    act(() => deepLinkListener!({ kind: "settings", path: "/settings/providers", url: "goat2-nightly://settings/providers" }));
    expect(setUi).toHaveBeenCalledTimes(1);
    mounted.rerender({ ...base, ready: true });
    expect(setUi.mock.calls.slice(1).map(([patch]) => (patch as { mode: string }).mode)).toEqual(["threads", "settings"]);
    expect(setUi).toHaveBeenLastCalledWith({ mode: "settings", settingsPath: "/settings/providers", settingsSearch: {} });

    // Settings home, and nothing for a path outside Settings.
    act(() => deepLinkListener!({ kind: "settings", path: "/settings", url: "goat2-nightly://settings" }));
    expect(setUi).toHaveBeenLastCalledWith({ mode: "settings", settingsPath: "/settings", settingsSearch: {} });
    setUi.mockClear();
    act(() => deepLinkListener!({ kind: "settings", path: "/inbox", url: "goat2-nightly://settings" }));
    act(() => deepLinkListener!({ kind: "settings", path: "/settings/../inbox", url: "goat2-nightly://settings" }));
    expect(setUi).not.toHaveBeenCalled();
  });

  it("subscribes to onOpenFile and opens matched workspace files in the right-panel Files viewer", () => {
    let openFileListener: ((filePath: string) => void) | null = null;
    const revealWindow = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
      onOpenFile: (listener) => {
        openFileListener = listener;
        return () => {};
      },
      revealWindow,
    };

    const openedFiles: Array<{ threadId: string; relativePath: string | null }> = [];
    registerOpenFileInThreadHandler((req) => openedFiles.push(req));

    const setUi = vi.fn();
    const cards = {
      "t-root": makeCard({
        id: "t-root",
        engine: { ...makeCard({ id: "t-root" }).engine, cwd: "/repo" },
      }),
      "t-nested": makeCard({
        id: "t-nested",
        engine: { ...makeCard({ id: "t-nested" }).engine, cwd: "/repo/apps/web" },
      }),
    };

    let liveCards: Record<string, ThreadCard> = {};
    mountHook({
      readCards: () => liveCards,
      hasRunningLocal: false,
      rows: [],
      activeThreadId: "t-root",
      setUi,
      ready: true,
      keepAwakeWhileAgentsWork: true,
    });
    // The map changed after the component mounted. Opening a file reads the latest workspaces.
    liveCards = cards;

    // Active thread matches /repo/README.md
    act(() => openFileListener!("/repo/README.md"));
    expect(setUi).toHaveBeenCalledWith({ mode: "threads", threadId: "t-root" });
    expect(openedFiles.at(-1)).toEqual({ threadId: "t-root", relativePath: "README.md" });

    // Non-active deepest match when activeThreadId is outside the path
    setUi.mockClear();
    const target = resolveOpenFileTarget("/repo/apps/web/src/App.tsx", cards, null);
    expect(target).toEqual({
      threadId: "t-nested",
      cwd: "/repo/apps/web",
      relativePath: "src/App.tsx",
    });

    // Exact workspace directory match opens Files tree with null relativePath
    const dirTarget = resolveOpenFileTarget("/repo/apps/web/", cards, null);
    expect(dirTarget?.relativePath).toBeNull();

    // P1-4: reject .. traversal, relative/tilde paths, bot threads, and never stuff unmatched absolute path into Files panel
    const cardsWithBotAndRoot = {
      ...cards,
      "t-bot": makeCard({
        id: "t-bot",
        kind: "bot",
        botId: "bot-main",
        engine: { ...makeCard({ id: "t-bot" }).engine, cwd: "/bot-ws" },
      }),
      "t-slash": makeCard({
        id: "t-slash",
        engine: { ...makeCard({ id: "t-slash" }).engine, cwd: "/" },
      }),
    };
    expect(resolveOpenFileTarget("/repo/../etc/passwd", cards, "t-root")).toBeNull();
    expect(resolveOpenFileTarget("relative/file.ts", cards, "t-root")).toBeNull();
    expect(resolveOpenFileTarget("~/secret.txt", cards, "t-root")).toBeNull();
    // Bot threads are skipped (V1FilesSurface is not mounted in Bot home)
    expect(resolveOpenFileTarget("/bot-ws/notes.md", { "t-bot": cardsWithBotAndRoot["t-bot"] }, null)).toBeNull();
    // Root "/" cwd produces clean relative path without "//"
    expect(resolveOpenFileTarget("/etc/hosts", { "t-slash": cardsWithBotAndRoot["t-slash"] }, null)).toEqual({
      threadId: "t-slash",
      cwd: "/",
      relativePath: "etc/hosts",
    });
    expect(resolveOpenFileTarget("/", { "t-slash": cardsWithBotAndRoot["t-slash"] }, null)).toEqual({
      threadId: "t-slash",
      cwd: "/",
      relativePath: null,
    });

    // Unmatched out-of-workspace file must NOT pass raw absolute path into openFileInThreadPanel
    const beforeCount = openedFiles.length;
    setUi.mockClear();
    act(() => openFileListener!("/outside/secret.txt"));
    expect(openedFiles.length).toBe(beforeCount);
    expect(setUi).not.toHaveBeenCalled();
  });

  it("validates deep-link threadId segments and ignores unsafe payloads", () => {
    expect(sanitizeDeepLinkThreadId("t-valid_123")).toBe("t-valid_123");
    expect(sanitizeDeepLinkThreadId("")).toBeNull();
    expect(sanitizeDeepLinkThreadId("  ")).toBeNull();
    expect(sanitizeDeepLinkThreadId("..")).toBeNull();
    expect(sanitizeDeepLinkThreadId("a/b")).toBeNull();
    expect(sanitizeDeepLinkThreadId("a\\b")).toBeNull();
    expect(sanitizeDeepLinkThreadId("t1?foo=bar")).toBeNull();
    expect(sanitizeDeepLinkThreadId("%2e%2e")).toBeNull();
    expect(sanitizeDeepLinkThreadId("t1\u0000bad")).toBeNull();
  });

  it("restores lower power-save mode on mixed-mode release and survives synchronous throws", () => {
    const calls: Array<[string, string | null]> = [];
    const bridge: Goat2DesktopBridge = {
      setPowerSaveBlock: (key, mode) => {
        calls.push([key, mode]);
        return Promise.resolve();
      },
    };
    const relSuspension = acquirePowerSaveHold("mix", "prevent-app-suspension", bridge);
    const relDisplay = acquirePowerSaveHold("mix", "prevent-display-sleep", bridge);
    expect(calls).toEqual([
      ["mix", "prevent-app-suspension"],
      ["mix", "prevent-display-sleep"],
    ]);
    relDisplay();
    expect(calls.at(-1)).toEqual(["mix", "prevent-app-suspension"]);
    relSuspension();
    expect(calls.at(-1)).toEqual(["mix", null]);

    const throwingBridge: Goat2DesktopBridge = {
      setPowerSaveBlock: () => {
        throw new Error("sync boom");
      },
    };
    const relThrow = acquirePowerSaveHold("err", "prevent-app-suspension", throwingBridge);
    expect(() => relThrow()).not.toThrow();
  });

  it("holds setPowerSaveBlock while any local non-fenced thread is running and releases when idle or unmounted", () => {
    const setPowerSaveBlock = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = { setPowerSaveBlock };

    const idleCards = { t1: makeCard({ id: "t1", status: "idle" }) };
    const runningLocal = { t1: makeCard({ id: "t1", status: "running" }) };
    const runningRemote = {
      t1: makeCard({
        id: "t1",
        status: "running",
        machine: { nodeId: "peer-1", name: "Mac Studio" },
      }),
    };
    const runningFenced = {
      t1: makeCard({
        id: "t1",
        status: "running",
        fenced: { reason: "disk_full", message: "fenced" } as unknown as NonNullable<ThreadCard["fenced"]>,
      }),
    };

    expect(hasActiveLocalRunningThread(idleCards)).toBe(false);
    expect(hasActiveLocalRunningThread(runningRemote)).toBe(false);
    expect(hasActiveLocalRunningThread(runningFenced)).toBe(false);
    expect(hasActiveLocalRunningThread(runningLocal)).toBe(true);

    const setUi = vi.fn();
    const mounted = mountHook({ cards: idleCards, rows: [], activeThreadId: null, setUi, ready: true, keepAwakeWhileAgentsWork: true });
    expect(setPowerSaveBlock).not.toHaveBeenCalled();

    mounted.rerender({ cards: runningLocal, rows: [], activeThreadId: null, setUi, ready: true, keepAwakeWhileAgentsWork: true });
    expect(setPowerSaveBlock).toHaveBeenCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, "prevent-app-suspension");

    // Transition to idle releases hold
    mounted.rerender({ cards: idleCards, rows: [], activeThreadId: null, setUi, ready: true, keepAwakeWhileAgentsWork: true });
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, null);

    // Transition back to running, then unmount releases cleanly
    mounted.rerender({ cards: runningLocal, rows: [], activeThreadId: null, setUi, ready: true, keepAwakeWhileAgentsWork: true });
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, "prevent-app-suspension");
    mounted.unmount();
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, null);
  });

  it("ref-counts acquirePowerSaveHold cleanly and ignores duplicate release calls", () => {
    const setPowerSaveBlock = vi.fn().mockResolvedValue(undefined);
    const bridge: Goat2DesktopBridge = { setPowerSaveBlock };

    const releaseA = acquirePowerSaveHold("k1", "prevent-app-suspension", bridge);
    const releaseB = acquirePowerSaveHold("k1", "prevent-app-suspension", bridge);
    expect(setPowerSaveBlock).toHaveBeenCalledTimes(1);

    releaseA();
    releaseA(); // idempotent
    expect(setPowerSaveBlock).toHaveBeenCalledTimes(1);

    releaseB();
    expect(setPowerSaveBlock).toHaveBeenCalledTimes(2);
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith("k1", null);
  });

  it("forwards startDesktopFileDrag, pickDesktopFolder, and getDesktopPathForFile safely", async () => {
    const startFileDrag = vi.fn().mockResolvedValue(true);
    const pickFolder = vi.fn().mockResolvedValue("/Users/jun/repo");
    const getPathForFile = vi.fn().mockReturnValue("/Users/jun/repo/file.txt");
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
      startFileDrag,
      pickFolder,
      getPathForFile,
    };

    expect(await startDesktopFileDrag("/Users/jun/repo/file.txt")).toBe(true);
    expect(startFileDrag).toHaveBeenCalledWith("/Users/jun/repo/file.txt");

    expect(await pickDesktopFolder({ initialPath: "/Users/jun" })).toBe("/Users/jun/repo");
    expect(pickFolder).toHaveBeenCalledWith({ initialPath: "/Users/jun" });

    const file = new File(["hello"], "file.txt");
    expect(getDesktopPathForFile(file)).toBe("/Users/jun/repo/file.txt");

    delete (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop;
    expect(await startDesktopFileDrag("/Users/jun/repo/file.txt")).toBe(false);
    expect(await pickDesktopFolder()).toBeNull();
    expect(getDesktopPathForFile(file)).toBeNull();
  });

  it("keeps the whole native folder selection and falls back to older single-folder preloads", async () => {
    const options = { initialPath: "/repo" };
    const pickFolders = vi.fn().mockResolvedValueOnce(["/web", "/api"]).mockResolvedValueOnce([]);
    const desktop = window as { goat2Desktop?: Goat2DesktopBridge };
    desktop.goat2Desktop = { platform: "darwin", pickFolders };
    expect(await pickDesktopFolders(options)).toEqual(["/web", "/api"]);
    expect(pickFolders).toHaveBeenCalledWith(options);
    expect(await pickDesktopFolders()).toEqual([]);
    desktop.goat2Desktop = { platform: "darwin", pickFolder: async () => "/api" };
    expect(await pickDesktopFolders()).toEqual(["/api"]);
    delete window.goat2Desktop;
  });

  it("subscribes to onSnapShotEvent, hydrates getSnapShotState, and unsubscribes on unmount", async () => {
    resetSnapShotStoreForTest();
    let eventListener: ((event: DesktopSnapShotEvent) => void) | null = null;
    const unsubscribe = vi.fn();
    const initialState: DesktopSnapShotState = {
      supported: true,
      platform: "darwin",
      unsupportedReason: null,
      screenRecordingStatus: "granted",
      accessibilityGranted: true,
      shortcutRegistered: true,
      shortcutError: null,
      capturing: false,
      settings: {
        enabled: true,
        shortcut: "CommandOrControl+Shift+2",
        includeAccessibility: true,
        defaultMode: "interactive",
        playSound: true,
      },
    };
    const getSnapShotState = vi.fn().mockResolvedValue(initialState);
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
      platform: "darwin",
      getSnapShotState,
      onSnapShotEvent: (listener) => {
        eventListener = listener;
        return unsubscribe;
      },
    };

    const mounted = mountHook({ cards: {}, rows: [], activeThreadId: null, setUi: vi.fn(), ready: true, keepAwakeWhileAgentsWork: true });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getSnapShotState).toHaveBeenCalledTimes(1);
    expect(getSnapShotUiState().state?.shortcutRegistered).toBe(true);
    expect(eventListener).not.toBeNull();

    act(() => {
      eventListener?.({ type: "capturing", source: "shortcut", mode: "interactive" });
    });
    expect(getSnapShotUiState().status).toBe("capturing");

    mounted.unmount();
    expect(unsubscribe).toHaveBeenCalledTimes(1);
    resetSnapShotStoreForTest();
  });
  it("replays a cold-start open-file once the host's cards have caught up", () => {
    let openFileListener: ((filePath: string) => void) | null = null;
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
      onOpenFile: (listener) => {
        openFileListener = listener;
        return () => {};
      },
      revealWindow: vi.fn().mockResolvedValue(undefined),
    };
    const openedFiles: Array<{ threadId: string; relativePath: string | null }> = [];
    registerOpenFileInThreadHandler((req) => openedFiles.push(req));
    const setUi = vi.fn();
    let liveCards: Record<string, ThreadCard> = {};
    const base = { readCards: () => liveCards, hasRunningLocal: false, rows: [], activeThreadId: null, setUi, keepAwakeWhileAgentsWork: true };
    const mounted = mountHook({ ...base, ready: false });

    // The OS hands over the file before the host has sent any card.
    act(() => openFileListener!("/repo/app/README.md"));
    expect(setUi).not.toHaveBeenCalled();
    expect(openedFiles).toEqual([]);

    liveCards = { "t-app": makeCard({ id: "t-app" }) };
    mounted.rerender({ ...base, ready: true });
    expect(setUi).toHaveBeenCalledWith({ mode: "threads", threadId: "t-app" });
    expect(openedFiles).toEqual([{ threadId: "t-app", relativePath: "README.md" }]);

    // Once caught up, later files open right away and the replayed one is not opened again.
    act(() => openFileListener!("/repo/app/src/main.ts"));
    expect(openedFiles).toEqual([
      { threadId: "t-app", relativePath: "README.md" },
      { threadId: "t-app", relativePath: "src/main.ts" },
    ]);
  });

  it("routes a bot thread deep link that arrived before the bot rows loaded to Bot mode, in arrival order", () => {
    let deepLinkListener: ((event: DesktopThreadDeepLink) => void) | null = null;
    let openFileListener: ((filePath: string) => void) | null = null;
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
      onDeepLink: (listener) => {
        deepLinkListener = listener;
        return () => {};
      },
      onOpenFile: (listener) => {
        openFileListener = listener;
        return () => {};
      },
    };
    registerOpenFileInThreadHandler(() => {});
    const setUi = vi.fn();
    const cards = { "t-app": makeCard({ id: "t-app" }) };
    const mounted = mountHook({ cards: {}, rows: [], activeThreadId: null, setUi, ready: false, keepAwakeWhileAgentsWork: true });

    act(() => deepLinkListener!({ kind: "thread", threadId: "t-bot", url: "goat-thread://v1/t-bot" }));
    act(() => openFileListener!("/repo/app/README.md"));
    expect(setUi).not.toHaveBeenCalled();

    mounted.rerender({
      cards,
      rows: [{ botId: "bot-main", threadId: "t-bot" }],
      activeThreadId: null,
      setUi,
      ready: true,
      keepAwakeWhileAgentsWork: true,
    });
    expect(setUi.mock.calls).toEqual([
      [{ mode: "bots", botId: "bot-main", panelThreadId: null }],
      [{ mode: "threads", threadId: "t-app" }],
    ]);
  });

  it("keeps only the newest 32 events while waiting and drops the queue on unmount", () => {
    let deepLinkListener: ((event: DesktopThreadDeepLink) => void) | null = null;
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
      onDeepLink: (listener) => {
        deepLinkListener = listener;
        return () => {};
      },
    };
    const setUi = vi.fn();
    const mounted = mountHook({ cards: {}, rows: [], activeThreadId: null, setUi, ready: false, keepAwakeWhileAgentsWork: true });
    act(() => {
      for (let i = 0; i < 40; i++) deepLinkListener!({ kind: "thread", threadId: `t-${i}`, url: `goat-thread://v1/t-${i}` });
    });
    mounted.rerender({ cards: {}, rows: [], activeThreadId: null, setUi, ready: true, keepAwakeWhileAgentsWork: true });
    expect(setUi.mock.calls.map(([patch]) => patch.threadId)).toEqual(Array.from({ length: 32 }, (_, i) => `t-${i + 8}`));

    // A second mount that waits, then unmounts, never applies what it held.
    mounted.unmount();
    setUi.mockClear();
    const second = mountHook({ cards: {}, rows: [], activeThreadId: null, setUi, ready: false, keepAwakeWhileAgentsWork: true });
    act(() => deepLinkListener!({ kind: "thread", threadId: "t-late", url: "goat-thread://v1/t-late" }));
    second.unmount();
    expect(setUi).not.toHaveBeenCalled();
  });

  it("holds the power-save block only while the keep-awake setting is on", () => {
    const setPowerSaveBlock = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = { setPowerSaveBlock };
    const runningLocal = { t1: makeCard({ id: "t1", status: "running" }) };
    const setUi = vi.fn();
    const base = { cards: runningLocal, rows: [], activeThreadId: null, setUi, ready: true };

    // Off, and still unknown while the settings load: never held.
    const mounted = mountHook({ ...base, keepAwakeWhileAgentsWork: false });
    mounted.rerender({ ...base, keepAwakeWhileAgentsWork: null });
    expect(setPowerSaveBlock).not.toHaveBeenCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, "prevent-app-suspension");

    mounted.rerender({ ...base, keepAwakeWhileAgentsWork: true });
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, "prevent-app-suspension");

    mounted.rerender({ ...base, keepAwakeWhileAgentsWork: false });
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, null);
    expect(setPowerSaveBlock).toHaveBeenCalledTimes(2);
  });

  it("reads keepAwakeWhileAgentsWork from the host settings feed, unknown until the first settings frame", () => {
    type Settings = { readonly keepAwakeWhileAgentsWork: boolean } | null;
    const watchers = new Set<(settings: Settings) => void>();
    const source = {
      watchSettings: (cb: (settings: Settings) => void) => {
        watchers.add(cb);
        return () => watchers.delete(cb);
      },
    };
    const emit = (settings: Settings) => act(() => { for (const cb of [...watchers]) cb(settings); });
    const seen: Array<boolean | null> = [];
    function Probe({ enabled }: { enabled: boolean }) {
      seen.push(useLocalKeepAwakeSetting(source, enabled));
      return null;
    }
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => root.render(createElement(Probe, { enabled: false })));
    expect(watchers.size).toBe(0);
    expect(seen.at(-1)).toBeNull();

    act(() => root.render(createElement(Probe, { enabled: true })));
    expect(watchers.size).toBe(1);
    expect(seen.at(-1)).toBeNull();
    emit({ keepAwakeWhileAgentsWork: false });
    expect(seen.at(-1)).toBe(false);
    emit({ keepAwakeWhileAgentsWork: true });
    expect(seen.at(-1)).toBe(true);
    // The host refused the feed: unknown again, so nothing is held.
    emit(null);
    expect(seen.at(-1)).toBeNull();

    act(() => root.unmount());
    host.remove();
    expect(watchers.size).toBe(0);
  });
});

it("matches drive paths without folding the opened filename or POSIX workspaces", () => {
  const cwd = "C:\\Users\\Work";
  const card = makeCard({ id: "local" });
  const cards = { local: { ...card, engine: { ...card.engine, cwd } } };
  expect(resolveOpenFileTarget("c:/users/WORK\\Logs/Mixed.TXT", cards, null)).toEqual({
    threadId: "local", cwd, relativePath: "Logs/Mixed.TXT",
  });
  expect(resolveOpenFileTarget("c:/USERS/work", cards, null)?.relativePath).toBeNull();
  for (const path of ["C:/users/worker/a", "C:/users/work/../a", "D:/users/work/a"]) {
    expect(resolveOpenFileTarget(path, cards, null)).toBeNull();
  }
  expect(resolveOpenFileTarget("/Repo/app/a", { local: card }, null)).toBeNull();
});
