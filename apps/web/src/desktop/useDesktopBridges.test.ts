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

const cardWithCwd = (id: string, cwd: string, extra: Partial<ThreadCard> = {}) =>
  makeCard({ id, ...extra, engine: { ...makeCard({ id }).engine, cwd } });

let unmount: (() => void) | null = null;

afterEach(() => {
  unmount?.();
  unmount = null;
  resetDesktopBridgesForTest();
  delete (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop;
  document.body.innerHTML = "";
});

function installBridge(overrides: Partial<Goat2DesktopBridge> = {}) {
  let deepLinkListener: ((event: unknown) => void) | null = null;
  let openFileListener: ((filePath: string) => void) | null = null;
  let snapShotListener: ((event: DesktopSnapShotEvent) => void) | null = null;
  const unsubDeepLink = vi.fn();
  const unsubOpenFile = vi.fn();
  const unsubSnapShot = vi.fn();
  const revealWindow = vi.fn().mockResolvedValue(undefined);
  const setPowerSaveBlock = vi.fn().mockResolvedValue(undefined);

  (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = {
    onDeepLink: (l) => { deepLinkListener = l as (event: unknown) => void; return unsubDeepLink; },
    onOpenFile: (l) => { openFileListener = l; return unsubOpenFile; },
    onSnapShotEvent: (l) => { snapShotListener = l; return unsubSnapShot; },
    revealWindow,
    setPowerSaveBlock,
    ...overrides,
  };

  return {
    revealWindow,
    setPowerSaveBlock,
    unsubDeepLink,
    unsubOpenFile,
    unsubSnapShot,
    hasDeepLinkListener: () => deepLinkListener !== null,
    hasSnapShotListener: () => snapShotListener !== null,
    emitDeepLink: (ev: DesktopThreadDeepLink | Record<string, unknown>) => act(() => { deepLinkListener!(ev); }),
    emitOpenFile: (filePath: string) => act(() => { openFileListener!(filePath); }),
    emitSnapShot: (ev: DesktopSnapShotEvent) => act(() => { snapShotListener?.(ev); }),
  };
}

type MountHookOverrides = Partial<Omit<UseDesktopBridgesOptions, "cards" | "readCards" | "hasRunningLocal">> & {
  readonly cards?: Readonly<Record<string, ThreadCard>>;
  readonly readCards?: () => Readonly<Record<string, ThreadCard>>;
  readonly hasRunningLocal?: boolean;
};

function mountHook(overrides: MountHookOverrides = {}) {
  const setUi = vi.fn<UseDesktopBridgesOptions["setUi"]>();
  const buildProps = (o: MountHookOverrides): UseDesktopBridgesOptions => {
    const base = {
      rows: o.rows ?? [],
      activeThreadId: o.activeThreadId ?? null,
      setUi: o.setUi ?? setUi,
      ready: o.ready ?? true,
      keepAwakeWhileAgentsWork: o.keepAwakeWhileAgentsWork !== undefined ? o.keepAwakeWhileAgentsWork : true,
      ...(o.readBots ? { readBots: o.readBots } : {}),
      ...(o.readPool ? { readPool: o.readPool } : {}),
    };
    if (o.readCards) return { ...base, readCards: o.readCards, hasRunningLocal: o.hasRunningLocal ?? false };
    return { ...base, cards: o.cards ?? {} };
  };
  let currentOverrides: MountHookOverrides = overrides;
  let currentProps: UseDesktopBridgesOptions = buildProps(currentOverrides);
  function Harness(current: UseDesktopBridgesOptions) {
    useDesktopBridges(current);
    return null;
  }
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(createElement(Harness, currentProps)));
  unmount = () => {
    act(() => root.unmount());
    host.remove();
  };
  return {
    setUi,
    rerender(next: MountHookOverrides) {
      currentOverrides = { ...currentOverrides, ...next };
      currentProps = buildProps(currentOverrides);
      act(() => root.render(createElement(Harness, currentProps)));
    },
    unmount() {
      unmount?.();
      unmount = null;
    },
  };
}

describe("useDesktopBridges", () => {
  it("subscribes to onDeepLink and navigates to threads or bots", () => {
    const bridge = installBridge();
    const mounted = mountHook({
      cards: {
        "t-bot": makeCard({ id: "t-bot", kind: "bot", botId: "bot-main" }),
        "t-worker": makeCard({ id: "t-worker", kind: "worker", parent: { threadId: "t-bot" } as ThreadCard["parent"] }),
      },
      readBots: () => ({ "bot-main": { botId: "bot-main", name: "Main", sessionThreadId: "t-bot" } as never }),
      rows: [{ botId: "bot-main", threadId: "t-bot" }],
    });

    expect(bridge.hasDeepLinkListener()).toBe(true);
    bridge.emitDeepLink({ kind: "thread", threadId: "t-user-1", url: "goat-thread://v1/t-user-1" });
    expect(mounted.setUi).toHaveBeenCalledWith({ mode: "threads", threadId: "t-user-1" });
    expect(bridge.revealWindow).toHaveBeenCalledTimes(1);

    bridge.emitDeepLink({ kind: "thread", threadId: "t-bot", url: "goat-thread://v1/t-bot" });
    expect(mounted.setUi).toHaveBeenCalledWith({ mode: "bots", botId: "bot-main", panelThreadId: null });
    expect(bridge.revealWindow).toHaveBeenCalledTimes(2);

    bridge.emitDeepLink({ kind: "thread", threadId: "t-worker", url: "goat-thread://v1/t-worker" });
    expect(mounted.setUi).toHaveBeenCalledWith({ mode: "bots", botId: "bot-main", panelThreadId: "t-worker", panelOpen: true });
    expect(bridge.revealWindow).toHaveBeenCalledTimes(3);

    mounted.unmount();
    expect(bridge.unsubDeepLink).toHaveBeenCalledTimes(1);
  });

  it("opens a tab a popout handed over in its thread's panel, and still marks an unknown thread", () => {
    const bridge = installBridge();
    const openThread = vi.fn();
    const uninstall = installRightPanelHost({ panelRef: () => null, reveal: () => {}, view: () => ({ key: "", panel: true }), openThread });
    const mounted = mountHook({ cards: { "t-known": makeCard({ id: "t-known" }) } });
    const tab = JSON.stringify({ id: "file:/etc/hosts", kind: "file", relativePath: "/etc/hosts", revealLine: 3, revealRequestId: 1 });

    bridge.emitDeepLink({ kind: "thread", threadId: "t-known", url: "goat-thread://v1/t-known", panelTab: tab });
    bridge.emitDeepLink({ kind: "thread", threadId: "t-gone", url: "goat-thread://v1/t-gone", panelTab: "not a tab" });

    expect(openThread.mock.calls.map(([ref]) => ref.threadId)).toEqual(["t-known", "t-gone"]);
    expect(mounted.setUi).not.toHaveBeenCalled();
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, rightPanelThreadRef("t-known")).activeSurfaceId).toBe("file:/etc/hosts");
    expect([isLinkedThreadKey("t-known"), isLinkedThreadKey("t-gone")]).toEqual([false, true]);
    forgetLinkedThreadKey("t-gone");
    uninstall();
    mounted.unmount();
  });

  it("records deep-linked thread ids that have no card", () => {
    const bridge = installBridge();
    const mounted = mountHook({ cards: { "t-known": makeCard({ id: "t-known" }) } });
    const missingId = "thr_00000000000000000000000000000000";

    bridge.emitDeepLink({ kind: "thread", threadId: missingId, url: `goat2://threads/env/${missingId}` });
    bridge.emitDeepLink({ kind: "thread", threadId: "t-known", url: "goat2://threads/env/t-known" });
    expect(mounted.setUi).toHaveBeenCalledWith({ mode: "threads", threadId: missingId });
    expect(isLinkedThreadKey(missingId)).toBe(true);
    expect(isLinkedThreadKey("t-known")).toBe(false);
    forgetLinkedThreadKey(missingId);
    mounted.unmount();
  });

  it("opens another machine's thread from a link whose machine travels as its own field", () => {
    const bridge = installBridge();
    const { setUi } = mountHook({ keepAwakeWhileAgentsWork: null });
    const threadId = "t".repeat(256);
    const nodeId = "n".repeat(256);

    bridge.emitDeepLink({ kind: "thread", threadId, machineId: nodeId, url: "goat2-nightly://threads/x" });
    expect(setUi).toHaveBeenLastCalledWith({ mode: "threads", threadId: threadKey(threadId, { nodeId }) });
    bridge.emitDeepLink({ kind: "thread", threadId: "thr_1", machineId: "a/b", url: "goat2-nightly://threads/x" });
    bridge.emitDeepLink({ kind: "thread", threadId: "thr_1", machineId: "", url: "goat2-nightly://threads/x" });
    expect(setUi).toHaveBeenCalledTimes(1);

    // Channel link ids are already decoded: literal percent signs are preserved without double-decoding.
    bridge.emitDeepLink({ kind: "thread", threadId: "x%2Fy", url: "goat2-nightly://threads/x%252Fy" });
    bridge.emitDeepLink({ kind: "thread", threadId: "100%done", url: "goat2-nightly://threads/100%25done" });
    expect(setUi.mock.calls.slice(1)).toEqual([[{ mode: "threads", threadId: "x%2Fy" }], [{ mode: "threads", threadId: "100%done" }]]);
    // goat-thread links keep their encoded-traversal guard.
    bridge.emitDeepLink({ kind: "thread", threadId: "a%2Fb", url: "goat-thread://v1/a%2Fb" });
    expect(setUi).toHaveBeenCalledTimes(3);
  });

  it("opens the thread a /threads/<id> start address names, also without the desktop app", () => {
    window.history.replaceState(null, "", "/threads/t-user-9?machine=node-b&fake=1#top");
    const mounted = mountHook({ ready: false, keepAwakeWhileAgentsWork: null });
    expect(window.location.pathname + window.location.search + window.location.hash).toBe("/?fake=1#top");
    expect(mounted.setUi).not.toHaveBeenCalled();
    mounted.rerender({ ready: true });
    expect(mounted.setUi).toHaveBeenCalledTimes(1);
    expect(mounted.setUi).toHaveBeenCalledWith({ mode: "threads", threadId: threadKey("t-user-9", { nodeId: "node-b" }) });
    window.history.replaceState(null, "", "/");
  });

  it("opens Settings at the page a settings deep link names, also before the host caught up", () => {
    const bridge = installBridge();
    const mounted = mountHook({ ready: false });

    bridge.emitDeepLink({ kind: "settings", path: "/settings/computer-use", url: "goat2-nightly://settings/computer-use" });
    expect(mounted.setUi).toHaveBeenCalledWith({ mode: "settings", settingsPath: "/settings/computer-use", settingsSearch: {} });
    expect(bridge.revealWindow).toHaveBeenCalledTimes(1);

    // Queued behind a cold-start thread link: both replay in arrival order once ready.
    bridge.emitDeepLink({ kind: "thread", threadId: "t-earlier", url: "goat-thread://v1/t-earlier" });
    bridge.emitDeepLink({ kind: "settings", path: "/settings/providers", url: "goat2-nightly://settings/providers" });
    expect(mounted.setUi).toHaveBeenCalledTimes(1);
    mounted.rerender({ ready: true });
    expect(mounted.setUi.mock.calls.slice(1).map(([patch]) => (patch as { mode: string }).mode)).toEqual(["threads", "settings"]);
    expect(mounted.setUi).toHaveBeenLastCalledWith({ mode: "settings", settingsPath: "/settings/providers", settingsSearch: {} });

    bridge.emitDeepLink({ kind: "settings", path: "/settings", url: "goat2-nightly://settings" });
    expect(mounted.setUi).toHaveBeenLastCalledWith({ mode: "settings", settingsPath: "/settings", settingsSearch: {} });
    mounted.setUi.mockClear();
    bridge.emitDeepLink({ kind: "settings", path: "/inbox", url: "goat2-nightly://settings" });
    bridge.emitDeepLink({ kind: "settings", path: "/settings/../inbox", url: "goat2-nightly://settings" });
    expect(mounted.setUi).not.toHaveBeenCalled();
  });

  it("subscribes to onOpenFile and opens matched workspace files in the right-panel Files viewer", () => {
    const bridge = installBridge();
    const openedFiles: Array<{ threadId: string; relativePath: string | null }> = [];
    registerOpenFileInThreadHandler((req) => openedFiles.push(req));

    const cards = { "t-root": cardWithCwd("t-root", "/repo"), "t-nested": cardWithCwd("t-nested", "/repo/apps/web") };
    let liveCards: Record<string, ThreadCard> = {};
    const { setUi } = mountHook({ readCards: () => liveCards, hasRunningLocal: false, activeThreadId: "t-root" });
    liveCards = cards;

    bridge.emitOpenFile("/repo/README.md");
    expect(setUi).toHaveBeenCalledWith({ mode: "threads", threadId: "t-root" });
    expect(openedFiles.at(-1)).toEqual({ threadId: "t-root", relativePath: "README.md" });

    setUi.mockClear();
    expect(resolveOpenFileTarget("/repo/apps/web/src/App.tsx", cards, null)).toEqual({
      threadId: "t-nested", cwd: "/repo/apps/web", relativePath: "src/App.tsx",
    });
    expect(resolveOpenFileTarget("/repo/apps/web/", cards, null)?.relativePath).toBeNull();

    const botCard = cardWithCwd("t-bot", "/bot-ws", { kind: "bot", botId: "bot-main" });
    const slashCard = cardWithCwd("t-slash", "/");
    for (const invalid of ["/repo/../etc/passwd", "relative/file.ts", "~/secret.txt"]) {
      expect(resolveOpenFileTarget(invalid, cards, "t-root")).toBeNull();
    }
    expect(resolveOpenFileTarget("/bot-ws/notes.md", { "t-bot": botCard }, null)).toBeNull();
    expect(resolveOpenFileTarget("/etc/hosts", { "t-slash": slashCard }, null)).toEqual({ threadId: "t-slash", cwd: "/", relativePath: "etc/hosts" });
    expect(resolveOpenFileTarget("/", { "t-slash": slashCard }, null)).toEqual({ threadId: "t-slash", cwd: "/", relativePath: null });

    const beforeCount = openedFiles.length;
    setUi.mockClear();
    bridge.emitOpenFile("/outside/secret.txt");
    expect(openedFiles.length).toBe(beforeCount);
    expect(setUi).not.toHaveBeenCalled();
  });

  it("validates deep-link threadId segments and ignores unsafe payloads", () => {
    expect(sanitizeDeepLinkThreadId("t-valid_123")).toBe("t-valid_123");
    for (const bad of ["", "  ", "..", "a/b", "a\\b", "t1?foo=bar", "%2e%2e", "t1\u0000bad"]) {
      expect(sanitizeDeepLinkThreadId(bad)).toBeNull();
    }
  });

  it("restores lower power-save mode on mixed-mode release and survives synchronous throws", () => {
    const calls: Array<[string, string | null]> = [];
    const bridge: Goat2DesktopBridge = {
      setPowerSaveBlock: (key, mode) => { calls.push([key, mode]); return Promise.resolve(); },
    };
    const relSuspension = acquirePowerSaveHold("mix", "prevent-app-suspension", bridge);
    const relDisplay = acquirePowerSaveHold("mix", "prevent-display-sleep", bridge);
    expect(calls).toEqual([["mix", "prevent-app-suspension"], ["mix", "prevent-display-sleep"]]);
    relDisplay();
    expect(calls.at(-1)).toEqual(["mix", "prevent-app-suspension"]);
    relSuspension();
    expect(calls.at(-1)).toEqual(["mix", null]);

    const throwingBridge: Goat2DesktopBridge = { setPowerSaveBlock: () => { throw new Error("sync boom"); } };
    const relThrow = acquirePowerSaveHold("err", "prevent-app-suspension", throwingBridge);
    expect(() => relThrow()).not.toThrow();
  });

  it("holds setPowerSaveBlock while any local non-fenced thread is running and releases when idle or unmounted", () => {
    const { setPowerSaveBlock } = installBridge();
    const idleCards = { t1: makeCard({ id: "t1", status: "idle" }) };
    const runningLocal = { t1: makeCard({ id: "t1", status: "running" }) };
    const runningRemote = { t1: makeCard({ id: "t1", status: "running", machine: { nodeId: "peer-1", name: "Mac Studio" } }) };
    const runningFenced = {
      t1: makeCard({ id: "t1", status: "running", fenced: { reason: "disk_full", message: "fenced" } as unknown as NonNullable<ThreadCard["fenced"]> }),
    };

    expect(hasActiveLocalRunningThread(idleCards)).toBe(false);
    expect(hasActiveLocalRunningThread(runningRemote)).toBe(false);
    expect(hasActiveLocalRunningThread(runningFenced)).toBe(false);
    expect(hasActiveLocalRunningThread(runningLocal)).toBe(true);

    const mounted = mountHook({ cards: idleCards });
    expect(setPowerSaveBlock).not.toHaveBeenCalled();

    mounted.rerender({ cards: runningLocal });
    expect(setPowerSaveBlock).toHaveBeenCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, "prevent-app-suspension");

    mounted.rerender({ cards: idleCards });
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, null);

    mounted.rerender({ cards: runningLocal });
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
    releaseA();
    expect(setPowerSaveBlock).toHaveBeenCalledTimes(1);

    releaseB();
    expect(setPowerSaveBlock).toHaveBeenCalledTimes(2);
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith("k1", null);
  });

  it("forwards startDesktopFileDrag, pickDesktopFolder, and getDesktopPathForFile safely", async () => {
    const startFileDrag = vi.fn().mockResolvedValue(true);
    const pickFolder = vi.fn().mockResolvedValue("/Users/jun/repo");
    const getPathForFile = vi.fn().mockReturnValue("/Users/jun/repo/file.txt");
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = { startFileDrag, pickFolder, getPathForFile };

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
    const initialState: DesktopSnapShotState = {
      supported: true, platform: "darwin", unsupportedReason: null,
      screenRecordingStatus: "granted", accessibilityGranted: true,
      shortcutRegistered: true, shortcutError: null, capturing: false,
      settings: { enabled: true, shortcut: "CommandOrControl+Shift+2", includeAccessibility: true, defaultMode: "interactive", playSound: true },
    };
    const getSnapShotState = vi.fn().mockResolvedValue(initialState);
    const bridge = installBridge({ platform: "darwin", getSnapShotState });

    const mounted = mountHook();
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });
    expect(getSnapShotState).toHaveBeenCalledTimes(1);
    expect(getSnapShotUiState().state?.shortcutRegistered).toBe(true);
    expect(bridge.hasSnapShotListener()).toBe(true);

    bridge.emitSnapShot({ type: "capturing", source: "shortcut", mode: "interactive" });
    expect(getSnapShotUiState().status).toBe("capturing");

    mounted.unmount();
    expect(bridge.unsubSnapShot).toHaveBeenCalledTimes(1);
    resetSnapShotStoreForTest();
  });

  it("replays a cold-start open-file once the host's cards have caught up", () => {
    const bridge = installBridge();
    const openedFiles: Array<{ threadId: string; relativePath: string | null }> = [];
    registerOpenFileInThreadHandler((req) => openedFiles.push(req));
    let liveCards: Record<string, ThreadCard> = {};
    const mounted = mountHook({ readCards: () => liveCards, hasRunningLocal: false, ready: false });

    bridge.emitOpenFile("/repo/app/README.md");
    expect(mounted.setUi).not.toHaveBeenCalled();
    expect(openedFiles).toEqual([]);

    liveCards = { "t-app": makeCard({ id: "t-app" }) };
    mounted.rerender({ ready: true });
    expect(mounted.setUi).toHaveBeenCalledWith({ mode: "threads", threadId: "t-app" });
    expect(openedFiles).toEqual([{ threadId: "t-app", relativePath: "README.md" }]);

    bridge.emitOpenFile("/repo/app/src/main.ts");
    expect(openedFiles).toEqual([
      { threadId: "t-app", relativePath: "README.md" },
      { threadId: "t-app", relativePath: "src/main.ts" },
    ]);
  });

  it("routes a bot thread deep link that arrived before the bot rows loaded to Bot mode, in arrival order", () => {
    const bridge = installBridge();
    registerOpenFileInThreadHandler(() => {});
    const mounted = mountHook({ ready: false });

    bridge.emitDeepLink({ kind: "thread", threadId: "t-bot", url: "goat-thread://v1/t-bot" });
    bridge.emitOpenFile("/repo/app/README.md");
    expect(mounted.setUi).not.toHaveBeenCalled();

    mounted.rerender({
      cards: { "t-app": makeCard({ id: "t-app" }) },
      rows: [{ botId: "bot-main", threadId: "t-bot" }],
      ready: true,
    });
    expect(mounted.setUi.mock.calls).toEqual([
      [{ mode: "bots", botId: "bot-main", panelThreadId: null }],
      [{ mode: "threads", threadId: "t-app" }],
    ]);
  });

  it("keeps only the newest 32 events while waiting and drops the queue on unmount", () => {
    const bridge = installBridge();
    const mounted = mountHook({ ready: false });
    for (let i = 0; i < 40; i++) bridge.emitDeepLink({ kind: "thread", threadId: `t-${i}`, url: `goat-thread://v1/t-${i}` });
    mounted.rerender({ ready: true });
    expect(mounted.setUi.mock.calls.map(([patch]) => (patch as { threadId?: string }).threadId)).toEqual(Array.from({ length: 32 }, (_, i) => `t-${i + 8}`));

    mounted.unmount();
    const second = mountHook({ ready: false });
    bridge.emitDeepLink({ kind: "thread", threadId: "t-late", url: "goat-thread://v1/t-late" });
    second.unmount();
    expect(second.setUi).not.toHaveBeenCalled();
  });

  it("holds the power-save block only while the keep-awake setting is on", () => {
    const { setPowerSaveBlock } = installBridge();
    const mounted = mountHook({ cards: { t1: makeCard({ id: "t1", status: "running" }) }, keepAwakeWhileAgentsWork: false });
    mounted.rerender({ keepAwakeWhileAgentsWork: null });
    expect(setPowerSaveBlock).not.toHaveBeenCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, "prevent-app-suspension");

    mounted.rerender({ keepAwakeWhileAgentsWork: true });
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, "prevent-app-suspension");

    mounted.rerender({ keepAwakeWhileAgentsWork: false });
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith(ACTIVE_LOCAL_RUNS_POWER_KEY, null);
    expect(setPowerSaveBlock).toHaveBeenCalledTimes(2);
  });

  it("reads keepAwakeWhileAgentsWork from the host settings feed, unknown until the first settings frame", () => {
    type Settings = { readonly keepAwakeWhileAgentsWork: boolean } | null;
    const watchers = new Set<(settings: Settings) => void>();
    const source = {
      watchSettings: (cb: (settings: Settings) => void) => { watchers.add(cb); return () => watchers.delete(cb); },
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
