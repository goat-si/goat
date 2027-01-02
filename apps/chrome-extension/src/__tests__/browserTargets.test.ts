// discipline-allow: test-bloat-ratio integration tests covering passivePreviewLease.ts, activeTabTracker.ts, debugger.ts, and debuggerCommandExec.ts
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import pageScripts from "virtual:goat2-page-scripts";
import { redactActiveTabMetadata } from "../activeTabTracker.ts";
import { detectBrowserFamilyAndVersion, validateExtensionIdForBrowser } from "../auth.ts";
import { BridgeController, DEFERRED_RELOAD_ALARM_NAME, SESSION_STATE_KEY } from "../background.ts";
import { handleLifecycleReqHelper, withCatalogScript } from "../backgroundRoutes.ts";
import { computeAdvertisedCapabilities, detectRuntimeCapabilities } from "../browserRuntime.ts";
import { DebuggerManager, IDLE_DETACH_MS, type DebuggerChromeApi } from "../debugger.ts";
import { HumanYieldManager } from "../humanYield.ts";
import { UrlGuard } from "../urlGuard.ts";
import { FakeClock, OWN_EXT_ID, makeTab } from "./testHelpers.ts";
import {
  BROWSER_TARGETS,
  EXPECTED_EXTENSION_CSP,
  FIREFOX_GECKO_ID,
  FIREFOX_STRICT_MIN_VERSION,
  FORBIDDEN_MANIFEST_KEYS,
  generateTargetManifest,
  TARGET_MANIFEST_SPECS,
  validateTargetManifest,
} from "../browserTargets.ts";

const rootDir = fileURLToPath(new URL("../..", import.meta.url));
const rootManifest = JSON.parse(
  fs.readFileSync(path.join(rootDir, "manifest.json"), "utf8"),
) as Record<string, unknown>;

/** A browser with none of the optional APIs. */
function bareBrowserApi(id: string, manifest: Record<string, unknown> = {}): ChromeGlobalApi {
  const localData = new Map<string, unknown>();
  const fakePort: chrome.runtime.Port = {
    name: "com.goat.browser_bridge",
    postMessage: vi.fn(),
    disconnect: vi.fn(),
    onMessage: { addListener: vi.fn(), removeListener: vi.fn() },
    onDisconnect: { addListener: vi.fn(), removeListener: vi.fn() },
  };
  return {
    runtime: {
      id,
      lastError: undefined,
      getManifest: () => ({ version: "0.1.0", name: "GOAT Browser Bridge", ...manifest }),
      connectNative: () => fakePort,
      sendMessage: async () => ({}),
      openOptionsPage: async () => {},
      reload: () => {},
      onMessage: { addListener: vi.fn(), removeListener: vi.fn() },
      onInstalled: { addListener: vi.fn() },
      onStartup: { addListener: vi.fn() },
    },
    tabs: {
      TAB_ID_NONE: -1,
      get: async () => ({
        id: 1,
        windowId: 1,
        url: "https://example.com/",
        title: "Example",
        active: true,
        pinned: false,
        incognito: false,
      }),
      query: async () => [],
      update: async (id, { active }) => ({ id, windowId: 1, active, pinned: false, incognito: false }),
      onCreated: { addListener: vi.fn(), removeListener: vi.fn() },
      onActivated: { addListener: vi.fn(), removeListener: vi.fn() },
      create: async () => ({
        id: 1,
        windowId: 1,
        url: "https://example.com/",
        active: false,
        pinned: false,
        incognito: false,
      }),
      remove: async () => {},
      discard: async () => undefined,
      onUpdated: { addListener: vi.fn(), removeListener: vi.fn() },
      onRemoved: { addListener: vi.fn(), removeListener: vi.fn() },
    },
    windows: {
      onFocusChanged: { addListener: vi.fn(), removeListener: vi.fn() },
      getLastFocused: async () => ({ id: 1, focused: true, incognito: false }),
      get: async () => ({ id: 1, focused: true, incognito: false, state: "normal" }),
    },
    storage: {
      local: {
        get: async (keys) => {
          const list = Array.isArray(keys) ? keys : typeof keys === "string" ? [keys] : [];
          const out: Record<string, unknown> = {};
          for (const k of list) {
            if (localData.has(k)) out[k] = localData.get(k);
          }
          return out;
        },
        set: async (items) => {
          for (const [k, v] of Object.entries(items)) localData.set(k, v);
        },
        remove: async () => {},
      },
    },
    alarms: {
      create: vi.fn(),
      clear: async () => true,
      onAlarm: { addListener: vi.fn(), removeListener: vi.fn() },
    },
    permissions: {
      contains: async () => false,
      request: async () => false,
      remove: async () => false,
    },
    action: {
      setBadgeText: vi.fn(),
      setBadgeBackgroundColor: vi.fn(),
      setTitle: vi.fn(),
    },
  };
}

describe("browserTargets: 3-target manifest generation & contract validation", () => {
  it("generates valid, zero-finding MV3 manifests for Chromium, Firefox 128+, and Safari", () => {
    for (const target of BROWSER_TARGETS) {
      const generated = generateTargetManifest(rootManifest, target, { distRelative: true });
      const raw = `${JSON.stringify(generated, null, 2)}\n`;
      const findings = validateTargetManifest(generated, raw, target, `${target}/manifest.json`, {
        distRelative: true,
      });
      expect(findings, `${target} manifest findings`).toEqual([]);
      expect(generated["manifest_version"]).toBe(3);
      expect(generated["content_security_policy"]).toEqual({
        extension_pages: EXPECTED_EXTENSION_CSP,
      });
      for (const forbidden of FORBIDDEN_MANIFEST_KEYS) {
        expect(Object.prototype.hasOwnProperty.call(generated, forbidden)).toBe(false);
      }
      expect(raw).not.toContain("<all_urls>");
      expect(raw).not.toContain('"offscreen"');
    }
  });

  it("enforces Firefox 128+ gecko settings, module background.scripts, and Firefox-safe permissions", () => {
    const fx = generateTargetManifest(rootManifest, "firefox", { distRelative: true });
    expect(fx["browser_specific_settings"]).toEqual({
      gecko: {
        id: FIREFOX_GECKO_ID,
        strict_min_version: FIREFOX_STRICT_MIN_VERSION,
      },
    });
    expect(fx["background"]).toEqual({
      scripts: ["background.js"],
      type: "module",
    });
    expect(fx["minimum_chrome_version"]).toBeUndefined();
    expect(fx["incognito"]).toBe("not_allowed");
    expect(fx["permissions"]).not.toContain("debugger");
    expect(fx["permissions"]).not.toContain("tabGroups");
    expect(fx["permissions"]).not.toContain("webRequest");
    expect(fx["permissions"]).toContain("webNavigation");
    expect(fx["optional_permissions"]).toEqual(["notifications"]);
    expect(TARGET_MANIFEST_SPECS.firefox.archiveExtension).toBe("xpi");
  });

  it("enforces Safari Web Extension manifest with Safari-safe permissions and omitted incognito", () => {
    const safari = generateTargetManifest(rootManifest, "safari", { distRelative: true });
    expect(safari["minimum_chrome_version"]).toBeUndefined();
    expect(safari["browser_specific_settings"]).toBeUndefined();
    expect(Object.prototype.hasOwnProperty.call(safari, "incognito")).toBe(false);
    expect(safari["background"]).toEqual({ service_worker: "background.js", type: "module" });
    expect(safari["permissions"]).not.toContain("debugger");
    expect(safari["permissions"]).not.toContain("tabGroups");
    expect(safari["permissions"]).toContain("webNavigation");
    expect(safari["optional_permissions"]).toEqual(["notifications"]);
  });

  it("catches invalid target manifest mutations (service_worker on Firefox, forbidden host_permissions)", () => {
    const badFx = generateTargetManifest(rootManifest, "firefox", { distRelative: true });
    badFx["background"] = { service_worker: "background.js", type: "module" };
    badFx["host_permissions"] = ["<all_urls>"];
    const findings = validateTargetManifest(badFx, JSON.stringify(badFx), "firefox", "bad-fx", {
      distRelative: true,
    });
    expect(findings.some((f) => f.includes("service_worker"))).toBe(true);
    expect(findings.some((f) => f.includes("host_permissions"))).toBe(true);
    expect(findings.some((f) => f.includes("<all_urls>"))).toBe(true);
  });
});

describe("browserRuntime & auth: cross-browser detection and safe boot without Chromium-only APIs", () => {
  it.each([
    ["chrome", "131.0.0.0", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"],
    ["safari", "17.6", "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15"],
    ["firefox", "128.0", "Mozilla/5.0 (Macintosh; Intel Mac OS X 14.7; rv:128.0) Gecko/20100101 Firefox/128.0"],
    ["edge", "131.0.0.0", "Mozilla/5.0 Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0"],
  ])("classifies the %s user agent", (browserFamily, chromeVersion, userAgent) => {
    expect(detectBrowserFamilyAndVersion(userAgent)).toEqual({ browserFamily, chromeVersion });
  });

  it("tells Aside from Chrome by the extension namespaces only Aside has", () => {
    const userAgent = "Mozilla/5.0 Chrome/160.0.0.0 Safari/537.36";
    vi.stubGlobal("chrome", { ...bareBrowserApi("a".repeat(32)), asideAccount: {} });
    try {
      expect(detectBrowserFamilyAndVersion(userAgent)).toEqual({ browserFamily: "aside", chromeVersion: "160.0.0.0" });
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("validates extension IDs per browser family", () => {
    expect(validateExtensionIdForBrowser("a".repeat(32), "chrome")).toBe(true);
    expect(validateExtensionIdForBrowser("browser-bridge@goat.si", "chrome")).toBe(false);
    expect(validateExtensionIdForBrowser("browser-bridge@goat.si", "firefox")).toBe(true);
    expect(validateExtensionIdForBrowser("{12345678-1234-1234-1234-123456789abc}", "firefox")).toBe(true);
    expect(validateExtensionIdForBrowser("si.goat.browser-bridge.safari", "safari")).toBe(true);
  });

  it("boots BridgeController cleanly on minimal Safari/Firefox mock APIs without crashing", async () => {
    const minimalSafariApi: ChromeGlobalApi = {
      ...bareBrowserApi("si.goat.browser-bridge.safari"),
      webNavigation: {
        onBeforeNavigate: { addListener: vi.fn(), removeListener: vi.fn() },
        onCommitted: { addListener: vi.fn(), removeListener: vi.fn() },
      },
    };

    const caps = detectRuntimeCapabilities(minimalSafariApi);
    expect(caps).toMatchObject({ hasDebugger: false, hasTabGroups: false, hasDownloads: false, supportsOptionalDownloads: false, hasStorageSession: false, hasWebNavigation: true });
    expect([...computeAdvertisedCapabilities(caps)].sort()).toEqual(["dns_rebinding_guard", "web_navigation_guard"]);

    const controller = new BridgeController(minimalSafariApi);
    await expect(controller.start()).resolves.toBeUndefined();
    controller.nativePort.disconnect();

    // The person's pause holds in the next worker, which has no session state to read. A resume leaves a tab they took before.
    const [hear] = vi.mocked(minimalSafariApi.runtime.onMessage.addListener).mock.calls[0]!;
    const tell = (message: object) => new Promise((resolve) => hear(message, { id: minimalSafariApi.runtime.id }, resolve));
    await tell({ type: "goat.ui.take_over_tab", tabId: 5 });
    let answer = (_allowed: boolean): void => {};
    Object.assign(minimalSafariApi, { extension: { isAllowedFileSchemeAccess: vi.fn(async () => false).mockReturnValueOnce(new Promise((resolve) => (answer = resolve))) } });
    const opening = controller.tabLifecycle.openTab("t", "https://example.com/");
    const pause = tell({ type: "goat.ui.set_agent_paused", paused: true });
    await tell({ type: "goat.ui.set_agent_paused", paused: false });
    answer(false);
    await expect(opening).rejects.toMatchObject({ code: "user_in_control", nothingSent: true });
    expect([5, 6].map((tabId) => controller.humanYield.isPaused(tabId))).toEqual([true, false]);
    vi.spyOn(minimalSafariApi.storage.local, "set").mockRejectedValueOnce(new Error("full"));
    expect([await pause, await tell({ type: "goat.ui.set_agent_paused", paused: true })]).toMatchObject([{ ok: true }, { data: { agentPaused: true, agentPauseSaved: false } }]);
    expect(await tell({ type: "goat.ui.get_status" })).toMatchObject({ data: { agentPaused: true, agentPauseSaved: true } });
    for (const isReadable of [true, false]) {
      const next = new BridgeController(minimalSafariApi);
      if (!isReadable) vi.spyOn(minimalSafariApi.storage.local, "get").mockRejectedValueOnce(new Error("locked"));
      await next.start();
      next.nativePort.disconnect();
      expect([next.humanYield.isAgentPaused(), next.humanYield.isAgentPauseSaved]).toEqual([true, isReadable]);
    }
  });

  it("keeps every tab from a paused agent but those handed back since", async () => {
    const humanYield = new HumanYieldManager({ emitYield: vi.fn(), emitResume: vi.fn(), detachTabOnYield: async () => {} });
    humanYield.setAgentPause([]);
    humanYield.handBack(8);
    expect([7, 8].map((tabId) => humanYield.isPaused(tabId))).toEqual([true, false]);
    await expect(handleLifecycleReqHelper({ humanYield } as never, { v: 1, t: "lifecycle.req", reqId: "r", deadlineMs: 0, budgetMs: 0, op: "open_tab" })).rejects.toMatchObject({ code: "user_in_control", nothingSent: true });
  });

  it("runs its own copy of a page script only when the host names that very copy", () => {
    const call = { v: 1, t: "cdp.call", reqId: "r", deadlineMs: 0, budgetMs: 0, tabId: 1, method: "Runtime.callFunctionOn", params: { returnByValue: true }, effect: "read" } as const;
    const { text = "", sha256 = "" } = pageScripts["observe"] ?? {};
    expect(withCatalogScript(pageScripts, { ...call, scriptId: "observe", scriptSha256: sha256 })).toEqual({ returnByValue: true, functionDeclaration: text });
    expect(withCatalogScript(pageScripts, call)).toBe(call.params);
    for (const named of [{ scriptId: "observe" }, { scriptId: "observe", scriptSha256: "0" }, { scriptId: "constructor", scriptSha256: sha256 }]) {
      expect(() => withCatalogScript(pageScripts, { ...call, ...named })).toThrow(expect.objectContaining({ code: "NO_SCRIPT", nothingSent: true }));
    }
  });

  it("checks an upload part and says it cannot take one yet", async () => {
    const part = { uploadId: "u", seq: 0, total: 132, chunkBase64: "AA==" };
    const send = (payload: Record<string, unknown>) => handleLifecycleReqHelper({} as never, { v: 1, t: "lifecycle.req", reqId: "r", deadlineMs: 0, budgetMs: 0, op: "upload_parts", payload });
    await expect(send(part)).rejects.toMatchObject({ code: "unsupported_op", nothingSent: true });
    for (const wrong of [{ seq: 132 }, { seq: -1 }, { total: 133 }, { chunkBase64: "A".repeat(360_001) }, { fileName: 1 }]) {
      await expect(send({ ...part, ...wrong })).rejects.toMatchObject({ code: "invalid_params" });
    }
  });

  it("sends the host the window state of a tracked tab when the browser says a window changed", async () => {
    const api = bareBrowserApi("b".repeat(32));
    const events = [vi.fn(), vi.fn()] as const;
    const [onBoundsChanged, onFocusChanged] = events.map((addListener) => ({ addListener, removeListener: vi.fn() }));
    let state: chrome.windows.WindowState = "minimized";
    const controller = new BridgeController({
      ...api,
      windows: { get: async () => ({ id: 1, focused: false, incognito: false, state }), onBoundsChanged, onFocusChanged },
    } as unknown as ChromeGlobalApi);
    // The first frame is lost, so the same state is sent again.
    const sendFrame = vi.spyOn(controller.nativePort, "sendFrame").mockReturnValueOnce(false).mockReturnValue(true);
    await controller.start();
    await controller.tabLifecycle.claimUserTab({ threadKey: "thread-a", externalTabId: 1 });
    const [bounds, focus] = events.map((addListener) => addListener.mock.calls[0]?.[0] as () => void);
    for (const [at, [change, next]] of ([[bounds, "minimized"], [focus, "minimized"], [bounds, "normal"]] as const).entries()) {
      state = next;
      change?.();
      await vi.waitFor(() => expect(sendFrame).toHaveBeenCalledTimes(at + 1));
      expect(sendFrame).toHaveBeenLastCalledWith(expect.objectContaining({ t: "tab.updated", tabId: 1, minimized: next === "minimized" }));
    }
  });

  it("puts an update off while a tab is in use, and keeps the tabs a person has over it until the browser closes", async () => {
    const session = new Map<string, unknown>([[SESSION_STATE_KEY, { pausedTabIds: [7] }]]);
    const local = new Map<string, unknown>();
    const reload = vi.fn();
    let foundTargets = (_targets: []): void => {};
    let close = (_tabId: number): void => {};
    const start = async () => {
      const api = bareBrowserApi("a".repeat(32));
      const updates: Array<() => void> = [];
      const alarms: Array<(alarm: { name: string }) => void> = [];
      const area = (kept: Map<string, unknown>) => ({ get: async () => Object.fromEntries(kept), set: async (items: object) => Object.entries(items).forEach(([key, value]) => kept.set(key, value)) });
      const controller = new BridgeController({
        ...api,
        debugger: { attach: vi.fn(), sendCommand: vi.fn(), onEvent: { addListener: vi.fn() }, onDetach: { addListener: vi.fn() }, getTargets: () => new Promise((resolve) => { foundTargets = resolve; }) },
        runtime: { ...api.runtime, reload, onUpdateAvailable: { addListener: (heard: () => void) => updates.push(heard) } },
        storage: { session: area(session), local: area(local) },
        tabs: { ...api.tabs, query: async () => [{ id: 8 }, { id: 9 }, { id: 11 }], onRemoved: { addListener: (heard: typeof close) => { close = heard; } } },
        alarms: { ...api.alarms, onAlarm: { addListener: (heard: (alarm: { name: string }) => void) => alarms.push(heard) } },
      } as unknown as ChromeGlobalApi);
      const started = controller.start();
      return { controller, updates, started, wake: async () => { alarms.forEach((heard) => heard({ name: DEFERRED_RELOAD_ALARM_NAME })); await new Promise(setImmediate); } };
    };
    const first = await start();
    first.updates.forEach((heard) => heard());
    await first.started;
    await new Promise(setImmediate);
    expect(session.get(SESSION_STATE_KEY)).toMatchObject({ pausedTabIds: [7], updatePending: true });
    first.controller.nativePort.disconnect();
    const second = await start();
    await second.started;
    await second.wake();
    expect(reload).not.toHaveBeenCalled();
    const { humanYield, debuggerManager, tabLifecycle } = second.controller;
    humanYield.handBack(7);
    await second.wake();
    // Not before it is known which tabs the worker before this one left attached. Then each reason alone holds it back.
    expect(reload).not.toHaveBeenCalled();
    const reasons = [
      () => vi.spyOn(debuggerManager, "isReattaching").mockReturnValue(true),
      () => vi.spyOn(debuggerManager, "getUserCanceledTabIds").mockReturnValue([8]),
      () => vi.spyOn(humanYield, "hasAnyPausedTab").mockReturnValue(true),
      () => vi.spyOn(tabLifecycle, "isMakingTab").mockReturnValue(true),
    ];
    let lift = (): void => {};
    for (const hold of reasons) {
      const held = hold();
      lift();
      lift = () => held.mockRestore();
      foundTargets([]);
      await second.wake();
      expect(reload).not.toHaveBeenCalled();
    }
    lift();
    await second.wake();
    expect(reload).toHaveBeenCalledOnce();
    await debuggerManager.handleDebuggerDetach({ tabId: 8 }, "canceled_by_user");
    // Tab 10 closes while the extension restarts, tab 9 after it did. Tab 11 only a pause of the whole browser took.
    for (const tabId of [9, 10, 11]) await humanYield.triggerYield(tabId, "take_over_button", { alreadyDetached: true });
    humanYield.setAgentPause([11]);
    await new Promise(setImmediate);
    second.controller.nativePort.disconnect();
    for (const startsBrowser of [false, true]) {
      session.clear();
      const { controller, started } = await start();
      await started;
      if (startsBrowser) await controller.startWithBrowser();
      expect([controller.humanYield.isPaused(8), controller.debuggerManager.isUserCanceled(8)]).toEqual([!startsBrowser, !startsBrowser]);
      const paused = () => controller.humanYield.getPausedTabIds().sort();
      expect(paused()).toEqual(startsBrowser ? [] : [8, 9]);
      close(9);
      await new Promise(setImmediate);
      expect(paused()).toEqual(startsBrowser ? [] : [8]);
      controller.nativePort.disconnect();
    }
  });

  it("advertises optional downloads on Chromium MV3 even when chrome.downloads is undefined before opt-in", () => {
    const chromiumFreshApi = bareBrowserApi("a".repeat(32), {
      permissions: ["alarms", "debugger", "nativeMessaging", "storage", "tabGroups", "tabs"],
      optional_permissions: ["downloads", "notifications"],
    });
    const caps = detectRuntimeCapabilities(chromiumFreshApi);
    expect(caps.hasDownloads).toBe(false);
    expect(caps.supportsOptionalDownloads).toBe(true);
    expect(caps.supportsOptionalNotifications).toBe(true);
    expect(computeAdvertisedCapabilities(caps)).toContain("dynamic_downloads");
  });

  it("keeps passive mirror attached across notifyTurnEnded, IDLE_DETACH_MS, and humanYield while blocking agent mutations, and switches cleanly on follow-active", async () => {
    const tabs = new Map<number, chrome.tabs.Tab>([
      [10, makeTab(10, "https://docs.example/a")],
      [20, makeTab(20, "https://docs.example/b")],
      [30, makeTab(30, "https://shop.example/checkout/pay")],
    ]);
    const clock = new FakeClock();
    const detachSpy = vi.fn(async (_target: ChromeDebuggee) => {});
    const api: DebuggerChromeApi = {
      attach: vi.fn(async () => {}),
      detach: detachSpy,
      sendCommand: vi.fn(async (_target, method) =>
        method === "Page.getFrameTree" ? { frameTree: { frame: { id: "m" } } } : method === "Page.createIsolatedWorld" ? { executionContextId: 42 } : {},
      ),
      getTargets: async () => [],
      getTab: async (id) => tabs.get(id) ?? null,
      getWindow: async (id) => ({ id, focused: true, incognito: false, state: "normal" }),
      isAllowedFileSchemeAccess: async () => false,
      getExtensionId: () => OWN_EXT_ID,
    };
    let dbg!: DebuggerManager;
    const yieldMgr = new HumanYieldManager({ emitYield: () => {}, emitResume: () => {}, detachTabOnYield: async (id) => dbg.releaseAgentControl(id) }, clock);
    dbg = new DebuggerManager(api, new UrlGuard(), yieldMgr, { emitCdpEvent: () => {}, emitCdpDetach: () => {}, emitHumanYield: () => {}, emitTabRemoved: () => {} }, clock);

    await dbg.attachTab(10);
    await dbg.startPassivePreview(10);
    await dbg.notifyTurnEnded([10]);
    await clock.advanceAsync(IDLE_DETACH_MS + 50);
    await yieldMgr.triggerYield(10, "trusted_click");
    expect([dbg.isAttached(10), detachSpy.mock.calls.length]).toEqual([true, 0]);
    await expect(dbg.sendCommand(10, "Input.insertText", { text: "blocked" })).rejects.toMatchObject({ code: "user_in_control", nothingSent: true });
    await expect(dbg.sendCommand(10, "Page.startScreencast", { format: "jpeg" }, undefined, undefined, { effect: "read" })).resolves.toEqual({});

    await dbg.stopPassivePreview(10);
    expect([dbg.isAttached(10), dbg.hasActivePreviewViewers()]).toEqual([false, false]);

    await dbg.setFollowActivePreview(true, 10);
    await dbg.switchFollowActiveTab(20);
    expect([dbg.isAttached(10), dbg.isAttached(20)]).toEqual([false, true]);
    // Sensitive painted URL with harmless pendingUrl MUST still fail closed and stay sensitive.
    tabs.set(30, { ...makeTab(30, "https://shop.example/checkout/pay"), pendingUrl: "https://shop.example/done" });
    expect(redactActiveTabMetadata(tabs.get(30)!).sensitive).toBe(true);
    await dbg.switchFollowActiveTab(30);
    expect([dbg.isAttached(20), dbg.isAttached(30)]).toEqual([false, false]);
    // Child iframe attached on passive-only tab does NOT arm agent takeover watchers.
    await dbg.switchFollowActiveTab(20);
    dbg.handleDebuggerEvent({ tabId: 20 }, "Target.attachedToTarget", {
      sessionId: "child-1", targetInfo: { targetId: "f1", type: "iframe", url: "https://docs.example/embed" },
    });
    expect(yieldMgr.isPaused(20)).toBe(false);
    // Concurrent follow switch 20 -> 10 -> disable leaves zero leaked attachments.
    await Promise.all([dbg.switchFollowActiveTab(10), dbg.setFollowActivePreview(false)]);
    expect([dbg.isAttached(10), dbg.isAttached(20), dbg.hasActivePreviewViewers()]).toEqual([false, false, false]);
  });

  it("enforces agent lease during attach, stops iframe watchers on turn end while mirrored, and treats late screencast cleanup as a detached no-op", async () => {
    const tabs = new Map<number, chrome.tabs.Tab>([
      [10, makeTab(10, "https://docs.example/a")],
      [20, makeTab(20, "https://docs.example/b")],
    ]);
    const clock = new FakeClock();
    const yieldSpy = vi.fn();
    let releasePageEnable: (() => void) | null = null;
    const iframeResolvers: Array<(v: Record<string, unknown>) => void> = [];
    let failNextAttach = false;
    const attachSpy = vi.fn(async () => {
      if (failNextAttach) {
        failNextAttach = false;
        throw new Error("attach boom");
      }
    });
    const sendCommand = vi.fn(async (target: ChromeDebuggee, method: string, params?: Record<string, unknown>) => {
      if (method === "Page.enable" && target.sessionId === undefined && releasePageEnable === null) {
        await new Promise<void>((resolve) => { releasePageEnable = resolve; });
      }
      if (method === "Page.getFrameTree") {
        return target.sessionId
          ? { frameTree: { frame: { id: `f-${target.sessionId}` } } }
          : { frameTree: { frame: { id: "main-1" } } };
      }
      if (method === "Page.createIsolatedWorld") return { executionContextId: 7 };
      if (method === "Runtime.evaluate" && params?.["awaitPromise"] === true && target.sessionId) {
        return new Promise<Record<string, unknown>>((resolve) => { iframeResolvers.push(resolve); });
      }
      return {};
    });
    const api: DebuggerChromeApi = {
      attach: attachSpy,
      detach: vi.fn(async () => {}),
      sendCommand,
      getTargets: async () => [],
      getTab: async (id) => tabs.get(id) ?? null,
      getWindow: async (id) => ({ id, focused: true, incognito: false, state: "normal" }),
      isAllowedFileSchemeAccess: async () => false,
      getExtensionId: () => OWN_EXT_ID,
    };
    let dbg!: DebuggerManager;
    const yieldMgr = new HumanYieldManager({
      emitYield: yieldSpy,
      emitResume: () => {},
      detachTabOnYield: async (id) => dbg.releaseAgentControl(id),
      sendIsolatedEval: (id, expr, awaitP, frame) => dbg.evaluateInIsolatedWorld(id, expr, awaitP, frame),
    }, clock);
    dbg = new DebuggerManager(api, new UrlGuard(), yieldMgr, { emitCdpEvent: () => {}, emitCdpDetach: () => {}, emitHumanYield: () => {}, emitTabRemoved: () => {} }, clock);

    // Agent lease is active during attach setup, so an iframe appearing mid-attach gets watched.
    const attaching = dbg.attachTab(10);
    await vi.waitFor(() => expect(releasePageEnable).not.toBeNull());
    expect(dbg.isAgentLeased(10)).toBe(true);
    dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "child-mid", targetInfo: { targetId: "t-mid", type: "iframe", url: "https://embed.example/x" },
    });
    await vi.waitFor(() => expect(iframeResolvers.length).toBe(1));
    releasePageEnable!();
    await attaching;
    // Failed attach rolls back agent lease so the tab is not stuck leased.
    failNextAttach = true;
    await expect(dbg.attachTab(20)).rejects.toMatchObject({ code: "attach_failed" });
    expect(dbg.isAgentLeased(20)).toBe(false);

    // After notifyTurnEnded while passive mirror keeps tab 10 attached, an iframe click does not pause or lock out next turn.
    await dbg.startPassivePreview(10);
    await dbg.notifyTurnEnded([10]);
    expect([dbg.isAttached(10), dbg.isAgentLeased(10)]).toEqual([true, false]);
    iframeResolvers[0]!({ result: { value: "pointerdown" } });
    await new Promise(setImmediate);
    expect([yieldMgr.isPaused(10), yieldSpy.mock.calls.length]).toEqual([false, 0]);
    await expect(dbg.attachTab(10)).resolves.toMatchObject({ externalTabId: 10 });

    // Stopping a turn while an agent command is queued must clear the lease and re-arm watchers on the next turn.
    const queuedCmd = dbg.sendCommand(10, "Page.getLayoutMetrics");
    const ending = dbg.notifyTurnEnded([10]);
    await Promise.all([queuedCmd, ending]);
    expect([dbg.isAttached(10), dbg.isAgentLeased(10)]).toEqual([true, false]);
    const evalsBeforeNextTurn = sendCommand.mock.calls.filter(([, m]) => m === "Runtime.evaluate").length;
    await dbg.attachTab(10);
    expect(sendCommand.mock.calls.filter(([, m]) => m === "Runtime.evaluate").length).toBeGreaterThan(evalsBeforeNextTurn);

    // Canceling from Chrome's bar, handing back, reconnecting passive mirror, then agent attach must re-arm watchers.
    await dbg.handleDebuggerDetach({ tabId: 10 }, "canceled_by_user");
    expect(dbg.isAgentLeased(10)).toBe(false);
    dbg.resetTabControlStateAfterHandBack(10);
    yieldMgr.handBack(10);
    await dbg.startPassivePreview(10);
    const evalsBeforeReattach = sendCommand.mock.calls.filter(([, m]) => m === "Runtime.evaluate").length;
    await dbg.attachTab(10);
    expect(sendCommand.mock.calls.filter(([, m]) => m === "Runtime.evaluate").length).toBeGreaterThan(evalsBeforeReattach);

    // Late screencast cleanup after mirror ends must not re-attach or take an agent lease.
    await dbg.notifyTurnEnded([10]);
    await dbg.stopPassivePreview(10);
    expect(dbg.isAttached(10)).toBe(false);
    const attachesBefore = attachSpy.mock.calls.length;
    await expect(dbg.sendCommand(10, "Page.stopScreencast", {}, undefined, undefined, { effect: "read" })).resolves.toEqual({});
    await expect(dbg.sendCommand(10, "Page.screencastFrameAck", { sessionId: 1 }, undefined, undefined, { effect: "read" })).resolves.toEqual({});
    expect([dbg.isAttached(10), dbg.isAgentLeased(10), attachSpy.mock.calls.length]).toEqual([false, false, attachesBefore]);

    // Refused preview.start on a sensitive page followed by navigation must never let live-view reads take an agent lease.
    tabs.set(20, makeTab(20, "https://shop.example/checkout/pay"));
    await expect(dbg.startPassivePreview(20)).rejects.toMatchObject({ code: "sensitive_surface" });
    tabs.set(20, makeTab(20, "https://shop.example/done"));
    await expect(dbg.sendCommand(20, "Page.startScreencast", { format: "jpeg" }, undefined, undefined, { effect: "read" })).rejects.toMatchObject({ code: "capture_surface_unavailable", nothingSent: true });
    await expect(dbg.sendCommand(20, "Page.captureScreenshot", {}, undefined, undefined, { effect: "read" })).rejects.toMatchObject({ code: "capture_surface_unavailable", nothingSent: true });
    expect([dbg.isAttached(20), dbg.isAgentLeased(20)]).toEqual([false, false]);
  });
});
