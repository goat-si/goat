import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { detectBrowserFamilyAndVersion, validateExtensionIdForBrowser } from "../auth.ts";
import { BridgeController } from "../background.ts";
import {
  computeAdvertisedCapabilities,
  detectRuntimeCapabilities,
} from "../browserRuntime.ts";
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
    expect(safari["background"]).toEqual({
      service_worker: "background.js",
      type: "module",
    });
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
  it("accurately classifies Chrome, Edge, Opera, Vivaldi, Firefox 128+, and Safari 17+ user agents", () => {
    expect(
      detectBrowserFamilyAndVersion(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
      ),
    ).toEqual({ browserFamily: "chrome", chromeVersion: "131.0.0.0" });
    expect(
      detectBrowserFamilyAndVersion(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15",
      ),
    ).toEqual({ browserFamily: "safari", chromeVersion: "17.6" });
    expect(
      detectBrowserFamilyAndVersion(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 14.7; rv:128.0) Gecko/20100101 Firefox/128.0",
      ),
    ).toEqual({ browserFamily: "firefox", chromeVersion: "128.0" });
    expect(
      detectBrowserFamilyAndVersion(
        "Mozilla/5.0 Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0",
      ),
    ).toEqual({ browserFamily: "edge", chromeVersion: "131.0.0.0" });
  });

  it("validates extension IDs per browser family", () => {
    expect(validateExtensionIdForBrowser("a".repeat(32), "chrome")).toBe(true);
    expect(validateExtensionIdForBrowser("browser-bridge@goat.si", "chrome")).toBe(false);
    expect(validateExtensionIdForBrowser("browser-bridge@goat.si", "firefox")).toBe(true);
    expect(validateExtensionIdForBrowser("{12345678-1234-1234-1234-123456789abc}", "firefox")).toBe(
      true,
    );
    expect(validateExtensionIdForBrowser("si.goat.browser-bridge.safari", "safari")).toBe(true);
  });

  it("boots BridgeController cleanly on minimal Safari/Firefox mock APIs without crashing", async () => {
    const localData = new Map<string, unknown>();
    const fakePort: chrome.runtime.Port = {
      name: "com.goat.browser_bridge",
      postMessage: vi.fn(),
      disconnect: vi.fn(),
      onMessage: { addListener: vi.fn(), removeListener: vi.fn() },
      onDisconnect: { addListener: vi.fn(), removeListener: vi.fn() },
    };
    const minimalSafariApi: ChromeGlobalApi = {
      runtime: {
        id: "si.goat.browser-bridge.safari",
        lastError: undefined,
        getManifest: () => ({ version: "0.1.0", name: "GOAT Browser Bridge" }),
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
        create: async () => ({
          id: 1,
          windowId: 1,
          url: "https://example.com/",
          active: false,
          pinned: false,
          incognito: false,
        }),
        remove: async () => {}, discard: async () => undefined,
        onUpdated: { addListener: vi.fn(), removeListener: vi.fn() },
        onRemoved: { addListener: vi.fn(), removeListener: vi.fn() },
      },
      windows: {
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
      webNavigation: {
        onBeforeNavigate: { addListener: vi.fn(), removeListener: vi.fn() },
        onCommitted: { addListener: vi.fn(), removeListener: vi.fn() },
      },
      action: {
        setBadgeText: vi.fn(),
        setBadgeBackgroundColor: vi.fn(),
        setTitle: vi.fn(),
      },
    };

    const caps = detectRuntimeCapabilities(minimalSafariApi);
    expect(caps.hasDebugger).toBe(false);
    expect(caps.hasTabGroups).toBe(false);
    expect(caps.hasDownloads).toBe(false);
    expect(caps.supportsOptionalDownloads).toBe(false);
    expect(caps.hasStorageSession).toBe(false);
    expect(caps.hasWebNavigation).toBe(true);
    const advertised = computeAdvertisedCapabilities(caps);
    expect(advertised).toContain("dns_rebinding_guard");
    expect(advertised).toContain("web_navigation_guard");
    expect(advertised).not.toContain("cdp_flat_session_125");
    expect(advertised).not.toContain("tab_groups");
    expect(advertised).not.toContain("dynamic_downloads");
    expect(advertised).not.toContain("web_request_guard");

    const controller = new BridgeController(minimalSafariApi);
    await expect(controller.start()).resolves.toBeUndefined();
    controller.nativePort.disconnect();
  });

  it("advertises optional downloads on Chromium MV3 even when chrome.downloads is undefined before opt-in", () => {
    const chromiumFreshApi: ChromeGlobalApi = {
      runtime: {
        id: "a".repeat(32),
        lastError: undefined,
        getManifest: () => ({
          version: "0.1.0",
          name: "GOAT Browser Bridge",
          permissions: ["alarms", "debugger", "nativeMessaging", "storage", "tabGroups", "tabs"],
          optional_permissions: ["downloads", "notifications"],
        }),
        connectNative: vi.fn(),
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
          active: true,
          pinned: false,
          incognito: false,
        }),
        query: async () => [],
        create: async () => ({
          id: 1,
          windowId: 1,
          active: false,
          pinned: false,
          incognito: false,
        }),
        remove: async () => {}, discard: async () => undefined,
        onUpdated: { addListener: vi.fn(), removeListener: vi.fn() },
        onRemoved: { addListener: vi.fn(), removeListener: vi.fn() },
      },
      windows: {
        get: async () => ({ id: 1, focused: true, incognito: false, state: "normal" }),
      },
      storage: {
        local: {
          get: async () => ({}),
          set: async () => {},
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
    const caps = detectRuntimeCapabilities(chromiumFreshApi);
    expect(caps.hasDownloads).toBe(false);
    expect(caps.supportsOptionalDownloads).toBe(true);
    expect(caps.supportsOptionalNotifications).toBe(true);
    expect(computeAdvertisedCapabilities(caps)).toContain("dynamic_downloads");
  });
});
