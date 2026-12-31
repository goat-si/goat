import { describe, expect, it, vi } from "vitest";
import { DOWNLOAD_CORRELATION_WINDOW_MS } from "../downloadCorrelation.ts";
import { DownloadGuardManager, type DownloadsChromeApi } from "../downloads.ts";
import type { DownloadEventFrame } from "../protocol.ts";
import { AppModePopupFallbackManager, type PanelFallbackChromeApi } from "../uiPanelFallback.ts";
import { FakeClock, OWN_EXT_ID, makeDebuggerHarness, makeTab } from "./testHelpers.ts";

describe("G2-EXT-4 P0: Respect user debugger cancel across restarts and withheld transitions", () => {
  it("records explicit user cancellation, persists across SW restart, forbids auto-reattach, and requires explicit re-consent", async () => {
    const drivenTabs = new Set([10]);
    const targets = [{ id: "t10", type: "page", attached: true, tabId: 10, extensionId: OWN_EXT_ID, title: "A", url: "https://example.com/a" }];
    const { dbg } = makeDebuggerHarness({ drivenTabs, targets });
    await dbg.attachTab(10);
    await dbg.handleDebuggerDetach({ tabId: 10 }, "canceled_by_user");
    expect(dbg.isUserCanceled(10)).toBe(true);
    expect(dbg.getUserCanceledTabIds()).toEqual([10]);

    // Simulate MV3 SW restart with fresh DebuggerManager + HumanYieldManager rehydrated from persisted userCanceledTabIds
    const persistedCanceled = dbg.getUserCanceledTabIds();
    const { dbg: dbg2, attachSpy } = makeDebuggerHarness({ drivenTabs, targets });
    dbg2.rehydrateUserCanceledTabs(persistedCanceled);

    // Navigating through internal page and back to https:// MUST NOT auto-reattach
    await dbg2.handleTabUrlChanged(10, makeTab(10, "chrome://settings"));
    await dbg2.handleTabUrlChanged(10, makeTab(10, "https://example.com/b"));
    expect(attachSpy).not.toHaveBeenCalled();

    // Orphan reconciliation MUST detach and NEVER adopt a user-canceled tab
    const recon = await dbg2.reconcileOrphanAttachments(new Set([10]), () => true, 0);
    expect(recon.adopted).toEqual([]);
    expect(recon.detached).toEqual([10]);

    // Direct attachTab fails until explicit re-consent
    await expect(dbg2.attachTab(10)).rejects.toMatchObject({ code: "user_in_control", nothingSent: true });
    expect(attachSpy).not.toHaveBeenCalled();

    // Explicit re-consent restores attach capability
    dbg2.grantUserReconsent(10);
    expect(dbg2.isUserCanceled(10)).toBe(false);
    await expect(dbg2.attachTab(10)).resolves.toMatchObject({ externalTabId: 10 });
    expect(attachSpy).toHaveBeenCalledTimes(1);
  });
});

describe("G2-EXT-4 P1: Bounded 5 s FIFO download correlation", () => {
  it("correlates Page.downloadWillBegin with chrome.downloads.onCreated in FIFO order and expires after 5 s", async () => {
    expect(DOWNLOAD_CORRELATION_WINDOW_MS).toBe(5_000);
    const clock = new FakeClock();
    const events: DownloadEventFrame[] = [];
    const listeners: {
      filename: ((item: chrome.downloads.DownloadItem, suggest: (s?: chrome.downloads.FilenameSuggestion) => void) => boolean | undefined) | null;
      created: ((item: chrome.downloads.DownloadItem) => void) | null;
    } = { filename: null, created: null };

    const api: DownloadsChromeApi = {
      hasDownloadsPermission: async () => true,
      hasNotificationsPermission: async () => false,
      cancelDownload: async () => {},
      addDeterminingFilenameListener: (fn) => {
        listeners.filename = fn;
      },
      removeDeterminingFilenameListener: () => {
        listeners.filename = null;
      },
      addChangedListener: () => {},
      removeChangedListener: () => {},
      addCreatedListener: (fn) => {
        listeners.created = fn;
      },
      removeCreatedListener: () => {
        listeners.created = null;
      },
    };

    const mgr = new DownloadGuardManager(api, (f) => events.push(f), clock);
    const begin = (tabId: number, guid: string, url: string, suggestedFilename: string) => mgr.recordCdpDownloadWillBegin({ tabId, guid, url, suggestedFilename });
    await mgr.armDownloadGuard(10, "tab-ten", 30_000);
    clock.advance(50);
    await mgr.armDownloadGuard(20, "tab-twenty", 30_000);

    // Tab 10 and Tab 20 both trigger identical export URL in FIFO order
    begin(10, "g-1", "https://app.example/export.csv", "export.csv");
    begin(20, "g-2", "https://app.example/export.csv", "export.csv");

    const suggested: Array<chrome.downloads.FilenameSuggestion | undefined> = [];
    // First onCreated matches Tab 10 (FIFO), even though Tab 20 has the newer guard window!
    listeners.created?.({ id: 101, url: "https://app.example/export.csv", filename: "export.csv" });
    listeners.filename?.(
      { id: 101, url: "https://app.example/export.csv", filename: "export.csv", mime: "text/csv" },
      (s) => suggested.push(s),
    );
    expect(suggested[0]?.filename).toBe("goat-downloads/tab-ten/export.csv");
    expect(events[0]?.tabId).toBe(10);

    // Second onCreated matches Tab 20 (FIFO)
    listeners.created?.({ id: 102, url: "https://app.example/export.csv", filename: "export.csv" });
    listeners.filename?.(
      { id: 102, url: "https://app.example/export.csv", filename: "export.csv", mime: "text/csv" },
      (s) => suggested.push(s),
    );
    expect(suggested[1]?.filename).toBe("goat-downloads/tab-twenty/export.csv");
    expect(events[1]?.tabId).toBe(20);

    // Redirected download where onCreated has empty filename correlates cleanly in onDeterminingFilename within 5 s
    begin(10, "g-redir", "https://app.example/download-redirect", "invoice.pdf");
    listeners.created?.({ id: 104, url: "https://cdn.example/signed/abc", filename: "" });
    listeners.filename?.(
      { id: 104, url: "https://cdn.example/signed/abc", filename: "invoice.pdf", mime: "application/pdf" },
      (s) => suggested.push(s),
    );
    expect(suggested[2]?.filename).toBe("goat-downloads/tab-ten/invoice.pdf");

    // Entry older than 5,000 ms expires and does NOT correlate
    begin(10, "g-expired", "https://app.example/stale.csv", "stale.csv");
    clock.advance(5_001);
    listeners.created?.({ id: 103, url: "https://app.example/stale.csv", filename: "stale.csv" });
    expect(mgr.getCorrelatedTabForDownload(103)).toBeUndefined();
  });
});

describe("G2-EXT-4 P1: Non-blocking MV3 SW restart recovery on hung renderers", () => {
  it("recovers tab ownership via browser-process CDP commands without blocking on a hung renderer", async () => {
    const browserProcessMethods = new Set(["Target.getTargetInfo", "Target.setAutoAttach"]);
    const target = (tabId: number, url: string) => ({ id: "tgt-" + tabId, type: "page", attached: true, tabId, extensionId: OWN_EXT_ID, title: "T", url });
    const { dbg, sent } = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://hung.example.com")], [20, makeTab(20, "https://healthy.example.com")]]),
      targets: [target(10, "https://hung.example.com"), target(20, "https://healthy.example.com")],
      drivenTabs: new Set([10, 20]),
      sendCommandImpl: async ({ tabId }, method) => {
        // Tab 10 has a HUNG renderer: every renderer-process CDP command hangs forever!
        if (tabId === 10 && !browserProcessMethods.has(method)) return new Promise<Record<string, unknown>>(() => {});
        if (method === "Target.getTargetInfo") return { targetInfo: { targetId: "tgt-" + tabId, type: "page" } };
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "m" } } };
        return method === "Page.createIsolatedWorld" ? { executionContextId: 1 } : {};
      },
    });

    // Must resolve immediately WITHOUT blocking on hung renderer Tab 10!
    const result = await dbg.reconcileOrphanAttachments(new Set([10, 20]), () => true, 0);
    expect(result.adopted).toEqual([10, 20]);
    expect(result.detached).toEqual([]);
    expect(dbg.isAttached(10)).toBe(true);
    expect(dbg.isAttached(20)).toBe(true);

    // Tab 10's per-tab queue must NOT be wedged — browser-process commands still succeed immediately!
    await expect(dbg.sendCommand(10, "Target.getTargetInfo")).resolves.toMatchObject({
      targetInfo: { targetId: "tgt-10" },
    });
  });
});

describe("G2-EXT-4 P1: App-mode window popup fallback (single de-duplicated window)", () => {
  it("uses sidePanel in normal windows and falls back to a single de-duplicated popup in app-mode windows", async () => {
    const windows = new Map<number, chrome.windows.Window>([
      [1, { id: 1, focused: true, incognito: false, state: "normal", type: "normal" }],
      [2, { id: 2, focused: true, incognito: false, state: "normal", type: "app" }],
    ]);
    let nextWinId = 100;
    const openSidePanel = vi.fn(async () => {});
    const createWindow = vi.fn(async (props: chrome.windows.CreateData) => {
      const id = nextWinId++;
      const win: chrome.windows.Window = {
        id,
        focused: props.focused === true,
        incognito: false,
        state: "normal",
        type: "popup",
      };
      windows.set(id, win);
      return win;
    });
    const updateWindow = vi.fn(async (windowId: number) => {
      const existing = windows.get(windowId);
      if (!existing) throw new Error("No window");
      return existing;
    });

    const api: PanelFallbackChromeApi = {
      getWindow: async (id) => windows.get(id) ?? null,
      createWindow,
      updateWindow,
      openSidePanel,
      getPopupUrl: () => `chrome-extension://${OWN_EXT_ID}/dist/popup.html`,
    };

    const manager = new AppModePopupFallbackManager(api);

    // Normal window -> uses sidePanel
    const normalRes = await manager.openForWindow(1);
    expect(normalRes).toEqual({ mode: "side_panel", windowId: 1 });
    expect(openSidePanel).toHaveBeenCalledWith({ windowId: 1 });
    expect(createWindow).not.toHaveBeenCalled();

    // App-mode window (type !== "normal") -> creates a single popup window
    const appRes1 = await manager.openForWindow(2);
    expect(appRes1).toEqual({ mode: "popup_created", windowId: 100 });
    expect(createWindow).toHaveBeenCalledTimes(1);

    // Second open -> de-duplicates by focusing existing popup window (no duplicate created)
    const appRes2 = await manager.openForWindow(2);
    expect(appRes2).toEqual({ mode: "popup_reused", windowId: 100 });
    expect(createWindow).toHaveBeenCalledTimes(1);
    expect(updateWindow).toHaveBeenCalledWith(100, { focused: true });

    // Closing the popup clears state so a later open creates a fresh popup window;
    // concurrent opens de-duplicate into a single createWindow call.
    windows.delete(100);
    manager.handleWindowRemoved(100);
    const [concurrent1, concurrent2] = await Promise.all([
      manager.openForWindow(2),
      manager.openForWindow(2),
    ]);
    expect(concurrent1).toEqual({ mode: "popup_created", windowId: 101 });
    expect(concurrent2).toEqual({ mode: "popup_created", windowId: 101 });
    expect(createWindow).toHaveBeenCalledTimes(2);
  });
});
