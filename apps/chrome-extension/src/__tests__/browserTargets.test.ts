// discipline-allow: test-bloat-ratio covers popupPortHub.ts, popupSubscription.ts, backgroundState.ts and backgroundRoutes.ts across folders
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import pageScripts from "virtual:goat2-page-scripts";
import { detectBrowserFamilyAndVersion, validateExtensionIdForBrowser } from "../auth.ts";
import { BridgeController, DEFERRED_RELOAD_ALARM_NAME, SESSION_STATE_KEY } from "../background.ts";
import { handleLifecycleReqHelper, withCatalogScript } from "../backgroundRoutes.ts";
import { computeAdvertisedCapabilities, detectRuntimeCapabilities } from "../browserRuntime.ts";
import { HumanYieldManager } from "../humanYield.ts";
import { createPopupSubscription } from "../popup/popupSubscription.ts";
import { attachPopupPortHub, broadcastPopupSnapshot } from "../popupPortHub.ts";
import { POPUP_PORT_NAME, type BridgeUiSnapshot, type PopupPushMessage } from "../protocol.ts";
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
    ["edge", "131.0.0.0", "Mozilla/5.0 Chrome/131.0.0.0 Mobile Safari/537.36 EdgA/131.0.0.0"],
    ["opera", "131.0.0.0", "Mozilla/5.0 Chrome/131.0.0.0 Safari/537.36 OPR/114.0.0.0"],
    ["vivaldi", "131.0.0.0", "Mozilla/5.0 Chrome/131.0.0.0 Safari/537.36 Vivaldi/7.0.3495.6"],
    ["brave", "131.0.0.0", "Mozilla/5.0 Chrome/131.0.0.0 Safari/537.36 Brave/1.71.114"],
    ["arc", "131.0.0.0", "Mozilla/5.0 Chrome/131.0.0.0 Safari/537.36 Arc/1.68.0"],
    ["aside", "160.0.0.0", "Mozilla/5.0 Chrome/160.0.0.0 Safari/537.36 Aside/1.2.0"],
    ["chromium", "131.0.6778.85", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chromium/131.0.6778.85 Safari/537.36"],
  ])("classifies the %s user agent", (browserFamily, chromeVersion, userAgent) => {
    expect(detectBrowserFamilyAndVersion(userAgent)).toEqual({ browserFamily, chromeVersion });
  });

  it("distinguishes Brave, Arc, Vivaldi, Opera, Edge, Aside, Chromium, and Chrome via runtime hints and brands", () => {
    const ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/132.0.0.0 Safari/537.36";
    const check = (nav: Record<string, unknown>, browserFamily: string) => {
      vi.stubGlobal("navigator", { userAgent: ua, ...nav });
      try { expect(detectBrowserFamilyAndVersion(ua), browserFamily).toEqual({ browserFamily, chromeVersion: "132.0.0.0" }); } finally { vi.unstubAllGlobals(); }
    };
    check({ brave: { isBrave: async () => true } }, "brave");
    for (const [family, brand] of [["brave", "Brave"], ["arc", "Arc"], ["vivaldi", "Vivaldi"], ["opera", "Opera"], ["edge", "Microsoft Edge"], ["aside", "Aside"], ["chromium", null], ["chrome", "Google Chrome"]] as const)
      check({ userAgentData: { brands: [{ brand: "Not_A Brand", version: "24" }, { brand: "Chromium", version: "132" }, ...(brand ? [{ brand, version: "132" }] : [])] } }, family);
    vi.stubGlobal("chrome", { ...bareBrowserApi("a".repeat(32)), asideAccount: {} });
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 Chromium/160.0.0.0 Safari/537.36", userAgentData: { brands: [{ brand: "Chromium", version: "160" }] } });
    try { expect(detectBrowserFamilyAndVersion("Mozilla/5.0 Chromium/160.0.0.0 Safari/537.36")).toEqual({ browserFamily: "aside", chromeVersion: "160.0.0.0" }); } finally { vi.unstubAllGlobals(); }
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

  it("pushes live popup snapshots over chrome.runtime.connect without polling and cleans up on disconnect", async () => {
    const extId = "c".repeat(32);
    const connectListeners: Array<(port: chrome.runtime.Port) => void> = [];
    const base = bareBrowserApi(extId);
    const api: ChromeGlobalApi = {
      ...base,
      runtime: {
        ...base.runtime,
        onConnect: {
          addListener: (cb) => { connectListeners.push(cb); },
          removeListener: (cb) => {
            const idx = connectListeners.indexOf(cb);
            if (idx >= 0) connectListeners.splice(idx, 1);
          },
        },
      },
    };
    const controller = new BridgeController(api);
    await controller.start();
    // onConnect registered synchronously once.
    expect(connectListeners).toHaveLength(1);

    const makePort = (name: string, senderId: string) => {
      const messages: unknown[] = [];
      const disconnectListeners: Array<() => void> = [];
      const port: chrome.runtime.Port = {
        name,
        sender: { id: senderId },
        postMessage: vi.fn((msg) => { messages.push(msg); }),
        disconnect: vi.fn(),
        onMessage: { addListener: vi.fn(), removeListener: vi.fn() },
        onDisconnect: {
          addListener: (cb) => { disconnectListeners.push(cb); },
          removeListener: (cb) => {
            const idx = disconnectListeners.indexOf(cb);
            if (idx >= 0) disconnectListeners.splice(idx, 1);
          },
        },
      };
      return {
        port,
        messages,
        disconnectListeners,
        close: () => { for (const cb of [...disconnectListeners]) cb(); },
      };
    };

    // Foreign extension ID and unknown port names are ignored.
    const foreign = makePort(POPUP_PORT_NAME, "d".repeat(32));
    const other = makePort("unrelated.port", extId);
    connectListeners[0]?.(foreign.port);
    connectListeners[0]?.(other.port);
    await new Promise(setImmediate);
    expect(foreign.messages).toHaveLength(0);
    expect(other.messages).toHaveLength(0);

    // Legitimate popup port receives initial snapshot push and live pushes on state mutations.
    const popup = makePort(POPUP_PORT_NAME, extId);
    connectListeners[0]?.(popup.port);
    await vi.waitFor(() => expect(popup.messages.length).toBeGreaterThanOrEqual(1));
    expect((popup.messages.at(-1) as PopupPushMessage)).toMatchObject({
      type: "goat.ui.snapshot",
      snapshot: { agentPaused: false },
    });

    const beforeCount = popup.messages.length;
    const [hear] = vi.mocked(api.runtime.onMessage.addListener).mock.calls[0]!;
    await new Promise((resolve) => hear({ type: "goat.ui.set_agent_paused", paused: true }, { id: extId }, resolve));
    await vi.waitFor(() => expect(popup.messages.length).toBeGreaterThan(beforeCount));
    expect((popup.messages.at(-1) as PopupPushMessage).snapshot.agentPaused).toBe(true);

    // Disconnecting removes the port and prevents any subsequent deliveries.
    const countAtClose = popup.messages.length;
    popup.close();
    expect(popup.disconnectListeners).toHaveLength(0);
    await new Promise((resolve) => hear({ type: "goat.ui.set_agent_paused", paused: false }, { id: extId }, resolve));
    await new Promise(setImmediate);
    expect(popup.messages.length).toBe(countAtClose);
    controller.nativePort.disconnect();
  });

  it("subscribes popup via runtime.connect with bounded reconnect, fallback, and zero polling timers", async () => {
    const snapshots: Array<BridgeUiSnapshot | null> = [];
    const fetchSnapshot = vi.fn(async (): Promise<BridgeUiSnapshot | null> => null);
    const scheduled: Array<{ fn: () => void; ms: number }> = [];
    const clearTimer = vi.fn();
    const ports: Array<{
      readonly port: chrome.runtime.Port;
      emitMessage(msg: unknown): void;
      emitDisconnect(): void;
    }> = [];
    const connect = vi.fn(() => {
      const onMsg: Array<(m: unknown) => void> = [];
      const onDisc: Array<() => void> = [];
      const port: chrome.runtime.Port = {
        name: POPUP_PORT_NAME,
        postMessage: vi.fn(),
        disconnect: vi.fn(),
        onMessage: {
          addListener: (cb) => { onMsg.push(cb); },
          removeListener: (cb) => { const i = onMsg.indexOf(cb); if (i >= 0) onMsg.splice(i, 1); },
        },
        onDisconnect: {
          addListener: (cb) => { onDisc.push(cb); },
          removeListener: (cb) => { const i = onDisc.indexOf(cb); if (i >= 0) onDisc.splice(i, 1); },
        },
      };
      const entry = {
        port,
        emitMessage: (msg: unknown) => { for (const cb of [...onMsg]) cb(msg); },
        emitDisconnect: () => { for (const cb of [...onDisc]) cb(); },
      };
      ports.push(entry);
      return port;
    });
    const fakeSnap = { status: "on", agentPaused: false } as unknown as BridgeUiSnapshot;
    const api = { ...bareBrowserApi("e".repeat(32)), runtime: { ...bareBrowserApi("e".repeat(32)).runtime, connect } };

    const setIntervalSpy = vi.spyOn(globalThis, "setInterval");
    try {
      const sub = createPopupSubscription({
        api,
        onSnapshot: (s) => snapshots.push(s),
        fetchSnapshot,
        setTimer: (fn, ms) => {
          scheduled.push({ fn, ms });
          return scheduled.length as unknown as ReturnType<typeof setTimeout>;
        },
        clearTimer,
      });
      sub.start();
      expect(connect).toHaveBeenCalledWith({ name: POPUP_PORT_NAME });
      expect(setIntervalSpy).not.toHaveBeenCalled();

      ports[0]?.emitMessage({ type: "goat.ui.snapshot", snapshot: fakeSnap });
      expect(snapshots).toEqual([fakeSnap]);
      expect(fetchSnapshot).not.toHaveBeenCalled();

      // Mid-session SW disconnect triggers bounded exponential backoff reconnect.
      ports[0]?.emitDisconnect();
      expect(scheduled.map((s) => s.ms)).toEqual([250]);
      scheduled.shift()?.fn();
      expect(connect).toHaveBeenCalledTimes(2);
      ports[1]?.emitDisconnect();
      expect(scheduled.map((s) => s.ms)).toEqual([500]);

      // Dispose clears pending timer and disconnects cleanly.
      sub.dispose();
      expect(clearTimer).toHaveBeenCalledTimes(1);

      // Pause persistence retry runs ONLY while agentPaused && !agentPauseSaved and cancels once saved.
      const retryScheduled: Array<{ fn: () => void; ms: number }> = [];
      const retryCleared = vi.fn();
      const retryFetch = vi.fn(async (): Promise<BridgeUiSnapshot | null> => null);
      const retrySub = createPopupSubscription({
        api,
        onSnapshot: () => {},
        fetchSnapshot: retryFetch,
        setTimer: (fn, ms) => {
          retryScheduled.push({ fn, ms });
          return retryScheduled.length as unknown as ReturnType<typeof setTimeout>;
        },
        clearTimer: retryCleared,
      });
      retrySub.syncPauseRetry({ status: "on", agentPaused: false, agentPauseSaved: true } as unknown as BridgeUiSnapshot);
      expect(retryScheduled).toHaveLength(0);
      retrySub.syncPauseRetry({ status: "on", agentPaused: true, agentPauseSaved: false } as unknown as BridgeUiSnapshot);
      expect(retryScheduled.map((s) => s.ms)).toEqual([1500]);
      // Repeated unsaved pushes must not reset/starve the armed retry timer.
      retrySub.syncPauseRetry({ status: "on", agentPaused: true, agentPauseSaved: false } as unknown as BridgeUiSnapshot);
      expect(retryScheduled.map((s) => s.ms)).toEqual([1500]);
      expect(retryCleared).not.toHaveBeenCalled();
      retryScheduled.shift()?.fn();
      expect(retryFetch).toHaveBeenCalledTimes(1);
      retrySub.syncPauseRetry({ status: "on", agentPaused: true, agentPauseSaved: true } as unknown as BridgeUiSnapshot);
      expect(retryScheduled).toHaveLength(0);
      retrySub.dispose();

      // When runtime.connect is unavailable, falls back once to fetchSnapshot with zero polling.
      const fallbackFetch = vi.fn(async (): Promise<BridgeUiSnapshot | null> => null);
      const fallbackSub = createPopupSubscription({
        api: bareBrowserApi("f".repeat(32)),
        onSnapshot: () => {},
        fetchSnapshot: fallbackFetch,
      });
      fallbackSub.start();
      expect(fallbackFetch).toHaveBeenCalledTimes(1);
      expect(setIntervalSpy).not.toHaveBeenCalled();
      fallbackSub.dispose();

      // Monotonic snapshot ordering: slower in-flight buildSnapshot cannot overwrite a newer broadcastPopupSnapshot.
      const orderListeners: Array<(port: chrome.runtime.Port) => void> = [];
      const orderBase = bareBrowserApi("g".repeat(32));
      const orderApi: ChromeGlobalApi = {
        ...orderBase,
        runtime: {
          ...orderBase.runtime,
          onConnect: { addListener: (cb) => { orderListeners.push(cb); }, removeListener: () => {} },
        },
      };
      let resolveSlow!: (s: BridgeUiSnapshot) => void;
      attachPopupPortHub(orderApi, Promise.resolve(), () => new Promise<BridgeUiSnapshot>((r) => { resolveSlow = r; }));
      const delivered: PopupPushMessage[] = [];
      orderListeners[0]?.({
        name: POPUP_PORT_NAME,
        sender: { id: "g".repeat(32) },
        postMessage: (m) => { delivered.push(m as PopupPushMessage); },
        disconnect: vi.fn(),
        onMessage: { addListener: vi.fn(), removeListener: vi.fn() },
        onDisconnect: { addListener: vi.fn(), removeListener: vi.fn() },
      });
      await Promise.resolve();
      const newer = { status: "on", agentPaused: true } as unknown as BridgeUiSnapshot;
      const stale = { status: "on", agentPaused: false } as unknown as BridgeUiSnapshot;
      broadcastPopupSnapshot(orderApi, newer);
      resolveSlow(stale);
      await new Promise(setImmediate);
      expect(delivered.map((m) => m.snapshot)).toEqual([newer]);
    } finally {
      setIntervalSpy.mockRestore();
    }
  });
});
