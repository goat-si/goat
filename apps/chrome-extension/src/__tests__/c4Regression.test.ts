import { describe, expect, it, vi } from "vitest";
import { buildPanelFallbackApi } from "../backgroundAdapters.ts";
import { DebuggerManager, type DebuggerChromeApi } from "../debugger.ts";
import { DownloadGuardManager, type DownloadsChromeApi } from "../downloads.ts";
import {
  injectableHideForeignExtensionIframes,
  injectableRestoreForeignExtensionIframes,
  type MinimalIframeElement,
} from "../extensionOriginBarrier.ts";
import { HumanYieldManager } from "../humanYield.ts";
import { AppModePopupFallbackManager, type PanelFallbackChromeApi } from "../uiPanelFallback.ts";
import { UrlGuard } from "../urlGuard.ts";
import { VaultPermissionGate } from "../vaultPermissionGate.ts";
import { FakeClock } from "./testHelpers.ts";

const OWN_EXT_ID = "abcdefghijklmnopabcdefghijklmnop";
const FOREIGN_EXT_ID = "ponmlkjihgfedcbaponmlkjihgfedcba";

function makeTab(id: number, url: string, pendingUrl?: string): chrome.tabs.Tab {
  return {
    id,
    windowId: 1,
    url,
    ...(pendingUrl !== undefined ? { pendingUrl } : {}),
    title: `Tab ${id}`,
    active: true,
    pinned: false,
    incognito: false,
    discarded: false,
  };
}

function makeDebuggerHarness(options: {
  readonly tabs?: Map<number, chrome.tabs.Tab>;
  readonly targets?: ChromeDebuggerTargetInfo[];
  readonly drivenTabs?: Set<number>;
  readonly vaultGate?: VaultPermissionGate;
  readonly attachImpl?: () => Promise<void>;
  readonly mitigateImpl?: (tabId: number) => Promise<number>;
  readonly restoreImpl?: (tabId: number) => Promise<void>;
  readonly sendCommandImpl?: (target: ChromeDebuggee, method: string, params?: Record<string, unknown>) => Promise<Record<string, unknown>>;
} = {}) {
  const clock = new FakeClock();
  const urlGuard = new UrlGuard();
  const tabs = options.tabs ?? new Map<number, chrome.tabs.Tab>([[10, makeTab(10, "https://app.example.com/")]]);
  const sent: Array<{ target: ChromeDebuggee; method: string; params?: Record<string, unknown> }> = [];
  const events: string[] = [];
  const attachSpy = vi.fn(async () => {
    if (options.attachImpl) await options.attachImpl();
  });
  const detachSpy = vi.fn(async () => {});
  const restoreSpy = options.restoreImpl ? vi.fn(options.restoreImpl) : undefined;

  const api: DebuggerChromeApi = {
    attach: attachSpy,
    detach: detachSpy,
    sendCommand: vi.fn(async (target, method, params) => {
      sent.push({ target, method, ...(params !== undefined ? { params } : {}) });
      if (options.sendCommandImpl) return options.sendCommandImpl(target, method, params);
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
      return {};
    }),
    getTargets: async () => options.targets ?? [],
    getTab: async (id) => tabs.get(id) ?? null,
    getWindow: async () => ({ id: 1, focused: true, incognito: false, state: "normal" }),
    isAllowedFileSchemeAccess: async () => false,
    getExtensionId: () => OWN_EXT_ID,
    ...(options.drivenTabs ? { isDrivenTab: (id: number) => options.drivenTabs?.has(id) === true } : {}),
    ...(options.mitigateImpl ? { mitigateForeignExtensionIframes: options.mitigateImpl } : {}),
    ...(restoreSpy ? { restoreForeignExtensionIframes: restoreSpy } : {}),
  };

  let dbg: DebuggerManager;
  const humanYield = new HumanYieldManager(
    {
      emitYield: () => {},
      emitResume: () => {},
      detachTabOnYield: async (id) => {
        await dbg.detachTab(id);
      },
    },
    clock,
  );
  dbg = new DebuggerManager(
    api,
    urlGuard,
    humanYield,
    {
      emitCdpEvent: ({ method }) => events.push(method),
      emitCdpDetach: () => {},
      emitHumanYield: () => {},
      emitTabRemoved: () => {},
    },
    clock,
    options.vaultGate,
  );

  return { dbg, clock, tabs, sent, events, attachSpy, detachSpy, restoreSpy, humanYield, urlGuard };
}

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
        method === "Page.getNavigationHistory" ? { currentIndex: 0, entries } : method === "Page.createIsolatedWorld" ? { executionContextId: 1 } : { frameTree: { frame: { id: "main" } } },
    });
    await h.dbg.attachTab(10);
    const went = () => h.sent.filter(({ method }) => method === "Page.navigateToHistoryEntry").map(({ params }) => params?.["entryId"]);
    for (const entryId of [1, 2, 3, 4, 99, "0", undefined]) {
      await expect(h.dbg.sendCommand(10, "Page.navigateToHistoryEntry", { entryId }), String(entryId)).rejects.toMatchObject({ code: "restricted_url", nothingSent: true });
    }
    expect(went()).toEqual([]);
    await h.dbg.sendCommand(10, "Page.navigateToHistoryEntry", { entryId: 0 });
    expect(went()).toEqual([0]);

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

describe("Dialogs and late commands of an attached tab", () => {
  it("lets live frames out only while the agent has the tab on an ordinary page, and never a log entry", async () => {
    const h = makeDebuggerHarness();
    const passes = () => {
      h.events.length = 0;
      for (const method of ["Page.screencastFrame", "Log.entryAdded"]) h.dbg.handleDebuggerEvent({ tabId: 10 }, method, {});
      return h.events;
    };
    const goTo = (path: string) => h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", { frame: { id: "main", url: "https://app.example.com" + path } });
    expect(passes()).toEqual([]);
    await h.dbg.attachTab(10);
    expect(passes()).toEqual(["Page.screencastFrame"]);
    goTo("/checkout");
    expect(passes()).toEqual([]);
    goTo("/cart");
    expect(passes()).toEqual(["Page.screencastFrame"]);
    h.dbg.rehydrateWithheldTabs([10]);
    expect(passes()).toEqual([]);
    await h.dbg.detachTab(10);
    h.dbg.clearTab(10);
    await h.dbg.attachTab(10);
    expect(passes()).toEqual(["Page.screencastFrame"]);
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

  it("P1 #6: SW restart orphan recovery refuses to adopt tracked tabs on SSRF/blocked URLs", async () => {
    const h = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "http://127.0.0.1:8080/internal")]]),
      targets: [
        { id: "t10", type: "page", attached: true, tabId: 10, extensionId: OWN_EXT_ID, title: "SSRF", url: "http://127.0.0.1:8080/internal" },
      ],
    });

    const res = await h.dbg.reconcileOrphanAttachments(new Set([10]), () => true, 0);
    expect(res.adopted).toEqual([]);
    expect(res.detached).toEqual([10]);
    expect(h.dbg.isAttached(10)).toBe(false);
  });

  it("P1 #7: correlated download from an unarmed tab is NOT misattributed to another tab's guard window", async () => {
    const clock = new FakeClock();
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
      removeDeterminingFilenameListener: () => {},
      addChangedListener: () => {},
      removeChangedListener: () => {},
      addCreatedListener: (fn) => {
        listeners.created = fn;
      },
      removeCreatedListener: () => {},
    };
    const mgr = new DownloadGuardManager(api, () => {}, clock);
    // Only Tab 20 is armed; Tab 10 is NOT armed
    await mgr.armDownloadGuard(20, "tab-twenty", 30_000);
    mgr.recordCdpDownloadWillBegin({ tabId: 10, url: "https://a.example/file.csv", suggestedFilename: "file.csv" });
    listeners.created?.({ id: 500, url: "https://a.example/file.csv", filename: "file.csv" });

    const suggestions: Array<chrome.downloads.FilenameSuggestion | undefined> = [];
    listeners.filename?.({ id: 500, url: "https://a.example/file.csv", filename: "file.csv" }, (s) =>
      suggestions.push(s),
    );
    // Must NOT isolate into tab-twenty!
    expect(suggestions).toEqual([undefined]);
  });

  it("P1 #8: normal sidePanel and app-mode popup opens do not coalesce across windows, and popup URL uses manifest default_popup", async () => {
    let releaseSidePanel: () => void = () => {};
    const windows = new Map<number, chrome.windows.Window>([
      [1, { id: 1, focused: true, incognito: false, state: "normal", type: "normal" }],
      [2, { id: 2, focused: true, incognito: false, state: "normal", type: "app" }],
    ]);
    const api: PanelFallbackChromeApi = {
      getWindow: async (id) => windows.get(id) ?? null,
      createWindow: async () => ({ id: 200, focused: true, incognito: false, state: "normal", type: "popup" }),
      updateWindow: async (id) => ({ id, focused: true, incognito: false, state: "normal", type: "popup" }),
      openSidePanel: async () => {
        await new Promise<void>((r) => {
          releaseSidePanel = r;
        });
      },
      getPopupUrl: () => `chrome-extension://${OWN_EXT_ID}/popup.html`,
    };
    const mgr = new AppModePopupFallbackManager(api);
    const pNormal = mgr.openForWindow(1);
    const pApp = mgr.openForWindow(2);
    expect(await pApp).toEqual({ mode: "popup_created", windowId: 200 });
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
