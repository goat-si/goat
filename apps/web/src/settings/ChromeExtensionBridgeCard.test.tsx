// @vitest-environment jsdom
import { StrictMode, act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ChromeExtensionBridgeCard } from "./ChromeExtensionBridgeCard.tsx";
import type { ChromeBridgeStatusPayload } from "./chromeBridgeStore.ts";

vi.mock("../host/hostHttpBase.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../host/hostHttpBase.ts")>()),
  hostHttpBase: () => "http://127.0.0.1:4242",
  hostAuthToken: () => "test-token",
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function samplePayload(overrides: Partial<ChromeBridgeStatusPayload> = {}): ChromeBridgeStatusPayload {
  return {
    channel: "stable",
    hostName: "com.goat.browser_bridge",
    os: "macos",
    brokerState: "running",
    wrapperExists: true,
    wrapperPath: "~/.goat2/chrome-bridge/goat2-chrome-native-host",
    defaultExtensionId: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    allowedExtensionIds: ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
    connectedProfiles: [
      {
        profileKey: "work-profile",
        profileLabel: "Work Profile",
        browserFamily: "chrome",
        chromeVersion: "136.0.0",
        extensionId: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        extensionVersion: "0.2.0",
        attachedTabCount: 2,
        fileSchemeAccess: false,
      },
    ],
    browsers: [
      {
        browserId: "chrome",
        displayName: "Google Chrome",
        detected: true,
        installed: true,
        wrapperMatches: true,
        ownedByOtherInstall: false,
        needsRepair: false,
        manifestPath: "~/Library/Application Support/Google/Chrome/NativeMessagingHosts/com.goat.browser_bridge.json",
        extensionIds: ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
      },
      {
        browserId: "arc",
        displayName: "Arc",
        detected: true,
        installed: false,
        wrapperMatches: false,
        ownedByOtherInstall: false,
        needsRepair: false,
        manifestPath: "~/Library/Application Support/Arc/User Data/NativeMessagingHosts/com.goat.browser_bridge.json",
        extensionIds: [],
      },
    ],
    doctorChecks: [
      { id: "native_host_wrapper", status: "ok" },
      { id: "native_messaging_manifests", status: "ok" },
      { id: "host_bridge_daemon", status: "ok" },
    ],
    ...overrides,
  };
}

function jsonResp(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

describe("ChromeExtensionBridgeCard", () => {
  it("handles 409 owned_by_other_install with explicit takeover confirmation and forwards ?machine= on remote scopes", async () => {
    const fetchSpy = vi
      .spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(
        jsonResp(
          samplePayload({
            connectedProfiles: [],
            wrapperExists: false,
            browsers: [
              {
                browserId: "chrome",
                displayName: "Google Chrome",
                detected: true,
                installed: true,
                wrapperMatches: false,
                ownedByOtherInstall: true,
                needsRepair: false,
                manifestPath: "~/Library/Application Support/Google/Chrome/NativeMessagingHosts/com.goat.browser_bridge.json",
                extensionIds: [],
              },
            ],
          }),
        ),
      )
      .mockResolvedValueOnce(
        jsonResp(
          {
            error: {
              code: "owned_by_other_install",
              message: "Another GOAT installation owns Chrome.",
              browsers: ["Google Chrome"],
            },
          },
          409,
        ),
      )
      .mockResolvedValueOnce(jsonResp(samplePayload({ connectedProfiles: [] })));

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => {
      root.render(
        createElement(ChromeExtensionBridgeCard, {
          remoteMachineId: "mac-studio",
          isAllEnvironments: false,
          hostAvailable: true,
          scopeGeneration: 2,
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    expect(fetchSpy.mock.calls[0]?.[0]).toContain("/api/browser/chrome-bridge/status?machine=mac-studio");
    expect(container.textContent).toContain("Owned by another install");

    // Clicking Install triggers 409 conflict banner.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-chrome-bridge-install]")!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(container.querySelector("[data-chrome-bridge-takeover-alert]")?.textContent).toContain("Google Chrome");

    // Confirming Take over sends takeOver: true to the remote machine.
    await act(async () => {
      container.querySelector<HTMLButtonElement>("[data-chrome-bridge-takeover-confirm]")!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    const thirdCall = fetchSpy.mock.calls[2];
    expect(thirdCall?.[0]).toContain("/api/browser/chrome-bridge/install?machine=mac-studio");
    expect(JSON.parse(String(thirdCall?.[1]?.body))).toMatchObject({ takeOver: true });
    expect(container.querySelector("[data-chrome-bridge-takeover-alert]")).toBeNull();
    expect(container.textContent).toContain("Installed");
  });

  it("asks before it uninstalls, names only the browsers this install owns, and forgets the question with the scope", async () => {
    const [chrome, arc] = samplePayload().browsers;
    if (!chrome || !arc) throw new Error("the sample has two browsers");
    const installed = samplePayload({ browsers: [chrome, { ...arc, installed: true, ownedByOtherInstall: true }] });
    let payload = installed;
    let refuseInstall = false;
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      if (String(input).includes("/uninstall")) payload = samplePayload({ browsers: [{ ...chrome, installed: false, wrapperMatches: false }] });
      else if (String(input).includes("/install")) {
        if (refuseInstall) return jsonResp({ error: { code: "owned_by_other_install", message: "Arc is taken.", browsers: ["Arc"] } }, 409);
        payload = installed;
      }
      return jsonResp(payload);
    });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    const settle = async () => { for (let i = 0; i < 6; i += 1) await Promise.resolve(); };
    const show = (scopeGeneration: number) => act(async () => {
      root.render(createElement(ChromeExtensionBridgeCard, { remoteMachineId: "mac-studio", isAllEnvironments: false, hostAvailable: true, scopeGeneration }));
      await settle();
    });
    const click = (attribute: string) => act(async () => {
      container.querySelector<HTMLButtonElement>("[" + attribute + "]")?.click();
      await settle();
    });
    const question = () => container.querySelector("[data-chrome-bridge-uninstall-alert]");
    const uninstalls = () => fetchSpy.mock.calls.filter(([input]) => String(input).includes("/uninstall"));

    await show(301);
    await click("data-chrome-bridge-uninstall");
    expect(question()?.getAttribute("role")).toBe("alert");
    expect(question()?.textContent).toContain("Google Chrome");
    expect(question()?.textContent).not.toContain("Arc");
    await click("data-chrome-bridge-uninstall-cancel");
    expect(question()).toBeNull();
    expect(document.activeElement?.hasAttribute("data-chrome-bridge-uninstall")).toBe(true);

    // One question at a time: asking to uninstall answers an open takeover question with no.
    refuseInstall = true;
    await click("data-chrome-bridge-install");
    expect(container.querySelector("[data-chrome-bridge-takeover-alert]")).not.toBeNull();
    refuseInstall = false;
    await click("data-chrome-bridge-uninstall");
    expect(container.querySelector("[data-chrome-bridge-takeover-alert]")).toBeNull();
    expect(question()).not.toBeNull();
    await click("data-chrome-bridge-uninstall-cancel");

    await click("data-chrome-bridge-uninstall");
    await show(302);
    expect(question()).toBeNull();
    await show(301);
    expect(question()).toBeNull();
    expect(uninstalls()).toHaveLength(0);

    await click("data-chrome-bridge-uninstall");
    await click("data-chrome-bridge-uninstall-confirm");
    expect(uninstalls()).toHaveLength(1);
    expect(String(uninstalls()[0]?.[0])).toContain("?machine=mac-studio");
    expect(question()).toBeNull();
    await click("data-chrome-bridge-install");
    expect(container.querySelector("[data-chrome-bridge-uninstall]")).not.toBeNull();
    expect(question()).toBeNull();
  });

  it("gets the extension from the store, or from a folder with a guide that ends connected", async () => {
    const extensionId = "bcdefghijklmnopabcdefghijklmnopa";
    const chromeWebStoreUrl = "https://chromewebstore.google.com/detail/goat-browser-bridge/fodmohimalfkpfejpkcfcjmibgjncleo";
    const openExternal = vi.fn().mockResolvedValue(true);
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("goat2Desktop", { openExternal, revealInFinder });
    const path = "/Users/me/Downloads/goat-browser-bridge-extension";
    let saves = 0;
    const installs: unknown[] = [];
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      const url = String(input);
      if (url.includes("/download-extension")) {
        saves += 1;
        if (saves === 1) return jsonResp({ error: { code: "extension_not_saved", message: "Downloads is locked." } }, 500);
        return jsonResp({ displayPath: "~/Downloads/goat-browser-bridge-extension", path, version: "0.1.1" });
      }
      if (url.includes("/install")) {
        installs.push((JSON.parse(String(init?.body)) as { extensionId?: string }).extensionId);
        const [profile] = samplePayload().connectedProfiles;
        if (!profile) throw new Error("the sample has a profile");
        return jsonResp(samplePayload({ chromeWebStoreUrl, connectedProfiles: [{ ...profile, extensionId }] }));
      }
      return jsonResp(samplePayload({ chromeWebStoreUrl, connectedProfiles: [] }));
    });
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    };
    const settle = async () => { for (let i = 0; i < 8; i += 1) await Promise.resolve(); };
    const find = <T extends HTMLElement>(selector: string) => container.querySelector<T>(selector);
    const click = (selector: string) => act(async () => {
      find(selector)?.click();
      await settle();
    });
    await act(async () => {
      root.render(createElement(ChromeExtensionBridgeCard, { remoteMachineId: null, isAllEnvironments: false, hostAvailable: true, scopeGeneration: 401 }));
      await settle();
    });

    await click("[data-extension-store]");
    expect(openExternal).toHaveBeenCalledWith(chromeWebStoreUrl);

    await click("[data-extension-download]");
    expect(find("[role=dialog] [role=alert]")?.textContent).toContain("Downloads is locked.");
    await click("[data-extension-guide-failed] + div button");
    expect(find("[data-extension-guide-folder]")?.textContent).toContain("~/Downloads/goat-browser-bridge-extension");
    await click("[data-extension-guide-open-folder]");
    expect(revealInFinder).toHaveBeenCalledWith(path);

    const type = (value: string) => act(async () => {
      const input = find<HTMLInputElement>("[role=dialog] input");
      if (!input) throw new Error("the guide asks for the ID");
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await settle();
    });
    await type("nope");
    await click("[data-extension-guide-connect]");
    expect(find("[role=dialog] [role=alert]")?.textContent).toContain("32");
    expect(installs).toEqual([]);

    // What was left in a closed guide is not sent by the card's own button.
    await click("[data-extension-guide-close]");
    await click("[data-chrome-bridge-install]");
    expect(installs).toEqual([undefined]);

    await click("[data-extension-download]");
    await type(extensionId);
    await click("[data-extension-guide-connect]");
    expect(installs).toEqual([undefined, extensionId]);
    expect(find("[data-extension-guide-connected=true]")).not.toBeNull();
  });

  it("settles cleanly without re-subscribing in an infinite loop under React StrictMode", async () => {
    vi.useFakeTimers();
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => jsonResp(samplePayload()));
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
    const card = createElement(ChromeExtensionBridgeCard, { remoteMachineId: null, isAllEnvironments: false, hostAvailable: true, scopeGeneration: 99 });
    await act(async () => {
      root.render(createElement(StrictMode, null, card));
      await vi.advanceTimersByTimeAsync(0);
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    expect(fetchSpy.mock.calls.length).toBeLessThanOrEqual(2);
    expect(container.textContent).toContain("Connected (1)");
    const row = (id: string) => container.querySelector("[data-chrome-bridge-browser-row=" + id + "]")?.textContent;
    expect(row("chrome")).toMatch(/Connected.*Local files off/);
    expect(row("aside")).toContain("Not available on this computer");

    // An open card follows the extension without being asked.
    fetchSpy.mockImplementation(async () => jsonResp(samplePayload({ connectedProfiles: [] })));
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(row("chrome")).toContain("Extension not connected");
    // A failed reading stays on screen while the next one is on its way.
    fetchSpy.mockImplementation(async () => jsonResp({ error: { code: "x", message: "Host is busy." } }, 503));
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    fetchSpy.mockImplementation(() => new Promise(() => {}));
    await act(() => vi.advanceTimersByTimeAsync(5_000));
    expect(container.querySelector("[data-chrome-bridge-error]")?.textContent).toContain("Host is busy.");
  });
});
