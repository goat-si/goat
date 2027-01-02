import { describe, expect, it, vi } from "vitest";
import { buildPanelFallbackApi } from "../backgroundAdapters.ts";
import { OVERLAY_ASIDE_SCRIPT, OVERLAY_RESTORE_SCRIPT } from "../controlBar.ts";
import {
  injectableHideForeignExtensionIframes,
  injectableRestoreForeignExtensionIframes,
  type MinimalIframeElement,
} from "../extensionOriginBarrier.ts";
import { parseScriptCall } from "../protocol.ts";
import { AppModePopupFallbackManager } from "../uiPanelFallback.ts";
import { VaultPermissionGate } from "../vaultPermissionGate.ts";
import { FakeClock, OWN_EXT_ID, makeDebuggerHarness, makeDownloadGuard, makePanelApi, makeTab } from "./testHelpers.ts";

const FOREIGN_EXT_ID = "ponmlkjihgfedcbaponmlkjihgfedcba";

describe("C4 Round-1 Regressions: P0 #1 (Target.*, sessionId, history navigation)", () => {
  it("blocks dangerous Target.* commands, mismatched Target.getTargetInfo, and unregistered sessionId", async () => {
    const h = makeDebuggerHarness({
      targets: [
        { id: "tgt-10", type: "page", attached: true, tabId: 10, extensionId: OWN_EXT_ID, title: "App", url: "https://app.example.com/" },
        { id: "tgt-ext", type: "page", attached: false, tabId: 99, title: "Ext", url: `chrome-extension://${FOREIGN_EXT_ID}/popup.html` },
      ],
    });
    await h.dbg.attachTab(10);
    h.sent.length = 0;

    for (const [method, params] of [
      ["Target.getTargets", {}],
      ["Target.attachToTarget", { targetId: "tgt-ext", flatten: true }],
      ["Target.attachToBrowserTarget", {}],
      ["Target.setDiscoverTargets", { discover: true }],
      ["Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true }],
      ["Target.exposeDevToolsProtocol", { targetId: "tgt-10" }],
      ["Target.createBrowserContext", {}],
      ["Target.disposeBrowserContext", { browserContextId: "bc1" }],
      ["Target.closeTarget", { targetId: "tgt-ext" }],
      ["Target.getTargetInfo", { targetId: "tgt-ext" }],
    ] as const) {
      await expect(h.dbg.sendCommand(10, method, { ...params }), method).rejects.toMatchObject({
        code: "restricted_cdp_method",
        nothingSent: true,
      });
    }

    // Unregistered child sessionId is rejected fail-closed
    await expect(
      h.dbg.sendCommand(10, "Runtime.evaluate", { expression: "1+1" }, "spoofed-session-S1"),
    ).rejects.toMatchObject({ code: "restricted_cdp_method", nothingSent: true });
    expect(h.sent).toHaveLength(0);

    // Matching Target.getTargetInfo succeeds
    await expect(h.dbg.sendCommand(10, "Target.getTargetInfo", { targetId: "tgt-10" })).resolves.toEqual({});
  });

  it("goes to a history entry only when the tab's own history holds it and it is a page GOAT may open", async () => {
    const entries = ["https://app.example.com/a", "chrome://settings/", `chrome-extension://${FOREIGN_EXT_ID}/a.html`, "http://169.254.169.254/", "about:srcdoc"].map((url, id) => ({ id, url }));
    const h = makeDebuggerHarness({
      sendCommandImpl: async (_target, method) =>
        method === "Page.getNavigationHistory" ? { currentIndex: 0, entries: entries.map((entry) => ({ ...entry, title: "Inbox", userTypedURL: "in" })) } : method === "Page.createIsolatedWorld" ? { executionContextId: 1 } : { frameTree: { frame: { id: "main" } } },
    });
    await h.dbg.attachTab(10);
    const went = () => h.sent.filter(({ method }) => method === "Page.navigateToHistoryEntry").map(({ params }) => params?.["entryId"]);
    for (const entryId of [1, 2, 3, 4, 99, "0", undefined]) {
      await expect(h.dbg.sendCommand(10, "Page.navigateToHistoryEntry", { entryId }), String(entryId)).rejects.toMatchObject({ code: "restricted_url", nothingSent: true });
    }
    expect(went()).toEqual([]);
    await h.dbg.sendCommand(10, "Page.navigateToHistoryEntry", { entryId: 0 });
    expect(went()).toEqual([0]);
    // What the host sees of the history names no page by its title.
    await expect(h.dbg.sendCommand(10, "Page.getNavigationHistory")).resolves.toEqual({ currentIndex: 0, entries });

    // The page the agent asked for needs no second look; one that comes back later was the person's doing.
    const restored = () => h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", { type: "BackForwardCacheRestore", frame: { id: "main", url: "https://app.example.com/a" } });
    restored();
    expect(h.humanYield.isMustLookAgain(10)).toBe(false);
    await h.dbg.sendCommand(10, "Page.navigateToHistoryEntry", { entryId: 0 });
    await h.clock.advanceAsync(6_000);
    restored();
    expect(h.humanYield.isMustLookAgain(10)).toBe(true);
  });
});

describe("Input and pictures of the page the agent looked at", () => {
  const goTo = (h: ReturnType<typeof makeDebuggerHarness>, loaderId: string) =>
    h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", { frame: { id: "main", loaderId, url: "https://app.example.com/" + loaderId } });
  const press = { type: "mousePressed", x: 1, y: 1, button: "left" };

  it("refuses input meant for a page that was replaced, and lets a press end on any page", async () => {
    const h = makeDebuggerHarness();
    const send = (method: string, params: Record<string, unknown>, loaderId?: string) => h.dbg.sendCommand(10, method, params, undefined, undefined, loaderId === undefined ? {} : { loaderId });
    await h.dbg.attachTab(10);
    // Until the main frame navigates while attached, the extension does not know which page this is.
    await expect(send("Input.dispatchMouseEvent", press, "A")).resolves.toEqual({});
    goTo(h, "B");
    const sent = h.sent.length;
    const opened = vi.spyOn(h.humanYield, "openAgentInputWindow");
    const stale = { code: "stale_generation", nothingSent: true };
    await expect(send("Input.dispatchMouseEvent", press, "A")).rejects.toMatchObject(stale);
    await expect(send("Input.insertText", { text: "a" }, "A")).rejects.toMatchObject(stale);
    await expect(send("DOM.setFileInputFiles", { files: ["/a"], nodeId: 1 }, "A")).rejects.toMatchObject(stale);
    // The page is told of no press that never comes: it would take a person's for it.
    expect(opened).not.toHaveBeenCalled();
    expect(h.sent.slice(sent).filter(({ method, params }) => method === "Input.insertText" || params?.["button"] === "left")).toEqual([]);
    for (const loaderId of ["B", undefined]) await expect(send("Input.dispatchMouseEvent", press, loaderId)).resolves.toEqual({});
    await expect(send("Input.dispatchMouseEvent", { ...press, type: "mouseReleased" }, "A")).resolves.toEqual({});
    await expect(send("Input.setInterceptDrags", { enabled: false }, "A")).resolves.toEqual({});
  });

  it("sends nothing to a page that came up after the check for secret fields", async () => {
    let during = (): void => {};
    const h = makeDebuggerHarness({
      sendCommandImpl: async (_target, method, params) => {
        if (method === "Runtime.evaluate" && params?.["contextId"] === 1) during();
        return method === "Page.createIsolatedWorld" ? { executionContextId: 1 } : { frameTree: { frame: { id: "main" } }, result: { value: { pageKind: null, targetKind: null, hasSecretInputs: false } } };
      },
    });
    await h.dbg.attachTab(10);
    const commands = [["Input.insertText", { text: "a" }], ["Input.dispatchMouseEvent", press], ["Runtime.evaluate", { expression: "x.value = 1" }]] as const;
    const goSub = () => h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", { frame: { id: "sub", parentId: "main", loaderId: "S", url: "https://app.example.com/s" } });
    const emit = (method: string, params: Record<string, unknown>) => () => h.dbg.handleDebuggerEvent({ tabId: 10 }, method, params);
    const looks = () =>
      h.sent.filter(
        ({ method, params }) =>
          method === "Runtime.evaluate" &&
          params?.["contextId"] === 1 &&
          typeof params?.["expression"] === "string" &&
          params["expression"].includes("__goat2SensitiveSurfaceProbe"),
      ).length;
    // A frame that moves on once, such as an ad, needs another look. One that never stops is refused.
    for (const move of [goSub, emit("Page.navigatedWithinDocument", { frameId: "main", url: "https://app.example.com/login" }), emit("Page.frameDetached", { frameId: "sub", reason: "swap" }), emit("Target.attachedToTarget", { sessionId: "s", targetInfo: { targetId: "sub", type: "iframe", url: "https://b.test/" } })]) {
      for (const [method, params] of commands) {
        during = () => { during = () => {}; move(); };
        const before = looks();
        await expect(h.dbg.sendCommand(10, method, params), method).resolves.toBeDefined();
        expect(looks() - before, method).toBeGreaterThanOrEqual(2);
      }
    }
    // The first page to arrive has no page before it that the host could name.
    for (const navigate of [() => goTo(h, "A" + h.sent.length), goSub]) {
      for (const [method, params] of commands) {
        during = navigate;
        const sent = h.sent.length;
        const looked = looks();
        await expect(h.dbg.sendCommand(10, method, params), method).rejects.toMatchObject({ code: "stale_generation", nothingSent: true });
        expect(looks() - looked).toBeLessThanOrEqual(3);
        expect(h.sent.slice(sent).filter((call) => call.method === method && call.params?.["contextId"] === undefined)).toEqual([]);
        during = () => {};
        await expect(h.dbg.sendCommand(10, method, params), method).resolves.toBeDefined();
      }
    }
    during = () => goTo(h, "C");
    await expect(h.dbg.sendCommand(10, "Input.dispatchMouseEvent", { ...press, type: "mouseReleased" })).resolves.toBeDefined();
    during = () => {};
    vi.spyOn(h.humanYield, "openAgentInputWindow").mockImplementationOnce(async () => goTo(h, "D")).mockImplementationOnce(async () => goSub()).mockImplementationOnce(async () => goSub()).mockImplementationOnce(async () => { void h.dbg.handleDebuggerDetach({ tabId: 10 }, "canceled_by_user"); });
    await expect(h.dbg.sendCommand(10, "Input.dispatchMouseEvent", press)).rejects.toMatchObject({ code: "stale_generation", nothingSent: true });
    const before = looks();
    await expect(h.dbg.sendCommand(10, "Input.dispatchMouseEvent", press)).resolves.toBeDefined();
    expect(looks() - before).toBe(2);
    // What ends an input is looked at once, and a person who took the tab is named as the reason.
    await expect(h.dbg.sendCommand(10, "Input.dispatchMouseEvent", { ...press, type: "mouseReleased" })).resolves.toBeDefined();
    expect(looks() - before).toBe(3);
    await expect(h.dbg.sendCommand(10, "Input.dispatchMouseEvent", press)).rejects.toMatchObject({ code: "user_in_control" });
    // The same while the page is looked at, where the look fails too.
    h.humanYield.handBack(10);
    h.dbg.grantUserReconsent(10);
    h.humanYield.recordObservationCompleted(10, "Page.captureScreenshot");
    await h.dbg.attachTab(10);
    // Typing into a frame of another site, while the page around it becomes a payment page.
    emit("Target.attachedToTarget", { sessionId: "s", targetInfo: { targetId: "sub", type: "iframe", url: "https://b.test/" } })();
    goTo(h, "E");
    during = emit("Page.navigatedWithinDocument", { frameId: "main", url: "https://app.example.com/checkout" });
    await expect(h.dbg.sendCommand(10, "Input.insertText", { text: "a" }, "s")).rejects.toMatchObject({ code: "sensitive_surface", nothingSent: true });
    goTo(h, "F");
    during = () => { void h.dbg.handleDebuggerDetach({ tabId: 10 }, "canceled_by_user"); throw new Error("Debugger is not attached"); };
    await expect(h.dbg.sendCommand(10, "Input.dispatchMouseEvent", press)).rejects.toMatchObject({ code: "user_in_control" });
  });

  it("hands over no picture that a navigation overtook, and keeps the wait for a new look", async () => {
    let during = (): void => {};
    const h = makeDebuggerHarness({
      sendCommandImpl: async (_target, method) => {
        if (method === "Page.captureScreenshot" || method === "Page.printToPDF") during();
        return method === "Page.createIsolatedWorld" ? { executionContextId: 1 } : { frameTree: { frame: { id: "main" } }, data: "png" };
      },
    });
    await h.dbg.attachTab(10);
    goTo(h, "A");
    h.humanYield.markMustLookAgain(10);
    during = () => goTo(h, "B");
    await expect(h.dbg.sendCommand(10, "Page.captureScreenshot")).rejects.toMatchObject({ code: "stale_generation" });
    expect(h.humanYield.isMustLookAgain(10)).toBe(true);
    during = () => {};
    await expect(h.dbg.sendCommand(10, "Page.captureScreenshot")).resolves.toMatchObject({ data: "png" });
    expect(h.humanYield.isMustLookAgain(10)).toBe(false);
    // One for the person's own live view is no look of the agent's, and leaves the control bar alone.
    h.humanYield.markMustLookAgain(10);
    const hidden = vi.spyOn(h.humanYield, "setOverlayHiddenForScreenshot");
    const { effect } = parseScriptCall("Page.captureScreenshot", { effect: "read" });
    await expect(h.dbg.sendCommand(10, "Page.captureScreenshot", {}, undefined, undefined, { effect })).resolves.toMatchObject({ data: "png" });
    expect([h.humanYield.isMustLookAgain(10), hidden.mock.calls.length]).toEqual([true, 0]);
    hidden.mockRestore();
    h.humanYield.recordObservationCompleted(10, "Page.captureScreenshot");
    // Nor one from while a person takes the tab, and none is taken once they have it.
    during = () => void h.humanYield.triggerYield(10, "take_over_button");
    for (const method of ["Page.captureScreenshot", "Page.printToPDF"]) {
      await expect(h.dbg.sendCommand(10, method), method).rejects.toMatchObject({ code: "user_in_control" });
      h.humanYield.handBack(10);
      h.humanYield.recordObservationCompleted(10, "Page.captureScreenshot");
    }
    vi.spyOn(h.humanYield, "setOverlayHiddenForScreenshot").mockImplementationOnce(async () => during());
    const sent = h.sent.length;
    await expect(h.dbg.sendCommand(10, "Page.captureScreenshot")).rejects.toMatchObject({ code: "user_in_control" });
    expect(h.sent.slice(sent).some(({ method }) => method === "Page.captureScreenshot")).toBe(false);
  });

  it("keeps the agent off the clipboard and middle clicks, and a person or an older host free", async () => {
    const h = makeDebuggerHarness();
    await h.dbg.attachTab(10);
    const key = (params: Record<string, unknown>) => ["Input.dispatchKeyEvent", { type: "keyDown", ...params }] as const;
    const mouse = (params: Record<string, unknown>) => ["Input.dispatchMouseEvent", { ...press, ...params }] as const;
    const clipboard = [
      key({ key: "c", modifiers: 4 }), key({ key: "V", modifiers: 10 }), key({ type: "rawKeyDown", code: "KeyX", modifiers: 2 }), key({ key: "ㅊ", windowsVirtualKeyCode: 67, modifiers: 2 }),
      key({ key: "Insert", modifiers: 8 }), key({ key: "Insert", modifiers: 2 }), key({ key: "Delete", modifiers: 8 }), key({ key: "a", commands: ["PasteAndMatchStyle"] }), mouse({ button: "middle" }), mouse({ type: "mouseReleased", button: "middle" }), mouse({ buttons: 5 }),
      key({ key: "V", modifiers: 13 }), key({ key: "ㅊ", code: "KeyC", modifiers: 2 }), key({ key: "a", windowsVirtualKeyCode: 86, modifiers: 2 }),
    ];
    for (const [method, params] of clipboard) {
      await expect(h.dbg.sendCommand(10, method, params, undefined, undefined, { actor: "agent" }), JSON.stringify(params)).rejects.toMatchObject({ code: "clipboard_blocked", nothingSent: true });
      for (const terms of [{ actor: "person" as const }, {}]) await expect(h.dbg.sendCommand(10, method, params, undefined, undefined, terms)).resolves.toEqual({});
    }
    // AltGr is Control with Alt, and on another layout the key in the place of C is a different one.
    const typing = [key({ key: "ć", code: "KeyC", windowsVirtualKeyCode: 67, modifiers: 3 }), key({ key: "j", code: "KeyC", modifiers: 2 }), key({ key: "ㅓ", code: "KeyC", windowsVirtualKeyCode: 74, modifiers: 2 })];
    for (const [method, params] of [...typing, key({ key: "c" }), key({ key: "a", modifiers: 4, commands: ["selectAll"] }), key({ key: "Delete" }), key({ type: "keyUp", key: "c", modifiers: 4 }), mouse({})]) {
      await expect(h.dbg.sendCommand(10, method, params, undefined, undefined, { actor: "agent" }), JSON.stringify(params)).resolves.toEqual({});
    }
  });

  it("moves the control bar aside for as long as a hit test runs, and for no other script", async () => {
    const h = makeDebuggerHarness({ isWatched: true, sendCommandImpl: async (_target, method, params) => (params?.["awaitPromise"] === true ? new Promise(() => {}) : method === "Page.createIsolatedWorld" ? { executionContextId: 1 } : { frameTree: { frame: { id: "main" } }, result: { value: { pageKind: null, targetKind: null, hasSecretInputs: false } } }) });
    await h.dbg.attachTab(10);
    // Right after a navigation, too, when the bar is only being put up.
    h.humanYield.resetOverlayForNavigation(10);
    for (const effect of ["read", "hit_test"] as const) {
      const before = h.sent.length;
      await h.dbg.sendCommand(10, "Runtime.callFunctionOn", { functionDeclaration: "f" }, undefined, undefined, { effect });
      const steps = h.sent.slice(before).map(({ method, params }) => params?.["expression"] ?? method).filter((step) => /callFunctionOn|OverlayMode/u.test(String(step)));
      expect(steps).toEqual(effect === "read" ? ["Runtime.callFunctionOn"] : [OVERLAY_ASIDE_SCRIPT, "Runtime.callFunctionOn", OVERLAY_RESTORE_SCRIPT]);
    }
  });

  it("answers Page.bringToFront without touching the tab, once the usual checks pass", async () => {
    const h = makeDebuggerHarness();
    await expect(h.dbg.sendCommand(10, "Page.bringToFront")).resolves.toEqual({});
    expect(h.sent.some(({ method }) => method === "Page.bringToFront")).toBe(false);
    await h.humanYield.triggerYield(10, "take_over_button");
    await expect(h.dbg.sendCommand(10, "Page.bringToFront")).rejects.toMatchObject({ code: "user_in_control" });
  });

  it("takes a tab back twice, and after a third loss only when the agent acts again", async () => {
    const h = makeDebuggerHarness();
    await h.dbg.attachTab(10);
    const lose = async () => {
      const handled = h.dbg.handleDebuggerDetach({ tabId: 10 }, "target_closed");
      await h.clock.advanceAsync(1_000);
      await handled;
    };
    await lose();
    await lose();
    expect(h.dbg.isAttached(10)).toBe(true);
    h.humanYield.recordObservationCompleted(10, "Page.captureScreenshot");
    await lose();
    expect([h.dbg.isAttached(10), h.dbg.getTabState(10), h.humanYield.isMustLookAgain(10)]).toEqual([false, "detached_idle", true]);
    await h.dbg.sendCommand(10, "Page.getLayoutMetrics");
    await h.clock.advanceAsync(10_000);
    await lose();
    expect(h.dbg.isAttached(10)).toBe(true);
  });
});

describe("A tab that is lost again while it is being taken back, or found after a restart", () => {
  /** A tab whose next attachment stops at Page.enable until it is released. */
  const makeHeld = () => {
    let hold: Promise<void> | undefined;
    const h = makeDebuggerHarness({
      drivenTabs: new Set([10]),
      sendCommandImpl: async (_target, method) => {
        if (method === "Page.enable") await hold;
        return method === "Page.createIsolatedWorld" ? { executionContextId: 1 } : { frameTree: { frame: { id: "main" } } };
      },
    });
    const holdNext = (): (() => void) => {
      let release = (): void => {};
      hold = new Promise((resolve) => { release = () => { hold = undefined; resolve(); }; });
      return release;
    };
    const settle = async (): Promise<void> => { for (let step = 0; step < 20; step += 1) await h.clock.advanceAsync(100); };
    return { ...h, holdNext, settle, lose: (reason: "target_closed" | "replaced_with_devtools" | "canceled_by_user" = "target_closed") => h.dbg.handleDebuggerDetach({ tabId: 10 }, reason) };
  };

  it("leaves the tab alone when a third loss overtakes a reattach, and does not say the person took it", async () => {
    const h = makeHeld();
    await h.dbg.attachTab(10);
    const first = h.lose();
    await h.clock.advanceAsync(1_000);
    await first;
    const release = h.holdNext();
    const second = h.lose();
    await h.clock.advanceAsync(60);
    await h.lose();
    release();
    await h.settle();
    await second;
    expect([h.dbg.isAttached(10), h.dbg.getTabState(10)]).toEqual([false, "detached_idle"]);
  });

  it("lets a command that waited take the tab back after a third loss, and keeps that attachment", async () => {
    const h = makeHeld();
    await h.dbg.attachTab(10);
    void h.lose();
    await h.settle();
    const release = h.holdNext();
    void h.lose();
    await h.clock.advanceAsync(60);
    const waiting = h.dbg.sendCommand(10, "Page.getLayoutMetrics");
    await h.clock.advanceAsync(1);
    await h.lose();
    const detached = h.detachSpy.mock.calls.length;
    release();
    await h.settle();
    await expect(waiting).resolves.toBeDefined();
    expect([h.dbg.isAttached(10), h.detachSpy.mock.calls.length]).toEqual([true, detached]);
  });

  it("attaches once when a command or an attach request arrives right after a loss", async () => {
    const h = makeHeld();
    await h.dbg.attachTab(10);
    for (const ask of [() => h.dbg.sendCommand(10, "Page.getLayoutMetrics"), () => h.dbg.attachTab(10)]) {
      h.attachSpy.mockClear();
      const lost = h.lose();
      const asked = ask();
      await h.settle();
      await Promise.all([lost, asked]);
      expect([h.attachSpy.mock.calls.length, h.dbg.getTabState(10)]).toEqual([1, "attached"]);
    }
  });

  it("does not take a tab back that was let go meanwhile, and lets the next command do it after a new look", async () => {
    for (const [letGoDuring, sendsNext] of (["wait", "attach", "setup", "release"] as const).flatMap((during) => [[during, false], [during, true]] as const)) {
      const h = makeHeld();
      await h.dbg.attachTab(10);
      h.humanYield.recordObservationCompleted(10, "Page.captureScreenshot");
      h.attachSpy.mockClear();
      let attached = (): void => {};
      if (letGoDuring === "attach") h.attachSpy.mockImplementationOnce(() => new Promise((resolve) => { attached = resolve; }));
      const release = letGoDuring === "setup" ? h.holdNext() : () => {};
      if (letGoDuring === "release") vi.spyOn(h.humanYield, "removeOverlay").mockImplementationOnce(async () => { void h.lose(); });
      else void h.lose();
      await h.clock.advanceAsync(letGoDuring === "wait" || letGoDuring === "release" ? 10 : 60);
      await (letGoDuring === "wait" ? h.dbg.detachAll() : h.dbg.detachTab(10));
      const next = sendsNext ? h.dbg.sendCommand(10, "Page.getLayoutMetrics") : Promise.resolve({});
      attached();
      release();
      await h.settle();
      await expect(next, letGoDuring).resolves.toBeDefined();
      expect([h.dbg.isAttached(10), h.dbg.getTabState(10), h.humanYield.isMustLookAgain(10)], letGoDuring).toEqual([sendsNext, sendsNext ? "attached" : "detached_idle", true]);
    }
  });

  it("leaves the newer attachment alone when an attempt still busy with another extension's frames ends", async () => {
    let refusals = 0;
    let restored = Promise.resolve();
    const attachImpl = async () => { if (refusals-- > 0) throw new Error("Cannot access a chrome-extension:// URL of different extension"); };
    const h = makeDebuggerHarness({ drivenTabs: new Set([10]), attachImpl, mitigateImpl: async () => 1, restoreImpl: () => restored });
    await h.dbg.attachTab(10);
    refusals = 1;
    let release = (): void => {};
    restored = new Promise((resolve) => { release = resolve; });
    for (let loss = 0; loss < 2; loss += 1) {
      void h.dbg.handleDebuggerDetach({ tabId: 10 }, "target_closed");
      for (let step = 0; step < 4; step += 1) await h.clock.advanceAsync(50);
    }
    release();
    await h.clock.advanceAsync(50);
    expect([h.dbg.isAttached(10), h.detachSpy.mock.calls.length]).toEqual([true, 0]);
  });

  it("gives up a command, and so lets the tab go, when a page never lets it be taken back", async () => {
    const h = makeHeld();
    await h.dbg.attachTab(10);
    h.holdNext();
    void h.lose();
    await h.clock.advanceAsync(60);
    const waiting = expect(h.dbg.sendCommand(10, "Page.getLayoutMetrics")).rejects.toMatchObject({ code: "timeout", nothingSent: true });
    const letGo = h.dbg.detachTab(10);
    for (let step = 0; step < 11; step += 1) await h.clock.advanceAsync(1_000);
    await Promise.all([waiting, letGo]);
    expect(h.dbg.isAttached(10)).toBe(false);
  });

  it("stops taking a tab back once DevTools opens or a protected page shows, and records a cancel before it is told", async () => {
    const h = makeHeld();
    await h.dbg.attachTab(10);
    const release = h.holdNext();
    void h.lose();
    await h.clock.advanceAsync(60);
    const waiting = expect(h.dbg.sendCommand(10, "Page.getLayoutMetrics")).rejects.toMatchObject({ code: "devtools_open", nothingSent: true });
    await h.lose("replaced_with_devtools");
    h.attachSpy.mockClear();
    release();
    await h.settle();
    await waiting;
    expect([h.attachSpy.mock.calls.length, h.dbg.getTabState(10)]).toEqual([0, "devtools_open"]);

    for (const isAttaching of [false, true]) {
      const pdf = makeHeld();
      await pdf.dbg.attachTab(10);
      pdf.attachSpy.mockClear();
      const show = () => pdf.dbg.handleTabUrlChanged(10, makeTab(10, "https://app.example.com/a"), "application/pdf");
      if (isAttaching) pdf.attachSpy.mockImplementationOnce(show);
      void pdf.lose();
      await pdf.clock.advanceAsync(10);
      if (!isAttaching) await show();
      await pdf.settle();
      expect([pdf.attachSpy.mock.calls.length, pdf.detachSpy.mock.calls.length, pdf.dbg.isAttached(10), pdf.dbg.getTabState(10)]).toEqual([Number(isAttaching), Number(isAttaching), false, "withheld"]);
    }

    const canceled = makeHeld();
    await canceled.dbg.attachTab(10);
    void canceled.lose();
    await canceled.settle();
    await canceled.lose("canceled_by_user");
    // Attached, lost, attached again, cancelled: an update waits for the second and the last.
    expect(canceled.whenAttachedChanged).toEqual([[[], false], [[], true], [[], true], [[10], false]]);
  });

  it("holds the live frames of a page the network guard blocked, and of a payment page found after a restart", async () => {
    let blocks = false;
    const frame = (h: ReturnType<typeof makeDebuggerHarness>) => {
      h.events.length = 0;
      h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.screencastFrame", {});
      return h.events.length;
    };
    const guarded = makeDebuggerHarness({ onCdpNetworkInspect: () => blocks });
    await guarded.dbg.attachTab(10);
    expect(frame(guarded)).toBe(1);
    blocks = true;
    guarded.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", { frame: { id: "main", url: "https://app.example.com/" } });
    blocks = false;
    guarded.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.navigatedWithinDocument", { frameId: "main", url: "https://app.example.com/b" });
    expect(frame(guarded)).toBe(0);
    // A blocked frame inside the page is in the picture too, until the page itself is replaced.
    const go = (parentId?: string) => guarded.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", { frame: { id: parentId ? "sub" : "main", ...(parentId ? { parentId } : {}), url: "https://app.example.com/" } });
    const seen: number[] = [];
    for (const [isBlocked, parentId] of [[false], [true, "main"], [false, "main"], [false]] as const) {
      blocks = isBlocked;
      go(parentId);
      blocks = false;
      seen.push(frame(guarded));
    }
    expect(seen).toEqual([1, 0, 0, 1]);

    const target = { id: "t", type: "page", attached: true, tabId: 10, title: "", url: "" };
    const found = makeDebuggerHarness({ targets: [target], tabs: new Map([[10, { ...makeTab(10, "https://app.example.com/checkout"), pendingUrl: "https://app.example.com/cart" }]]) });
    const adopting = found.dbg.reconcileOrphanAttachments(new Set([10]), () => true, 0);
    await found.clock.advanceAsync(2_000);
    expect((await adopting).adopted).toEqual([10]);
    expect(frame(found)).toBe(0);
  });
});

describe("Dialogs and late commands of an attached tab", () => {
  it("lets live frames out only while the agent has the tab on an ordinary page, and what the browser says in our own words", async () => {
    const h = makeDebuggerHarness();
    const passes = () => {
      h.events.length = 0;
      h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.screencastFrame", {});
      said("Mixed Content: The page at 'https://app.example.com/' was loaded over HTTPS, but requested an insecure image 'http://a.example/'.");
      return h.events;
    };
    let time = h.clock.wallNow();
    const said = (text: string, { at = ++time, url = "https://app.example.com/x?key=s3cr3t" } = {}) => {
      h.frames.length = 0;
      h.dbg.handleDebuggerEvent({ tabId: 10 }, "Log.entryAdded", { entry: { source: "security", level: "error", timestamp: at, text, url, args: [{ value: "s3cr3t" }] } });
      return h.frames[0]?.params["entry"];
    };
    const both = ["Page.screencastFrame", "Log.entryAdded"];
    const goTo = (path: string) => h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", { frame: { id: "main", url: "https://app.example.com" + path } });
    expect(passes()).toEqual([]);
    await h.dbg.attachTab(10);
    expect(passes()).toEqual(both);
    goTo("/checkout");
    expect(passes()).toEqual([]);
    goTo("/cart");
    expect(passes()).toEqual(both);
    h.dbg.rehydrateWithheldTabs([10]);
    expect(passes()).toEqual([]);
    await h.dbg.detachTab(10);
    h.dbg.clearTab(10);
    await h.dbg.attachTab(10);
    expect(passes()).toEqual(both);
    const entry = (text: string) => ({ level: "error", timestamp: time, text });
    const cors = "Access to fetch at 'https://me:s3cr3t@api.example/s3cr3t?token=s3cr3t' (redirected from 'https://app.example.com/s3cr3t') from origin 'https://app.example.com' has been blocked by CORS policy: No 'Access-Control-Allow-Origin' header is present on the requested resource.";
    const policy = "Loading the image 'https://img.example/s3cr3t' violates the following Content Security Policy directive: \"img-src 'nonce-s3cr3t'\". The action has been blocked.";
    expect(said(cors)).toEqual(entry("CORS blocked a request to api.example. The answer has no Access-Control-Allow-Origin header."));
    expect(said(policy)).toEqual(entry("Content Security Policy img-src blocked img.example."));
    expect(said(policy + " The policy is report-only, so the violation has been logged.")).toEqual(entry("Content Security Policy img-src would block img.example."));
    expect(said("Applying inline style violates the following Content Security Policy directive 'style-src s3cr3t'.")).toEqual(entry("Content Security Policy style-src blocked something in the page."));
    expect(said("Evaluating a string as JavaScript violates the following Content Security Policy directive because 'unsafe-eval' is not an allowed source of script: \"script-src s3cr3t\".")).toEqual(entry("Content Security Policy script-src blocked something in the page."));
    expect(said(policy.replace("img-src", "s-cr-t"))).toBeUndefined();
    // Of a frame of another site only that there was something.
    expect(said(policy, { url: "https://login.example.com/x" })).toEqual({ timestamp: time });
    for (const text of ['The specified value "s3cr3t" cannot be parsed.', "Blocked setting the 'session=s3cr3t' cookie from a '<meta>' tag", "Access to " + "a-".repeat(200_000)]) expect(said(text)).toBeUndefined();
    // Chrome repeats what it kept. What is from before the agent had the tab, or of a payment page, stays here.
    expect(said(cors, { url: "https://app.example.com/pay" })).toBeUndefined();
    goTo("/checkout");
    const before = h.clock.wallNow();
    await h.clock.advanceAsync(5);
    goTo("/cart");
    time = h.clock.wallNow();
    expect(said(cors, { at: before })).toBeUndefined();
    expect(said(cors)).toBeDefined();
    // The same again only after a while, and nothing that Chrome repeats before a page comes back from the cache.
    expect(said(cors)).toBeUndefined();
    time += 1_000;
    expect(said(cors)).toBeDefined();
    const shown = time;
    goTo("/next");
    expect(said(cors, { at: shown })).toBeUndefined();
    // One that was not shown does not stand in for the page's own.
    expect(said(policy, { url: "https://cdn.example/app.js" })).toEqual({ timestamp: time });
    expect(said(policy)).toBeDefined();
    // A tab the agent opened tells what was before, unless somebody looked at it.
    for (const [looked, isTold] of [[0, true], [1, false]] as const) {
      await h.dbg.detachTab(10);
      h.humanYield.frames.openedByAgent(10);
      h.tabs.set(10, { ...makeTab(10, "https://app.example.com/"), active: false, lastAccessed: h.clock.wallNow() + looked });
      await h.dbg.attachTab(10);
      expect(said(cors, { at: 5 }) !== undefined).toBe(isTold);
    }
    // The same when the tab was there before the agent took it.
    await h.dbg.detachTab(10);
    h.tabs.set(10, makeTab(10, "https://app.example.com/checkout"));
    await h.dbg.attachTab(10);
    expect(passes()).toEqual([]);
    goTo("/cart");
    const taken = h.humanYield.triggerYield(10, "trusted_click");
    expect(passes()).toEqual([]);
    await taken;
  });

  const dialog = (h: ReturnType<typeof makeDebuggerHarness>, step: "Opening" | "Closed", url = "https://app.example.com/") =>
    h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.javascriptDialog" + step, { type: "confirm", url });

  it("keeps a tab whose page asks something, and forgets only the answered question", async () => {
    const h = makeDebuggerHarness();
    await h.dbg.attachTab(10);
    for (const step of ["Opening", "Opening", "Closed"] as const) dialog(h, step);
    expect(h.dbg.getPendingDialogs(10).map(({ dialogSeq }) => dialogSeq)).toEqual([2]);
    await h.dbg.notifyTurnEnded([10]);
    await h.clock.advanceAsync(30_000);
    expect(h.dbg.isAttached(10)).toBe(true);
    dialog(h, "Closed");
    await h.dbg.notifyTurnEnded([10]);
    expect(h.dbg.isAttached(10)).toBe(false);
  });

  it("answers only the question it was asked for, and none of a payment or authorization page", async () => {
    const h = makeDebuggerHarness();
    await h.dbg.attachTab(10);
    const answer = () => h.dbg.sendCommand(10, "Page.handleJavaScriptDialog", { accept: true });
    dialog(h, "Opening");
    const late = answer();
    dialog(h, "Closed");
    dialog(h, "Opening");
    await expect(late).rejects.toMatchObject({ message: expect.stringContaining("No dialog is showing"), nothingSent: true });
    await answer();
    dialog(h, "Closed");
    dialog(h, "Opening", "https://id.example.com/sign?client_id=a&response_type=code");
    await expect(answer()).rejects.toMatchObject({ code: "sensitive_surface" });
    h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", { frame: { id: "main", url: "https://app.example.com/order/12" } });
    h.tabs.set(10, { ...makeTab(10, "https://app.example.com/order/12"), title: "Checkout" });
    await expect(answer()).rejects.toMatchObject({ code: "sensitive_surface" });
    expect(h.sent.filter(({ method }) => method === "Page.handleJavaScriptDialog")).toHaveLength(1);
  });

  it("never sends a command whose time ran out, whose host went away or whose tab was let go while it waited", async () => {
    let answer: (() => void) | undefined;
    const h = makeDebuggerHarness({
      sendCommandImpl: async (_target, method) => {
        if (method === "Network.getCookies") await new Promise<void>((resolve) => { answer = resolve; });
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
        return {};
      },
    });
    for (const [code, end] of [
      ["timeout", () => h.clock.advanceAsync(1_000)],
      ["disconnected", () => h.dbg.dropHostCommands()],
      ["disconnected", () => { dialog(h, "Opening"); return h.dbg.detachTab(10); }],
    ] as const) {
      await h.dbg.attachTab(10);
      const slow = h.dbg.sendCommand(10, "Network.getCookies", {}, undefined, 60_000);
      const refused = expect(h.dbg.sendCommand(10, "Input.insertText", { text: "x" }, undefined, 1_000)).rejects.toMatchObject({ code, nothingSent: true });
      await vi.waitFor(() => expect(answer).toBeDefined());
      await end();
      answer?.();
      answer = undefined;
      await slow;
      await refused;
    }
    expect(h.sent.filter(({ method }) => method === "Input.insertText")).toEqual([]);
  });
});

describe("C4 Round-1 Regressions: P0 #2 (self-contained executeScript + partial mutation restore)", () => {
  it("serializes injectable hide/restore helpers with zero outer closure references", () => {
    const makeFakeIframe = (src: string): MinimalIframeElement => {
      const attrs = new Map<string, string>();
      return {
        src,
        getAttribute: (n) => attrs.get(n) ?? null,
        setAttribute: (n, v) => {
          attrs.set(n, v);
        },
        removeAttribute: (n) => {
          attrs.delete(n);
        },
        hasAttribute: (n) => attrs.has(n),
      };
    };

    const foreign = makeFakeIframe(`chrome-extension://${FOREIGN_EXT_ID}/overlay.html`);
    const own = makeFakeIframe(`chrome-extension://${OWN_EXT_ID}/ui.html`);
    const web = makeFakeIframe("https://widget.example.com/");
    const fakeDoc = {
      querySelectorAll: (sel: string) =>
        sel.includes("data-goat2-had-srcdoc") ? [foreign] : [foreign, own, web],
    };

    // Simulate Chrome MV3 scripting.executeScript serialization in a completely clean Function scope
    const runHide = new Function(
      "document",
      "ownId",
      `return (${injectableHideForeignExtensionIframes.toString()})(ownId);`,
    ) as (doc: unknown, ownId: string) => number;
    const runRestore = new Function(
      "document",
      `return (${injectableRestoreForeignExtensionIframes.toString()})();`,
    ) as (doc: unknown) => number;

    expect(runHide(fakeDoc, OWN_EXT_ID)).toBe(1);
    expect(foreign.getAttribute("srcdoc")).toBe("");
    expect(own.hasAttribute("srcdoc")).toBe(false);
    expect(web.hasAttribute("srcdoc")).toBe(false);

    expect(runRestore(fakeDoc)).toBe(1);
    expect(foreign.hasAttribute("srcdoc")).toBe(false);
  });

  it("invokes restoreForeignExtensionIframes in finally even if mitigate throws mid-mutation", async () => {
    const h = makeDebuggerHarness({
      drivenTabs: new Set([10]),
      attachImpl: async () => {
        throw new Error("Cannot access a chrome-extension:// URL of different extension");
      },
      mitigateImpl: async () => {
        throw new Error("partial DOM error");
      },
      restoreImpl: async () => {},
    });

    await expect(h.dbg.attachTab(10)).rejects.toMatchObject({
      code: "foreign_extension_conflict",
      nothingSent: true,
    });
    expect(h.restoreSpy).toHaveBeenCalledTimes(1);
  });
});

describe("C4 Round-1 Regressions: P0 #3 (extensionless PDF stays withheld across tabs.onUpdated + pendingUrl)", () => {
  it("keeps extensionless PDF withheld on subsequent tabs.onUpdated for the same URL and handles pendingUrl", async () => {
    const pdfUrl = "https://app.example.com/render?id=99";
    const h = makeDebuggerHarness({
      drivenTabs: new Set([10]),
      tabs: new Map([[10, makeTab(10, pdfUrl)]]),
    });
    await h.dbg.attachTab(10);

    // Extensionless PDF document response puts tab into withheld
    h.dbg.handleDebuggerEvent({ tabId: 10 }, "Network.responseReceived", {
      type: "Document",
      response: { url: pdfUrl, mimeType: "application/pdf" },
    });
    await h.clock.advanceAsync(0);
    expect(h.dbg.getTabState(10)).toBe("withheld");
    h.attachSpy.mockClear();

    // Subsequent tabs.onUpdated (e.g. status: "complete") for the SAME URL MUST NOT re-attach!
    await h.dbg.handleTabUrlChanged(10, makeTab(10, pdfUrl));
    expect(h.dbg.getTabState(10)).toBe("withheld");
    expect(h.attachSpy).not.toHaveBeenCalled();

    // Navigating to a DIFFERENT normal https:// URL auto-reattaches
    const nextTab = makeTab(10, "https://app.example.com/home");
    h.tabs.set(10, nextTab);
    await h.dbg.handleTabUrlChanged(10, nextTab);
    expect(h.dbg.getTabState(10)).toBe("attached");
    expect(h.attachSpy).toHaveBeenCalledTimes(1);

    // pendingUrl targeting chrome://settings puts tab into withheld even while url is still https://
    const pendingInternal = makeTab(10, "https://app.example.com/home", "chrome://settings");
    h.tabs.set(10, pendingInternal);
    await h.dbg.handleTabUrlChanged(10, pendingInternal);
    expect(h.dbg.getTabState(10)).toBe("withheld");
  });
});

describe("C4 Round-1 Regressions: P0 #4 (Vault bypasses, NaN ttlMs, lifecycle revocations)", () => {
  it("blocks Fetch.continueRequest / Network.continueInterceptedRequest, rejects NaN ttlMs, and revokes on detach/devtools/navigation", async () => {
    const clock = new FakeClock();
    const gate = new VaultPermissionGate(clock);

    // NaN / Infinity / non-positive ttlMs rejected fail-closed
    for (const badTtl of [Number.NaN, Number.POSITIVE_INFINITY, -1, 0]) {
      expect(() =>
        gate.grantSession({
          sessionId: "s-bad",
          tabId: 10,
          origin: "https://app.example.com",
          ownerAuthorized: true,
          ttlMs: badTtl,
        }),
      ).toThrow(/ttlMs/iu);
    }

    const h = makeDebuggerHarness({ vaultGate: gate });
    await h.dbg.attachTab(10);

    // Fetch.continueRequest & nested vaultSecretRef blocked without grant
    await expect(
      h.dbg.sendCommand(10, "Fetch.continueRequest", {
        requestId: "r1",
        headers: [{ name: "Authorization", value: "Bearer leak" }],
      }),
    ).rejects.toMatchObject({ code: "vault_permission_denied", nothingSent: true });
    await expect(
      h.dbg.sendCommand(10, "Runtime.evaluate", {
        expression: "1",
        meta: { nested: { vaultSecretRef: "secret-1" } },
      }),
    ).rejects.toMatchObject({ code: "vault_permission_denied", nothingSent: true });

    // Grant revokes on detachTab
    gate.grantSession({ sessionId: "s1", tabId: 10, origin: "https://app.example.com", ownerAuthorized: true });
    await h.dbg.detachTab(10);
    expect(gate.activeGrantCount()).toBe(0);

    // Grant revokes on replaced_with_devtools
    await h.dbg.attachTab(10);
    gate.grantSession({ sessionId: "s2", tabId: 10, origin: "https://app.example.com", ownerAuthorized: true });
    await h.dbg.handleDebuggerDetach({ tabId: 10 }, "replaced_with_devtools");
    expect(gate.activeGrantCount()).toBe(0);

    // Grant revokes on non-driven tab origin drift via handleTabUrlChanged
    gate.grantSession({ sessionId: "s3", tabId: 10, origin: "https://app.example.com", ownerAuthorized: true });
    await h.dbg.handleTabUrlChanged(10, makeTab(10, "https://other.example.com/"));
    expect(gate.activeGrantCount()).toBe(0);
  });
});

describe("C4 Round-1 Regressions: P1 #5, #6, #7, #8", () => {
  it("P1 #5: user cancel arriving during rearmAttachedDomains rejects attachTab with user_in_control and detaches", async () => {
    let releasePageEnable: () => void = () => {};
    let pageEnableStarted: () => void = () => {};
    const started = new Promise<void>((r) => {
      pageEnableStarted = r;
    });
    const h = makeDebuggerHarness({
      sendCommandImpl: async (_t, method) => {
        if (method === "Page.enable") {
          pageEnableStarted();
          await new Promise<void>((r) => {
            releasePageEnable = r;
          });
        }
        return {};
      },
    });

    const attaching = h.dbg.attachTab(10).catch((e: unknown) => e);
    await started;
    await h.dbg.handleDebuggerDetach({ tabId: 10 }, "canceled_by_user");
    releasePageEnable();
    const err = await attaching;

    expect(err).toMatchObject({ code: "user_in_control" });
    expect(h.dbg.isAttached(10)).toBe(false);
    expect(h.dbg.getTabState(10)).toBe("user_in_control");
  });

  it("P1 #6: SW restart orphan recovery refuses to adopt tracked tabs on SSRF/metadata or GOAT self-origin URLs", async () => {
    for (const blockedUrl of [
      "http://169.254.169.254/latest/meta-data/",
      "http://127.0.0.1:3873/",
      "https://app.trygoat.ai/threads",
    ]) {
      const h = makeDebuggerHarness({
        tabs: new Map([[10, makeTab(10, blockedUrl)]]),
        targets: [
          { id: "t10", type: "page", attached: true, tabId: 10, extensionId: OWN_EXT_ID, title: "Blocked", url: blockedUrl },
        ],
      });

      const res = await h.dbg.reconcileOrphanAttachments(new Set([10]), () => true, 0);
      expect(res.adopted, blockedUrl).toEqual([]);
      expect(res.detached, blockedUrl).toEqual([10]);
      expect(h.dbg.isAttached(10), blockedUrl).toBe(false);
    }
  });

  it("P1 #7: correlated download from an unarmed tab is NOT misattributed to another tab's guard window", async () => {
    const { mgr, suggested, download } = makeDownloadGuard();
    // Only Tab 20 is armed; Tab 10 is NOT armed
    await mgr.armDownloadGuard(20, "tab-twenty", 30_000);
    mgr.recordCdpDownloadWillBegin({ tabId: 10, url: "https://a.example/file.csv", suggestedFilename: "file.csv" });
    download(500, "https://a.example/file.csv", "file.csv");
    // Must NOT isolate into tab-twenty!
    expect(suggested).toEqual([undefined]);
  });

  it("P1 #8: normal sidePanel and app-mode popup opens do not coalesce across windows, and popup URL uses manifest default_popup", async () => {
    let releaseSidePanel: () => void = () => {};
    const { api, openSidePanel } = makePanelApi();
    openSidePanel.mockImplementationOnce(() => new Promise((resolve) => { releaseSidePanel = resolve; }));
    const mgr = new AppModePopupFallbackManager(api);
    const pNormal = mgr.openForWindow(1);
    const pApp = mgr.openForWindow(2);
    expect(await pApp).toEqual({ mode: "popup_created", windowId: 100 });
    releaseSidePanel();
    expect(await pNormal).toEqual({ mode: "side_panel", windowId: 1 });

    // Manifest-driven popup path (matches dist/ bundle where default_popup is "popup.html")
    const fakeGlobal = {
      windows: { get: async () => ({ id: 1, focused: true, incognito: false }) },
      runtime: {
        id: OWN_EXT_ID,
        getManifest: () => ({ version: "0.1.0", name: "GOAT", action: { default_popup: "popup.html" } }),
        getURL: (p: string) => `chrome-extension://${OWN_EXT_ID}/${p}`,
      },
    } as unknown as ChromeGlobalApi;
    expect(buildPanelFallbackApi(fakeGlobal).getPopupUrl()).toBe(`chrome-extension://${OWN_EXT_ID}/popup.html`);
  });
});
