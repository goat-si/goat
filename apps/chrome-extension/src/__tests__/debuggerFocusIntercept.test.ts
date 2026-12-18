import { afterEach, describe, expect, it, vi } from "vitest";
import { DebuggerManager, type DebuggerChromeApi } from "../debugger.ts";
import { HumanYieldManager } from "../humanYield.ts";
import { BridgeOperationError } from "../protocol.ts";
import { UrlGuard } from "../urlGuard.ts";
import { FakeClock } from "./testHelpers.ts";

const EXTENSION_ID = "abcdefghijklmnopabcdefghijklmnop";

interface GlobalChromeStub {
  chrome?: {
    tabs?: { update?: (tabId: number, props: { readonly active?: boolean }) => Promise<chrome.tabs.Tab | undefined> };
    windows?: { update?: (windowId: number, props: Record<string, unknown>) => Promise<unknown> };
  };
  browser?: {
    tabs?: { update?: (tabId: number, props: { readonly active?: boolean }) => Promise<chrome.tabs.Tab | undefined> };
    windows?: { update?: (windowId: number, props: Record<string, unknown>) => Promise<unknown> };
  };
}

function makeFocusHarness(options: {
  readonly tab?: chrome.tabs.Tab | null;
  readonly targets?: ChromeDebuggerTargetInfo[];
  readonly provideUpdateTab?: boolean;
  readonly updateTabError?: Error;
} = {}) {
  const clock = new FakeClock();
  const urlGuard = new UrlGuard();
  const defaultTab: chrome.tabs.Tab = {
    id: 10,
    windowId: 1,
    url: "https://example.com/app",
    title: "App",
    active: false,
    pinned: false,
    incognito: false,
    discarded: false,
  };
  const tabs = new Map<number, chrome.tabs.Tab>();
  if (options.tab !== null) {
    const t = options.tab ?? defaultTab;
    tabs.set(t.id ?? 10, t);
  }
  const sentCommands: Array<{ target: ChromeDebuggee; method: string; params?: Record<string, unknown> }> = [];
  const updateTabCalls: Array<{ tabId: number; props: { readonly active?: boolean } }> = [];

  const updateTabSpy = vi.fn(
    async (tabId: number, props: { readonly active?: boolean }): Promise<chrome.tabs.Tab | undefined> => {
      updateTabCalls.push({ tabId, props });
      if (options.updateTabError) throw options.updateTabError;
      const existing = tabs.get(tabId);
      if (!existing) return undefined;
      const updated = { ...existing, ...(props.active !== undefined ? { active: props.active } : {}) };
      tabs.set(tabId, updated);
      return updated;
    },
  );

  const sendCommandSpy = vi.fn(
    async (
      target: ChromeDebuggee,
      method: string,
      params?: Record<string, unknown>,
    ): Promise<Record<string, unknown> | undefined> => {
      sentCommands.push({ target, method, ...(params !== undefined ? { params } : {}) });
      if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "frame-main" } } };
      if (method === "Page.createIsolatedWorld") return { executionContextId: 42 };
      return {};
    },
  );

  const api: DebuggerChromeApi & {
    readonly updateTab?: (
      tabId: number,
      props: { readonly active?: boolean },
    ) => Promise<chrome.tabs.Tab | null | undefined>;
  } = {
    attach: vi.fn(async () => {}),
    detach: vi.fn(async () => {}),
    sendCommand: sendCommandSpy,
    getTargets: async () => options.targets ?? [],
    getTab: async (tabId) => tabs.get(tabId) ?? null,
    getWindow: async () => ({ id: 1, focused: false, incognito: false, state: "normal" }),
    isAllowedFileSchemeAccess: async () => false,
    getExtensionId: () => EXTENSION_ID,
    ...(options.provideUpdateTab !== false ? { updateTab: updateTabSpy } : {}),
  };

  let dbg: DebuggerManager;
  const humanYield = new HumanYieldManager(
    {
      emitYield: () => {},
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
      emitCdpDetach: () => {},
      emitHumanYield: () => {},
      emitTabRemoved: () => {},
    },
    clock,
  );

  return { dbg, humanYield, sentCommands, updateTabCalls, updateTabSpy, sendCommandSpy, tabs };
}

describe("G2-BRW-3: Chrome MV3 non-focus-stealing CDP intercept", () => {
  const g = globalThis as unknown as GlobalChromeStub;
  const origChrome = g.chrome;
  const origBrowser = g.browser;

  afterEach(() => {
    if (origChrome === undefined) {
      delete g.chrome;
    } else {
      g.chrome = origChrome;
    }
    if (origBrowser === undefined) {
      delete g.browser;
    } else {
      g.browser = origBrowser;
    }
  });

  it("intercepts Page.bringToFront before chrome.debugger.sendCommand and calls updateTab(tabId, { active: true }) without focusing the window", async () => {
    const windowUpdateSpy = vi.fn(async () => ({}));
    g.chrome = { windows: { update: windowUpdateSpy } };
    const h = makeFocusHarness();

    const res = await h.dbg.sendCommand(10, "Page.bringToFront");
    expect(res).toEqual({});
    expect(h.updateTabCalls).toEqual([{ tabId: 10, props: { active: true } }]);
    expect(h.sentCommands.some((c) => c.method === "Page.bringToFront")).toBe(false);
    expect(windowUpdateSpy).not.toHaveBeenCalled();
  });

  it("intercepts Target.activateTarget before chrome.debugger.sendCommand and calls updateTab(tabId, { active: true }) without focusing the window", async () => {
    const windowUpdateSpy = vi.fn(async () => ({}));
    g.chrome = { windows: { update: windowUpdateSpy } };
    const h = makeFocusHarness();

    const res = await h.dbg.sendCommand(10, "Target.activateTarget", { targetId: "target-10" });
    expect(res).toEqual({});
    expect(h.updateTabCalls).toEqual([{ tabId: 10, props: { active: true } }]);
    expect(h.sentCommands.some((c) => c.method === "Target.activateTarget")).toBe(false);
    expect(windowUpdateSpy).not.toHaveBeenCalled();
  });

  it("falls back to runtime chrome.tabs.update(tabId, { active: true }) when api.updateTab is omitted and never calls chrome.windows.update", async () => {
    const runtimeTabsUpdate = vi.fn(async (_tabId: number, _props: { readonly active?: boolean }) => undefined);
    const windowUpdateSpy = vi.fn(async () => ({}));
    g.chrome = {
      tabs: { update: runtimeTabsUpdate },
      windows: { update: windowUpdateSpy },
    };
    const h = makeFocusHarness({ provideUpdateTab: false });

    const res1 = await h.dbg.sendCommand(10, "Page.bringToFront");
    const res2 = await h.dbg.sendCommand(10, "Target.activateTarget", { targetId: "t-10" });
    expect(res1).toEqual({});
    expect(res2).toEqual({});
    expect(runtimeTabsUpdate).toHaveBeenNthCalledWith(1, 10, { active: true });
    expect(runtimeTabsUpdate).toHaveBeenNthCalledWith(2, 10, { active: true });
    expect(h.sentCommands.some((c) => c.method === "Page.bringToFront" || c.method === "Target.activateTarget")).toBe(false);
    expect(windowUpdateSpy).not.toHaveBeenCalled();
  });

  it("fails closed without falling back to chrome.debugger.sendCommand when tabs.update is unavailable or throws", async () => {
    delete g.chrome;
    delete g.browser;
    const missing = makeFocusHarness({ provideUpdateTab: false });
    await expect(missing.dbg.sendCommand(10, "Page.bringToFront")).rejects.toBeInstanceOf(BridgeOperationError);
    expect(missing.sentCommands.some((c) => c.method === "Page.bringToFront")).toBe(false);

    const failing = makeFocusHarness({ updateTabError: new Error("No tab with id: 10.") });
    await expect(failing.dbg.sendCommand(10, "Target.activateTarget", { targetId: "t-10" })).rejects.toBeInstanceOf(
      BridgeOperationError,
    );
    expect(failing.sentCommands.some((c) => c.method === "Target.activateTarget")).toBe(false);
  });

  it("respects human-yield, devtools_open, discarded, mismatched targetId, and restricted URL guards before activating", async () => {
    const yielded = makeFocusHarness();
    await yielded.humanYield.triggerYield(10, "take_over_button", { alreadyDetached: true });
    await expect(yielded.dbg.sendCommand(10, "Page.bringToFront")).rejects.toMatchObject({
      code: "user_in_control",
    });
    expect(yielded.updateTabCalls).toEqual([]);

    const devtools = makeFocusHarness();
    await devtools.dbg.attachTab(10);
    await devtools.dbg.handleDebuggerDetach({ tabId: 10 }, "replaced_with_devtools");
    await expect(devtools.dbg.sendCommand(10, "Page.bringToFront")).rejects.toMatchObject({
      code: "devtools_open",
    });
    expect(devtools.updateTabCalls).toEqual([]);

    const discarded = makeFocusHarness({
      tab: {
        id: 10,
        windowId: 1,
        url: "https://example.com/app",
        title: "Discarded",
        active: false,
        pinned: false,
        incognito: false,
        discarded: true,
      },
    });
    await expect(discarded.dbg.sendCommand(10, "Target.activateTarget")).rejects.toMatchObject({
      code: "tab_discarded",
    });
    expect(discarded.updateTabCalls).toEqual([]);

    const mismatched = makeFocusHarness({
      targets: [
        { id: "target-other", type: "page", attached: false, tabId: 99, title: "Other", url: "https://other.example" },
      ],
    });
    await expect(
      mismatched.dbg.sendCommand(10, "Target.activateTarget", { targetId: "target-other" }),
    ).rejects.toMatchObject({ code: "restricted_cdp_method" });
    expect(mismatched.updateTabCalls).toEqual([]);

    const restricted = makeFocusHarness({
      tab: {
        id: 10,
        windowId: 1,
        url: "chrome://settings",
        title: "Settings",
        active: false,
        pinned: false,
        incognito: false,
        discarded: false,
      },
    });
    await expect(restricted.dbg.sendCommand(10, "Target.activateTarget")).rejects.toMatchObject({
      code: "restricted_url",
    });
    expect(restricted.updateTabCalls).toEqual([]);
  });
});
