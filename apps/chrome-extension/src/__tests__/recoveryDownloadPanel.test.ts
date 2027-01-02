import { describe, expect, it, vi } from "vitest";
import { handleLifecycleReqHelper } from "../backgroundRoutes.ts";
import { DOWNLOAD_CORRELATION_WINDOW_MS } from "../downloadCorrelation.ts";
import { AppModePopupFallbackManager } from "../uiPanelFallback.ts";
import { VaultPermissionGate } from "../vaultPermissionGate.ts";
import { OWN_EXT_ID, makeDebuggerHarness, makeDownloadGuard, makePanelApi, makeTab } from "./testHelpers.ts";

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
    const { mgr, clock, events, begun, suggested, download } = makeDownloadGuard();
    const begin = (tabId: number, guid: string, url: string, suggestedFilename: string) => mgr.recordCdpDownloadWillBegin({ tabId, guid, url, suggestedFilename });
    await mgr.armDownloadGuard(10, "tab-ten", 30_000);
    clock.advance(50);
    await mgr.armDownloadGuard(20, "tab-twenty", 30_000);

    // Tab 10 and Tab 20 both trigger identical export URL in FIFO order
    begin(10, "g-1", "https://app.example/export.csv", "export.csv");
    begin(20, "g-2", "https://app.example/export.csv", "export.csv");

    // First onCreated matches Tab 10 (FIFO), even though Tab 20 has the newer guard window!
    download(101, "https://app.example/export.csv", "export.csv", "text/csv");
    expect(suggested[0]?.filename).toBe("goat-downloads/tab-ten/export.csv");
    expect(events[0]?.tabId).toBe(10);

    // Second onCreated matches Tab 20 (FIFO)
    download(102, "https://app.example/export.csv", "export.csv", "text/csv");
    expect(suggested[1]?.filename).toBe("goat-downloads/tab-twenty/export.csv");
    expect(events[1]?.tabId).toBe(20);

    // Redirected download where onCreated has empty filename correlates cleanly in onDeterminingFilename within 5 s
    begin(10, "g-redir", "https://app.example/download-redirect", "invoice.pdf");
    download(104, "https://cdn.example/signed/abc", "invoice.pdf", "application/pdf", "");
    expect(suggested[2]?.filename).toBe("goat-downloads/tab-ten/invoice.pdf");

    // Entry older than 5,000 ms expires and does NOT correlate
    begin(10, "g-expired", "https://app.example/stale.csv", "stale.csv");
    clock.advance(5_001);
    begun(103, "https://app.example/stale.csv", "stale.csv");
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
    const { windows, api, createWindow, updateWindow, openSidePanel } = makePanelApi();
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

describe("DevTools close auto-recovery", () => {
  const target = (attached: boolean): ChromeDebuggerTargetInfo => ({ id: "t10", type: "page", attached, tabId: 10, title: "App", url: "https://app.example.com/" });
  it("recovers on close, revalidates targets inside queue, emits resume on PDF->HTML return, avoids duplicate resume, and revalidates vault", async () => {
    const targets = [target(true)]; let reopenRace = false, detachDuringSetup = false, reopenAfterGetTab = false;
    const h = makeDebuggerHarness({ targets, drivenTabs: new Set([10]), attachImpl: async () => { if (reopenRace) throw new Error("Another debugger is already attached to the tab with id: 10."); }, sendCommandImpl: async (_t, m) => { if (detachDuringSetup && m === "Page.enable") { detachDuringSetup = false; await h.dbg.handleDebuggerDetach({ tabId: 10 }, "replaced_with_devtools"); } if (m === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } }; if (m === "Page.createIsolatedWorld") return { executionContextId: 1 }; return {}; } });
    const { dbg, clock, humanYield, attachSpy, resumes, tabs, urlGuard } = h, detachDevtools = () => dbg.handleDebuggerDetach({ tabId: 10 }, "replaced_with_devtools"), origGet = tabs.get.bind(tabs);
    tabs.get = (id: number) => { if (reopenAfterGetTab) { reopenAfterGetTab = false; targets[0] = target(true); } return origGet(id); };
    await dbg.attachTab(10); attachSpy.mockClear(); await detachDevtools();
    await expect(dbg.sendCommand(10, "Page.getNavigationHistory")).rejects.toMatchObject({ code: "devtools_open", nothingSent: true });
    await clock.advanceAsync(3_000); expect([dbg.getTabState(10), attachSpy.mock.calls.length, resumes.length]).toEqual(["devtools_open", 0, 0]);
    targets[0] = target(false); await expect(dbg.sendCommand(10, "Page.getNavigationHistory")).resolves.toMatchObject({ entries: [] });
    expect([dbg.getTabState(10), dbg.getSurfaceGeneration(10), resumes.length]).toEqual(["attached", 1, 1]);
    resumes.length = 0; detachDuringSetup = true; await detachDevtools();
    await expect(dbg.attachTab(10)).rejects.toMatchObject({ code: "attach_failed" }); expect([dbg.getTabState(10), resumes.length]).toEqual(["devtools_open", 0]);
    reopenAfterGetTab = true; targets[0] = target(false); await clock.advanceAsync(1_100); expect([dbg.getTabState(10), resumes.length]).toEqual(["devtools_open", 0]);
    targets[0] = target(false); await clock.advanceAsync(1_100); expect([dbg.getTabState(10), humanYield.isMustLookAgain(10), resumes.length]).toEqual(["detached_idle", true, 1]);
    await expect(dbg.sendCommand(10, "Input.insertText", { text: "hi" })).rejects.toMatchObject({ code: "stale_generation", nothingSent: true });
    await expect(dbg.sendCommand(10, "Accessibility.getFullAXTree")).resolves.toEqual({});
    resumes.length = 0; reopenRace = true; await detachDevtools();
    await expect(dbg.attachTab(10)).rejects.toMatchObject({ code: "devtools_open", nothingSent: true }); expect([dbg.getTabState(10), resumes.length]).toEqual(["devtools_open", 0]);
    reopenRace = false; await expect(dbg.attachTab(10)).resolves.toMatchObject({ externalTabId: 10 });
    resumes.length = 0; targets[0] = target(true); await detachDevtools(); await humanYield.triggerYield(10, "take_over_button", { alreadyDetached: true });
    dbg.resetTabControlStateAfterHandBack(10); humanYield.handBack(10); targets[0] = target(false); await clock.advanceAsync(1_100); expect([dbg.getTabState(10), resumes.length]).toEqual(["detached_idle", 0]);
    tabs.set(10, makeTab(10, "https://app.example.com/doc.pdf")); await detachDevtools(); await clock.advanceAsync(1_100); expect([dbg.getTabState(10), resumes.length]).toEqual(["withheld", 1]);
    const htmlTab = makeTab(10, "https://app.example.com/back"); tabs.set(10, htmlTab); await dbg.handleTabUrlChanged(10, htmlTab); expect(dbg.getTabState(10)).toBe("attached");
    await detachDevtools(); const gate = new VaultPermissionGate(), api = { tabs: { get: vi.fn(async () => { await humanYield.triggerYield(10, "take_over_button", { alreadyDetached: true }); return htmlTab; }) } };
    await expect(handleLifecycleReqHelper({ api, debuggerManager: dbg, urlGuard, vaultGate: gate } as never, { v: 1, t: "lifecycle.req", reqId: "r", deadlineMs: 0, budgetMs: 0, op: "authorize_vault_session", payload: { sessionId: "s", externalTabId: 10, origin: "https://app.example.com", ownerAuthorized: true } })).rejects.toMatchObject({ code: "vault_permission_denied" });
    expect(gate.activeGrantCount()).toBe(0);
  });
});
