import { describe, expect, it, vi } from "vitest";
import {
  CAPTURE_SCREENSHOT_TIMEOUT_MS,
  DebuggerManager,
  IDLE_DETACH_MS,
  REATTACH_DEADLINE_MS,
  type DebuggerChromeApi,
} from "../debugger.ts";
import { HumanYieldManager } from "../humanYield.ts";
import { BridgeOperationError, type CdpDetachFrame, type HumanYieldFrame, type TabRemovedFrame } from "../protocol.ts";
import { UrlGuard } from "../urlGuard.ts";
import { FakeClock } from "./testHelpers.ts";

const EXTENSION_ID = "abcdefghijklmnopabcdefghijklmnop";

/**
 * The browser side of chrome.debugger as Chrome reports it: attachments outlive a service worker,
 * only the extension that attached may send to or detach a tab, and getTargets() names page
 * targets by tabId without an extensionId.
 */
class FakeChromeDebugger {
  readonly ours = new Set<number>();
  readonly foreign = new Set<number>();
  attachFailure: Error | undefined;
  private held:
    | {
        readonly method: string;
        readonly answerFirst: boolean;
        readonly started: () => void;
        readonly release: Promise<void>;
      }
    | undefined;

  /**
   * The next `method` command waits until `release` resolves; `started` fires when it arrives.
   * With `answerFirst` Chrome answers it at once and only the answer's delivery to the extension
   * waits: an event handled meanwhile reaches the extension before the answer does.
   */
  hold(
    method: string,
    options: { readonly answerFirst?: boolean } = {},
  ): { readonly started: Promise<void>; readonly release: () => void } {
    let started: () => void = () => {};
    let release: () => void = () => {};
    const startedPromise = new Promise<void>((resolve) => {
      started = resolve;
    });
    const releasePromise = new Promise<void>((resolve) => {
      release = resolve;
    });
    this.held = { method, answerFirst: options.answerFirst === true, started, release: releasePromise };
    return { started: startedPromise, release };
  }

  async attach(target: ChromeDebuggee): Promise<void> {
    const tabId = target.tabId ?? -1;
    if (this.attachFailure) throw this.attachFailure;
    if (this.ours.has(tabId) || this.foreign.has(tabId)) {
      throw new Error(`Another debugger is already attached to the tab with id: ${tabId}.`);
    }
    this.ours.add(tabId);
  }

  async detach(target: ChromeDebuggee): Promise<void> {
    const tabId = target.tabId ?? -1;
    if (!this.ours.delete(tabId)) {
      throw new Error(`Debugger is not attached to the tab with id: ${tabId}.`);
    }
  }

  async sendCommand(target: ChromeDebuggee, method: string): Promise<Record<string, unknown>> {
    const tabId = target.tabId ?? -1;
    const held = this.held;
    if (held !== undefined && held.method === method) {
      this.held = undefined;
      if (held.answerFirst && !this.ours.has(tabId)) {
        throw new Error(`Debugger is not attached to the tab with id: ${tabId}.`);
      }
      held.started();
      await held.release;
      if (held.answerFirst) return {};
    }
    if (!this.ours.has(tabId)) {
      throw new Error(`Debugger is not attached to the tab with id: ${tabId}.`);
    }
    if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "frame-main" } } };
    if (method === "Page.createIsolatedWorld") return { executionContextId: 42 };
    return {};
  }

  targets(): ChromeDebuggerTargetInfo[] {
    return [...this.ours, ...this.foreign].map((tabId) => ({
      id: `target-${tabId}`,
      type: "page",
      attached: true,
      tabId,
      title: "Page",
      url: "https://example.com/dashboard",
    }));
  }
}

function createHarness(options: {
  tabs?: Map<number, chrome.tabs.Tab>;
  windows?: Map<number, chrome.windows.Window>;
  targets?: ChromeDebuggerTargetInfo[];
  attachError?: Error;
  chrome?: FakeChromeDebugger;
  sensitiveProbeResult?: unknown;
  sensitiveProbeError?: boolean;
  sendCommandHandler?: (
    target: ChromeDebuggee,
    method: string,
    params?: Record<string, unknown>,
  ) => Promise<Record<string, unknown> | undefined>;
} = {}) {
  const clock = new FakeClock();
  const urlGuard = new UrlGuard();
  const tabs =
    options.tabs ??
    new Map<number, chrome.tabs.Tab>([
      [
        10,
        {
          id: 10,
          windowId: 1,
          url: "https://example.com/dashboard",
          title: "Dashboard",
          active: true,
          pinned: false,
          incognito: false,
          discarded: false,
        },
      ],
    ]);
  const windows =
    options.windows ??
    new Map<number, chrome.windows.Window>([
      [1, { id: 1, focused: true, incognito: false, state: "normal" }],
    ]);

  const cdpDetaches: CdpDetachFrame[] = [];
  const yields: HumanYieldFrame[] = [];
  const tabRemovals: TabRemovedFrame[] = [];
  const sentCommands: Array<{ target: ChromeDebuggee; method: string; params?: Record<string, unknown> }> = [];

  const attachSpy = vi.fn(async (_target: ChromeDebuggee, _version: string) => {
    if (options.chrome) return options.chrome.attach(_target);
    if (options.attachError) throw options.attachError;
  });
  const detachSpy = vi.fn(async (_target: ChromeDebuggee) => {
    if (options.chrome) await options.chrome.detach(_target);
  });
  const sendCommandSpy = vi.fn(
    async (
      target: ChromeDebuggee,
      method: string,
      params?: Record<string, unknown>,
    ): Promise<Record<string, unknown> | undefined> => {
      sentCommands.push({ target, method, ...(params !== undefined ? { params } : {}) });
      if (
        method === "Runtime.evaluate" &&
        typeof params?.["expression"] === "string" &&
        params["expression"].includes("__goat2SensitiveSurfaceProbe")
      ) {
        if (options.sensitiveProbeError === true) throw new Error("probe unavailable");
        return {
          result: {
            value: options.sensitiveProbeResult ?? {
              pageKind: null,
              targetKind: null,
              hasSecretInputs: false,
            },
          },
        };
      }
      if (options.chrome) {
        return options.chrome.sendCommand(target, method);
      }
      if (options.sendCommandHandler) {
        return options.sendCommandHandler(target, method, params);
      }
      if (method === "Page.getFrameTree") {
        return { frameTree: { frame: { id: "frame-main" } } };
      }
      if (method === "Page.createIsolatedWorld") {
        return { executionContextId: 42 };
      }
      return {};
    },
  );

  const api: DebuggerChromeApi = {
    attach: attachSpy,
    detach: detachSpy,
    sendCommand: sendCommandSpy,
    getTargets: async () => options.chrome?.targets() ?? options.targets ?? [],
    getTab: async (tabId) => tabs.get(tabId) ?? null,
    getWindow: async (windowId) => windows.get(windowId) ?? null,
    isAllowedFileSchemeAccess: async () => false,
    getExtensionId: () => EXTENSION_ID,
  };

  let dbg: DebuggerManager;
  const humanYield = new HumanYieldManager(
    {
      emitYield: (f) => yields.push(f),
      emitResume: () => {},
      detachTabOnYield: async (tabId) => {
        await dbg.detachTab(tabId);
      },
    },
    clock,
  );

  dbg = new DebuggerManager(
    api,
    urlGuard,
    humanYield,
    {
      emitCdpEvent: () => {},
      emitCdpDetach: (f) => cdpDetaches.push(f),
      emitHumanYield: (f) => yields.push(f),
      emitTabRemoved: (f) => tabRemovals.push(f),
    },
    clock,
  );

  return {
    clock,
    tabs,
    windows,
    dbg,
    humanYield,
    attachSpy,
    detachSpy,
    sendCommandSpy,
    sentCommands,
    cdpDetaches,
    yields,
    tabRemovals,
  };
}

describe("debugger: lazy attach, domains, idle detach, and turn-end detach", () => {
  it("attaches lazily with 1.3, enables Page/focus/flat OOPIF without Runtime.enable, and detaches after 30s idle", async () => {
    const h = createHarness();
    expect(h.attachSpy).not.toHaveBeenCalled();

    await h.dbg.attachTab(10);
    expect(h.attachSpy).toHaveBeenCalledWith({ tabId: 10 }, "1.3");
    expect(h.dbg.isAttached(10)).toBe(true);

    const methods = h.sentCommands.map((c) => c.method);
    expect(methods).toContain("Page.enable");
    expect(methods).toContain("Page.setWebLifecycleState");
    expect(methods).toContain("Emulation.setFocusEmulationEnabled");
    expect(methods).toContain("Target.setAutoAttach");
    expect(methods).not.toContain("Runtime.enable");

    // 30 s idle timer detaches cleanly
    await h.clock.advanceAsync(IDLE_DETACH_MS + 10);
    expect(h.dbg.isAttached(10)).toBe(false);
    expect(h.detachSpy).toHaveBeenCalledWith({ tabId: 10 });
  });

  it("falls back to unfiltered Target.setAutoAttach when derivative browser rejects filter", async () => {
    let firstAutoAttach = true;
    const h = createHarness({
      sendCommandHandler: async (_target, method, params) => {
        if (method === "Target.setAutoAttach" && params?.["filter"] !== undefined && firstAutoAttach) {
          firstAutoAttach = false;
          throw new Error("Invalid parameters: filter not supported");
        }
        return {};
      },
    });

    await h.dbg.attachTab(10);
    const autoAttachCalls = h.sentCommands.filter((c) => c.method === "Target.setAutoAttach");
    expect(autoAttachCalls).toHaveLength(2);
    expect(autoAttachCalls[0]?.params?.["filter"]).toBeDefined();
    expect(autoAttachCalls[1]?.params?.["filter"]).toBeUndefined();
    expect(autoAttachCalls[1]?.params?.["flatten"]).toBe(true);
  });

  it("keeps a tab whose page asks something, and forgets only the answered question", async () => {
    const h = createHarness();
    await h.dbg.attachTab(10);
    for (const step of ["Opening", "Opening", "Closed"]) {
      h.dbg.handleDebuggerEvent({ tabId: 10 }, `Page.javascriptDialog${step}`, { type: "confirm" });
    }
    expect(h.dbg.getPendingDialogs(10).map((dialog) => dialog.dialogSeq)).toEqual([2]);
    await h.dbg.notifyTurnEnded([10]);
    await h.clock.advance(30_000);
    expect(h.dbg.isAttached(10)).toBe(true);

    h.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.javascriptDialogClosed", {});
    await h.dbg.notifyTurnEnded([10]);
    expect(h.dbg.isAttached(10)).toBe(false);
  });

  it("never sends a command whose time ran out or whose host went away while it waited", async () => {
    let answer: (() => void) | undefined;
    const h = createHarness({
      sendCommandHandler: async (_target, method) => {
        if (method === "Runtime.evaluate") await new Promise<void>((resolve) => { answer = resolve; });
        return {};
      },
    });
    await h.dbg.attachTab(10);
    for (const code of ["timeout", "disconnected"]) {
      const slow = h.dbg.sendCommand(10, "Runtime.evaluate", { expression: "1", readOnly: true }, undefined, 60_000);
      const late = h.dbg.sendCommand(10, "Input.insertText", { text: "x" }, undefined, 1_000);
      const refused = expect(late).rejects.toMatchObject({ code, nothingSent: true });
      await vi.waitFor(() => expect(answer).toBeDefined());
      if (code === "timeout") await h.clock.advance(1_000);
      else h.dbg.dropHostCommands();
      answer?.();
      answer = undefined;
      await Promise.allSettled([slow]);
      await refused;
    }
    expect(h.sentCommands.filter((c) => c.method === "Input.insertText")).toEqual([]);
  });
});

describe("debugger: onDetach 3-branch FSM & BFCache", () => {
  it("Branch 1: canceled_by_user NEVER auto-reattaches, marks user_in_control, emits human.yield + cdp.detach", async () => {
    const h = createHarness();
    await h.dbg.attachTab(10);
    h.attachSpy.mockClear();

    await h.dbg.handleDebuggerDetach({ tabId: 10 }, "canceled_by_user");
    expect(h.dbg.isAttached(10)).toBe(false);
    expect(h.dbg.getTabState(10)).toBe("user_in_control");
    expect(h.attachSpy).not.toHaveBeenCalled();
    expect(h.yields).toHaveLength(1);
    expect(h.yields[0]?.reason).toBe("canceled_by_user");
    expect(h.cdpDetaches).toHaveLength(1);
    expect(h.cdpDetaches[0]?.reason).toBe("canceled_by_user");

    await expect(h.dbg.attachTab(10)).rejects.toMatchObject({
      code: "user_in_control",
      nothingSent: true,
    });
  });

  it("Branch 2: replaced_with_devtools NEVER competes with DevTools and marks devtools_open", async () => {
    const h = createHarness();
    await h.dbg.attachTab(10);
    h.attachSpy.mockClear();

    await h.dbg.handleDebuggerDetach({ tabId: 10 }, "replaced_with_devtools");
    expect(h.dbg.getTabState(10)).toBe("devtools_open");
    expect(h.attachSpy).not.toHaveBeenCalled();
    expect(h.cdpDetaches).toHaveLength(1);
    expect(h.cdpDetaches[0]?.reason).toBe("replaced_with_devtools");

    await expect(h.dbg.sendCommand(10, "Page.getNavigationHistory")).rejects.toMatchObject({
      code: "devtools_open",
      nothingSent: true,
    });
  });

  it("Branch 3a: target_closed when tab is gone emits cdp.detach + tab.removed", async () => {
    const h = createHarness();
    await h.dbg.attachTab(10);
    h.tabs.delete(10);

    await h.dbg.handleDebuggerDetach({ tabId: 10 }, "target_closed");
    expect(h.dbg.getTabState(10)).toBe("closed");
    expect(h.cdpDetaches).toHaveLength(1);
    expect(h.tabRemovals).toEqual([{ v: 1, t: "tab.removed", tabId: 10 }]);
  });

  it("Branch 3b: target_closed while tab survives (COOP swap) enters bounded Reattaching <= 2s, reattaches, and bumps surfaceGeneration", async () => {
    const h = createHarness();
    await h.dbg.attachTab(10);
    expect(h.dbg.getSurfaceGeneration(10)).toBe(0);

    let failOnce = true;
    h.attachSpy.mockImplementation(async () => {
      if (failOnce) {
        failOnce = false;
        throw new Error("Transient navigation swap");
      }
    });

    const detachPromise = h.dbg.handleDebuggerDetach({ tabId: 10 }, "target_closed");
    await h.clock.advanceAsync(500);
    await detachPromise;

    expect(h.dbg.isAttached(10)).toBe(true);
    expect(h.dbg.getTabState(10)).toBe("attached");
    expect(h.dbg.getSurfaceGeneration(10)).toBe(1);
    expect(h.cdpDetaches).toHaveLength(0);
    expect(h.tabRemovals).toHaveLength(0);
  });

  it("bumps surfaceGeneration on BackForwardCacheRestore", async () => {
    const h = createHarness();
    await h.dbg.attachTab(10);
    expect(h.dbg.getSurfaceGeneration(10)).toBe(0);

    h.dbg.handleDebuggerEvent(
      { tabId: 10 },
      "Page.frameNavigated",
      { type: "BackForwardCacheRestore", frame: { id: "frame-2" } },
    );
    expect(h.dbg.getSurfaceGeneration(10)).toBe(1);
  });
});

describe("debugger: error mapping & orphan reconciliation", () => {
  it("forgets a lost attachment after a command fails so the next command reattaches", async () => {
    let loseAttachment = false;
    const h = createHarness({
      sendCommandHandler: async (_target, method) => {
        if (loseAttachment && method === "Page.getNavigationHistory") {
          loseAttachment = false;
          throw new Error("Debugger is not attached to the tab");
        }
        return {};
      },
    });
    await h.dbg.attachTab(10);
    loseAttachment = true;
    await expect(h.dbg.sendCommand(10, "Page.getNavigationHistory")).rejects.toThrow();
    expect(h.dbg.isAttached(10)).toBe(false);
    await h.dbg.sendCommand(10, "Page.getNavigationHistory");
    expect(h.attachSpy).toHaveBeenCalledTimes(2);
  });
  it("maps -32000 file upload error, OOPIF upload refusal, foreign extension conflict, minimized/timeout screenshot, and discarded tab", async () => {
    // 1. -32000 "Not allowed" -> file_access_not_enabled
    const h1 = createHarness({
      sendCommandHandler: async (_t, method) => {
        if (method === "DOM.setFileInputFiles") {
          throw new Error('{"code":-32000,"message":"Not allowed"}');
        }
        return method === "Page.createIsolatedWorld" ? { executionContextId: 42 } : method === "Page.getFrameTree" ? { frameTree: { frame: { id: "frame-main" } } } : {};
      },
    });
    await expect(
      h1.dbg.sendCommand(10, "DOM.setFileInputFiles", { backendNodeId: 1, files: ["/tmp/a.txt"] }),
    ).rejects.toMatchObject({
      code: "file_access_not_enabled",
      cdpCode: -32000,
      nothingSent: true,
      nextStep: expect.stringContaining("chrome://extensions"),
    });

    // 2. OOPIF upload -> unsupported_oopif_upload
    await expect(
      h1.dbg.sendCommand(
        10,
        "DOM.setFileInputFiles",
        { backendNodeId: 1, files: ["/tmp/a.txt"] },
        "child-oopif-session-1",
      ),
    ).rejects.toMatchObject({
      code: "unsupported_oopif_upload",
      nothingSent: true,
    });

    // 3. Foreign extension conflict on attach
    const h2 = createHarness({
      attachError: new Error("Cannot access a chrome-extension:// URL of different extension"),
    });
    await expect(h2.dbg.attachTab(10)).rejects.toMatchObject({
      code: "foreign_extension_conflict",
      nothingSent: true,
    });

    // 4. Minimized window screenshot -> capture_surface_unavailable
    const h3 = createHarness({
      windows: new Map([[1, { id: 1, focused: false, incognito: false, state: "minimized" }]]),
    });
    await expect(h3.dbg.sendCommand(10, "Page.captureScreenshot")).rejects.toMatchObject({
      code: "capture_surface_unavailable",
      nothingSent: true,
    });

    // 5. Compositor 3,000 ms screenshot timeout -> capture_surface_unavailable
    let signalCaptureStarted: () => void = () => {};
    const captureStarted = new Promise<void>((resolve) => {
      signalCaptureStarted = resolve;
    });
    const h4 = createHarness({
      sendCommandHandler: async (_t, method) => {
        if (method === "Page.captureScreenshot") {
          signalCaptureStarted();
          return new Promise<Record<string, unknown>>(() => {
            // Never resolves (simulates hung compositor)
          });
        }
        return {};
      },
    });
    await h4.dbg.attachTab(10);
    const shotPromise = h4.dbg.sendCommand(10, "Page.captureScreenshot");
    const caughtPromise = shotPromise.catch((e: unknown) => e);
    await captureStarted;
    await h4.clock.advanceAsync(CAPTURE_SCREENSHOT_TIMEOUT_MS + 50);
    const err = await caughtPromise;
    expect(err).toBeInstanceOf(BridgeOperationError);
    expect((err as BridgeOperationError).code).toBe("capture_surface_unavailable");

    // 6. Discarded tab -> tab_discarded
    const h5 = createHarness({
      tabs: new Map([
        [
          10,
          {
            id: 10,
            windowId: 1,
            url: "https://example.com",
            title: "Discarded",
            active: false,
            pinned: false,
            incognito: false,
            discarded: true,
          },
        ],
      ]),
    });
    await expect(h5.dbg.attachTab(10)).rejects.toMatchObject({
      code: "tab_discarded",
      nothingSent: true,
    });

    // 7. Forbidden raw CDP method -> restricted_cdp_method
    await expect(h1.dbg.sendCommand(10, "Page.setBypassCSP", { enabled: true })).rejects.toMatchObject({
      code: "restricted_cdp_method",
      nothingSent: true,
    });
    // Part 4-2: the debugger domain, scripts for every new document, and drags carrying files or links.
    for (const [method, params] of [
      ["Debugger.enable", {}],
      ["Debugger.setScriptSource", { scriptId: "1", scriptSource: "" }],
      ["Page.addScriptToEvaluateOnNewDocument", { source: "1" }],
      ["Input.dispatchDragEvent", { type: "drop", x: 1, y: 1, data: { items: [], files: ["/etc/passwd"], dragOperationsMask: 1 } }],
      ["Input.dispatchDragEvent", { type: "drop", x: 1, y: 1, data: { items: [{ mimeType: "Text/URI-List", data: "file:///etc/passwd" }], dragOperationsMask: 1 } }],
    ] as const) {
      await expect(h1.dbg.sendCommand(10, method, params)).rejects.toMatchObject({
        code: "restricted_cdp_method",
        nothingSent: true,
      });
    }
  });

  it("reconciles orphan attachments by adopting tracked tabs on reconnect and detaching orphans", async () => {
    const h = createHarness({
      targets: [
        {
          id: "t1",
          type: "page",
          attached: true,
          tabId: 10,
          extensionId: "abcdefghijklmnopabcdefghijklmnop",
          title: "Tracked",
          url: "https://example.com",
        },
        {
          id: "t2",
          type: "page",
          attached: true,
          tabId: 99,
          extensionId: "abcdefghijklmnopabcdefghijklmnop",
          title: "Orphan",
          url: "https://example.org",
        },
      ],
    });

    const result = await h.dbg.reconcileOrphanAttachments(new Set([10]), () => true, 10_000);
    expect(result.adopted).toEqual([10]);
    expect(result.detached).toEqual([99]);
    expect(h.dbg.isAttached(10)).toBe(true);
    expect(h.detachSpy).toHaveBeenCalledWith({ tabId: 99 });
    // P1-5: adopted runtime rearms Page.enable + Target.setAutoAttach
    const methods = h.sentCommands.map((c) => c.method);
    expect(methods).toContain("Page.enable");
    expect(methods).toContain("Target.setAutoAttach");
  });

  it("P1-2 & P2-4: blocks Page.navigate and commands on blocked/restricted URLs, and stops COOP reattach without emitting tab.removed for live tabs", async () => {
    const h = createHarness();
    await h.dbg.attachTab(10);

    // Page.navigate to SSRF/CWS fails closed before calling chrome.debugger.sendCommand
    h.sentCommands.length = 0;
    await expect(
      h.dbg.sendCommand(10, "Page.navigate", { url: "http://169.254.169.254/latest/meta-data/" }),
    ).rejects.toMatchObject({ code: "blocked_host", nothingSent: true });
    await expect(
      h.dbg.sendCommand(10, "Page.navigate", { url: "https://chromewebstore.google.com/detail/x" }),
    ).rejects.toMatchObject({ code: "restricted_url", nothingSent: true });
    expect(h.sentCommands.filter((c) => c.method === "Page.navigate")).toHaveLength(0);

    // Already-attached tab whose URL navigated onto chrome://settings fails closed on sendCommand
    h.tabs.set(10, {
      id: 10,
      windowId: 1,
      url: "chrome://settings",
      title: "Settings",
      active: true,
      pinned: false,
      incognito: false,
      discarded: false,
    });
    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).rejects.toMatchObject({
      code: "restricted_url",
      nothingSent: true,
    });

    // COOP target_closed onto chrome://settings does NOT reattach and does NOT emit tab.removed (tab is still open)
    h.attachSpy.mockClear();
    const detachPromise = h.dbg.handleDebuggerDetach({ tabId: 10 }, "target_closed");
    await h.clock.advanceAsync(1_500);
    await detachPromise;
    expect(h.attachSpy).not.toHaveBeenCalled();
    expect(h.dbg.getTabState(10)).toBe("detached_idle");
    expect(h.cdpDetaches).toHaveLength(1);
    expect(h.tabRemovals).toHaveLength(0);
  });

  it("P1-4, P1-5, P2-5: serializes sendCommand per tab, remounts overlay on navigation, and detaches non-iframe/restricted child targets", async () => {
    const order: string[] = [];
    let releaseFirst: () => void = () => {};
    let firstStarted: () => void = () => {};
    const firstStartedPromise = new Promise<void>((r) => {
      firstStarted = r;
    });
    const firstGate = new Promise<void>((r) => {
      releaseFirst = r;
    });

    const h = createHarness({
      sendCommandHandler: async (_target, method) => {
        if (method === "Input.dispatchMouseEvent") {
          order.push("mouse:start");
          firstStarted();
          await firstGate;
          order.push("mouse:end");
          return {};
        }
        if (method === "Input.dispatchKeyEvent") {
          order.push("key:start");
          order.push("key:end");
          return {};
        }
        if (method === "Page.getFrameTree") {
          return { frameTree: { frame: { id: "frame-main" } } };
        }
        if (method === "Page.createIsolatedWorld") {
          return { executionContextId: 42 };
        }
        return {};
      },
    });

    await h.dbg.attachTab(10);

    // P1-4: Concurrent Input.* calls execute strictly serially
    const pMouse = h.dbg.sendCommand(10, "Input.dispatchMouseEvent", { type: "mousePressed" });
    const pKey = h.dbg.sendCommand(10, "Input.dispatchKeyEvent", { type: "keyDown" });
    await firstStartedPromise;
    expect(order).toEqual(["mouse:start"]);
    releaseFirst();
    await Promise.all([pMouse, pKey]);
    expect(order).toEqual(["mouse:start", "mouse:end", "key:start", "key:end"]);

    // P1-5: Main-frame Page.frameNavigated remounts overlay & watcher
    const mountSpy = vi.spyOn(h.humanYield, "mountOverlayAndWatch");
    h.dbg.handleDebuggerEvent(
      { tabId: 10 },
      "Page.frameNavigated",
      { frame: { id: "frame-next" } },
    );
    expect(mountSpy).toHaveBeenCalledWith(10);

    // P2-5: Non-iframe and chrome-extension:// child targets are detached immediately
    h.sentCommands.length = 0;
    h.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "sid-worker",
      targetInfo: { targetId: "w1", type: "service_worker", url: "https://example.com/sw.js" },
    });
    h.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "sid-ext-iframe",
      targetInfo: {
        targetId: "f1",
        type: "iframe",
        url: "chrome-extension://abcdefghijklmnopabcdefghijklmnop/frame.html",
      },
    });
    expect(h.dbg.getChildSessionCount(10)).toBe(0);
    const detachedSids = h.sentCommands
      .filter((c) => c.method === "Target.detachFromTarget")
      .map((c) => c.params?.["sessionId"]);
    expect(detachedSids).toEqual(["sid-worker", "sid-ext-iframe"]);
  });
});

describe("debugger: MV3 recovery against Chrome's debugger state", () => {
  it("after a service worker restart, a command for a tab the old worker left attached releases it once and attaches again", async () => {
    const chrome = new FakeChromeDebugger();
    const before = createHarness({ chrome });
    await before.dbg.sendCommand(10, "DOM.getDocument");
    expect(chrome.ours.has(10)).toBe(true);

    // The worker restarts: every in-memory map is gone, Chrome's attachment is not.
    const after = createHarness({ chrome });
    expect(after.dbg.isAttached(10)).toBe(false);
    await expect(after.dbg.sendCommand(10, "DOM.getDocument")).resolves.toEqual({});
    expect(after.detachSpy).toHaveBeenCalledTimes(1);
    expect(after.attachSpy).toHaveBeenCalledTimes(2);
    expect(after.dbg.isAttached(10)).toBe(true);
    expect(after.dbg.getTabState(10)).toBe("attached");
    expect(chrome.ours.has(10)).toBe(true);
  });

  it("after a service worker restart, reconciliation adopts tracked tabs and releases untracked ones even though page targets carry no extensionId", async () => {
    const chrome = new FakeChromeDebugger();
    chrome.ours.add(10);
    chrome.ours.add(11);
    chrome.foreign.add(12);
    const after = createHarness({ chrome });

    const result = await after.dbg.reconcileOrphanAttachments(new Set([10]), () => true, 0);
    expect(result.adopted).toEqual([10]);
    expect(result.detached).toEqual([11]);
    expect(chrome.ours).toEqual(new Set([10]));
    expect(chrome.foreign.has(12)).toBe(true);
    expect(after.dbg.isAttached(10)).toBe(true);
    expect(after.dbg.isAttached(12)).toBe(false);

    after.attachSpy.mockClear();
    await expect(after.dbg.sendCommand(10, "DOM.getDocument")).resolves.toEqual({});
    expect(after.attachSpy).not.toHaveBeenCalled();
  });

  it("a tab another debugger holds fails once with a clear attach error and is never retried in a loop", async () => {
    const chrome = new FakeChromeDebugger();
    chrome.foreign.add(10);
    const h = createHarness({ chrome });

    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).rejects.toMatchObject({
      code: "attach_failed",
      nothingSent: true,
      message: expect.stringContaining("Another debugger is already attached"),
    });
    await h.clock.advanceAsync(REATTACH_DEADLINE_MS + IDLE_DETACH_MS);
    expect(h.attachSpy).toHaveBeenCalledTimes(1);
    expect(h.sentCommands.filter((c) => c.method === "DOM.getDocument")).toHaveLength(0);
    expect(h.dbg.isAttached(10)).toBe(false);
    expect(h.dbg.getTabState(10)).toBe("detached_idle");
    expect(chrome.foreign.has(10)).toBe(true);
  });

  it("an attach failure surfaces as attach_failed, sends nothing, is not retried in the background, and does not stick", async () => {
    const chrome = new FakeChromeDebugger();
    chrome.attachFailure = new Error("Failed to attach: target crashed");
    const h = createHarness({ chrome });

    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).rejects.toMatchObject({
      code: "attach_failed",
      nothingSent: true,
      message: "Failed to attach: target crashed",
    });
    await h.clock.advanceAsync(REATTACH_DEADLINE_MS + IDLE_DETACH_MS);
    expect(h.attachSpy).toHaveBeenCalledTimes(1);
    expect(h.detachSpy).not.toHaveBeenCalled();
    expect(h.sentCommands.filter((c) => c.method === "DOM.getDocument")).toHaveLength(0);
    expect(h.dbg.isAttached(10)).toBe(false);

    chrome.attachFailure = undefined;
    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).resolves.toEqual({});
    expect(h.attachSpy).toHaveBeenCalledTimes(2);
  });

  it("a lost attachment is never replayed: the failed command reaches Chrome once and the next command attaches again", async () => {
    const chrome = new FakeChromeDebugger();
    const h = createHarness({ chrome });
    await h.dbg.attachTab(10);
    chrome.ours.delete(10); // Chrome dropped it while no listener was running.

    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).rejects.toMatchObject({ code: "cdp_error" });
    expect(h.sentCommands.filter((c) => c.method === "DOM.getDocument")).toHaveLength(1);
    expect(h.dbg.isAttached(10)).toBe(false);
    expect(h.dbg.getTabState(10)).toBe("detached_idle");

    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).resolves.toEqual({});
    expect(h.sentCommands.filter((c) => c.method === "DOM.getDocument")).toHaveLength(2);
    expect(h.attachSpy).toHaveBeenCalledTimes(2);
  });

  it("a user cancel is never re-attached, even when an in-flight command then fails as not attached", async () => {
    const chrome = new FakeChromeDebugger();
    const h = createHarness({ chrome });
    await h.dbg.attachTab(10);
    const held = chrome.hold("DOM.getDocument");
    const inFlight = h.dbg.sendCommand(10, "DOM.getDocument").catch((e: unknown) => e);
    await held.started;

    // The person cancels the debugging banner while the command is in flight.
    chrome.ours.delete(10);
    await h.dbg.handleDebuggerDetach({ tabId: 10 }, "canceled_by_user");
    held.release();
    expect(await inFlight).toBeInstanceOf(BridgeOperationError);
    expect(h.dbg.getTabState(10)).toBe("user_in_control");

    h.attachSpy.mockClear();
    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).rejects.toMatchObject({
      code: "user_in_control",
      nothingSent: true,
    });
    await h.dbg.reconcileOrphanAttachments(new Set([10]), () => true, 0);
    await h.clock.advanceAsync(REATTACH_DEADLINE_MS + IDLE_DETACH_MS);
    expect(h.attachSpy).not.toHaveBeenCalled();
    expect(chrome.ours.has(10)).toBe(false);
    expect(h.dbg.getTabState(10)).toBe("user_in_control");
  });

  it("a closed target stays closed: an in-flight failure does not reopen it and later commands fail as tab_closed without attaching", async () => {
    const chrome = new FakeChromeDebugger();
    const h = createHarness({ chrome });
    await h.dbg.attachTab(10);
    const held = chrome.hold("DOM.getDocument");
    const inFlight = h.dbg.sendCommand(10, "DOM.getDocument").catch((e: unknown) => e);
    await held.started;

    h.tabs.delete(10);
    chrome.ours.delete(10);
    await h.dbg.handleDebuggerDetach({ tabId: 10 }, "target_closed");
    held.release();
    expect(await inFlight).toBeInstanceOf(BridgeOperationError);
    expect(h.dbg.getTabState(10)).toBe("closed");
    expect(h.tabRemovals).toEqual([{ v: 1, t: "tab.removed", tabId: 10 }]);

    h.attachSpy.mockClear();
    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).rejects.toMatchObject({
      code: "tab_closed",
      nothingSent: true,
    });
    expect(h.attachSpy).not.toHaveBeenCalled();
  });

  it("a navigation reattach that meets another debugger stops after one attempt", async () => {
    const chrome = new FakeChromeDebugger();
    const h = createHarness({ chrome });
    await h.dbg.attachTab(10);
    chrome.ours.delete(10);
    chrome.foreign.add(10);
    h.attachSpy.mockClear();

    const detaching = h.dbg.handleDebuggerDetach({ tabId: 10 }, "target_closed");
    await h.clock.advanceAsync(REATTACH_DEADLINE_MS);
    await detaching;
    expect(h.attachSpy).toHaveBeenCalledTimes(1);
    expect(h.dbg.getTabState(10)).toBe("detached_idle");
    expect(h.cdpDetaches).toHaveLength(1);
    expect(h.tabRemovals).toHaveLength(0);
    expect(chrome.foreign.has(10)).toBe(true);
  });

  it("a user cancel that lands while reconciliation adopts a tab wins: the tab is not adopted, held or re-attached", async () => {
    const chrome = new FakeChromeDebugger();
    chrome.ours.add(10); // left attached by the previous worker
    const h = createHarness({ chrome });
    const held = chrome.hold("Target.getTargetInfo", { answerFirst: true });
    const reconciling = h.dbg.reconcileOrphanAttachments(new Set([10]), () => true, 0);
    await held.started;

    // Chrome answered the adoption probe, then the person cancelled the debugging banner; the
    // cancel reaches the extension before the probe's answer does.
    chrome.ours.delete(10);
    await h.dbg.handleDebuggerDetach({ tabId: 10 }, "canceled_by_user");
    held.release();
    const result = await reconciling;

    expect(result.adopted).toEqual([]);
    expect(h.dbg.isAttached(10)).toBe(false);
    expect(h.dbg.getAttachedTabIds()).toEqual([]);
    expect(h.dbg.getTabState(10)).toBe("user_in_control");
    await h.clock.advanceAsync(REATTACH_DEADLINE_MS + IDLE_DETACH_MS);
    expect(h.attachSpy).not.toHaveBeenCalled();
    expect(chrome.ours.has(10)).toBe(false);
    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).rejects.toMatchObject({
      code: "user_in_control",
      nothingSent: true,
    });
    expect(h.attachSpy).not.toHaveBeenCalled();
  });

  it("a user cancel during the reconnect grace wait is never adopted or re-attached", async () => {
    const chrome = new FakeChromeDebugger();
    chrome.ours.add(10);
    const h = createHarness({ chrome });
    let connected = false;
    let waiting: () => void = () => {};
    const inGraceWait = new Promise<void>((resolve) => {
      waiting = resolve;
    });
    const reconciling = h.dbg.reconcileOrphanAttachments(
      new Set([10]),
      () => {
        waiting();
        return connected;
      },
      10_000,
    );
    await inGraceWait;

    chrome.ours.delete(10);
    await h.dbg.handleDebuggerDetach({ tabId: 10 }, "canceled_by_user");
    connected = true;
    await h.clock.advanceAsync(10_000);
    const result = await reconciling;

    expect(result).toEqual({ adopted: [], detached: [] });
    expect(h.dbg.isAttached(10)).toBe(false);
    expect(h.dbg.getTabState(10)).toBe("user_in_control");
    expect(h.attachSpy).not.toHaveBeenCalled();
    expect(chrome.ours.has(10)).toBe(false);
  });

  it("an attachment made during the reconnect grace wait is never released as a stale orphan", async () => {
    const chrome = new FakeChromeDebugger();
    chrome.ours.add(10); // left attached by the previous worker
    const h = createHarness({ chrome });
    let waiting: () => void = () => {};
    const inGraceWait = new Promise<void>((resolve) => {
      waiting = resolve;
    });
    const reconciling = h.dbg.reconcileOrphanAttachments(
      new Set([10]),
      () => {
        waiting();
        return false;
      },
      10_000,
    );
    await inGraceWait;

    // A command attaches the tab while reconciliation still waits for the host.
    await h.dbg.attachTab(10);
    expect(h.dbg.isAttached(10)).toBe(true);
    await h.clock.advanceAsync(10_000);
    const result = await reconciling;

    expect(result.detached).toEqual([]);
    expect(chrome.ours.has(10)).toBe(true);
    expect(h.dbg.isAttached(10)).toBe(true);
    expect(h.dbg.getTabState(10)).toBe("attached");
    h.attachSpy.mockClear();
    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).resolves.toEqual({});
    expect(h.attachSpy).not.toHaveBeenCalled();
  });

  it("a tracked orphan on a tab a person already controls is released, never adopted", async () => {
    const chrome = new FakeChromeDebugger();
    chrome.ours.add(10);
    const h = createHarness({ chrome });
    await h.humanYield.triggerYield(10, "canceled_by_user", { alreadyDetached: true });

    const result = await h.dbg.reconcileOrphanAttachments(new Set([10]), () => true, 0);
    expect(result).toEqual({ adopted: [], detached: [10] });
    expect(h.sentCommands.filter((c) => c.method === "Target.getTargetInfo")).toHaveLength(0);
    expect(chrome.ours.has(10)).toBe(false);
    expect(h.dbg.isAttached(10)).toBe(false);
    expect(h.dbg.getTabState(10)).toBe("user_in_control");
  });
});

describe("debugger: Accessibility password redaction", () => {
  it("masks password glyph runs in every Accessibility.* answer and leaves other methods untouched", async () => {
    const h = createHarness({
      sendCommandHandler: async (_target, method) => {
        if (method.startsWith("Accessibility.") || method === "DOM.describeNode") {
          const value = Object.freeze({ value: "\u25CF".repeat(13) });
          const node = Object.freeze({ value, properties: Object.freeze([{ name: "protected", value: { value: true } }]) });
          return method === "Accessibility.getRootAXNode" ? { node } : { nodes: [node] };
        }
        return {};
      },
    });
    const tree = (await h.dbg.sendCommand(10, "Accessibility.getFullAXTree")) as { nodes: Array<{ value: { value: string } }> };
    expect(tree.nodes[0]?.value.value).toBe("\u2022".repeat(8));
    const root = (await h.dbg.sendCommand(10, "Accessibility.getRootAXNode")) as { node: { value: { value: string } } };
    expect(root.node.value.value).toBe("\u2022".repeat(8));
    const other = (await h.dbg.sendCommand(10, "DOM.describeNode")) as { nodes: Array<{ value: { value: string } }> };
    expect(other.nodes[0]?.value.value).toBe("\u25CF".repeat(13));
  });
});

describe("CDP sensitive surface refusals", () => {
  function tabsAt(url: string): Map<number, chrome.tabs.Tab> {
    return new Map([
      [
        10,
        {
          id: 10,
          windowId: 1,
          url,
          title: "Fixture",
          active: true,
          pinned: false,
          incognito: false,
          discarded: false,
        },
      ],
    ]);
  }

  it("refuses actions on payment and checkout pages before delivering input", async () => {
    const h = createHarness({ tabs: tabsAt("https://example.test/checkout") });
    await expect(
      h.dbg.sendCommand(10, "Input.dispatchMouseEvent", { type: "mousePressed", x: 20, y: 20 }),
    ).rejects.toMatchObject({ code: "sensitive_surface", nothingSent: true });
    expect(h.sentCommands.filter((c) => c.method === "Input.dispatchMouseEvent")).toHaveLength(0);
  });

  it("refuses script and click actions on OAuth authorization pages", async () => {
    const h = createHarness({
      tabs: tabsAt("https://example.test/oauth/authorize?client_id=local&response_type=code"),
    });
    await expect(
      h.dbg.sendCommand(10, "Runtime.evaluate", { expression: "document.getElementById('allow').click()" }),
    ).rejects.toMatchObject({ code: "sensitive_surface", nothingSent: true });
    expect(
      h.sentCommands.filter(
        (c) =>
          c.method === "Runtime.evaluate" &&
          c.params?.["expression"] !== undefined &&
          !String(c.params["expression"]).includes("__goat2SensitiveSurfaceProbe"),
      ),
    ).toHaveLength(0);
  });

  it("refuses typing into password, one-time-code, secret, payment card and unreadable framed targets", async () => {
    for (const targetKind of ["secret_input", "one_time_code", "payment_input", "unverifiable_frame"] as const) {
      const h = createHarness({ sensitiveProbeResult: { pageKind: null, targetKind, hasSecretInputs: true } });
      await expect(h.dbg.sendCommand(10, "Input.insertText", { text: "refused" })).rejects.toMatchObject({
        code: "sensitive_surface",
        nothingSent: true,
      });
      expect(h.sentCommands.filter((c) => c.method === "Input.insertText")).toHaveLength(0);
    }
  });

  it("refuses script fills when secret inputs are present and fails closed when inspection fails", async () => {
    const withSecrets = createHarness({
      sensitiveProbeResult: { pageKind: null, targetKind: null, hasSecretInputs: true },
    });
    await expect(
      withSecrets.dbg.sendCommand(10, "Runtime.evaluate", {
        expression: "document.getElementById('password').value = 'x'",
      }),
    ).rejects.toMatchObject({ code: "sensitive_surface", nothingSent: true });

    const failedProbe = createHarness({ sensitiveProbeError: true });
    await expect(failedProbe.dbg.sendCommand(10, "Input.insertText", { text: "x" })).rejects.toMatchObject({
      code: "sensitive_surface",
      nothingSent: true,
    });
    expect(failedProbe.sentCommands.filter((c) => c.method === "Input.insertText")).toHaveLength(0);
  });

  it("allows input to an ordinary field after a safe probe", async () => {
    const h = createHarness();
    await expect(h.dbg.sendCommand(10, "Input.insertText", { text: "ordinary" })).resolves.toEqual({});
    expect(h.sentCommands.filter((c) => c.method === "Input.insertText")).toHaveLength(1);
  });
});
