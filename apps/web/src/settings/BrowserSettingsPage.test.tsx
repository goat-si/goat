// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { BrowserSettingsMain } from "./BrowserSettingsPage.tsx";

vi.mock("../host/hostHttpBase.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../host/hostHttpBase.ts")>()),
  hostHttpBase: () => "http://127.0.0.1:4242",
  hostAuthToken: () => "test-token",
}));

const answer = vi.hoisted(() => ({ loading: false }));
vi.mock("./scopedHostSettings.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./scopedHostSettings.ts")>();
  return {
    ...actual,
    useScopedHostSettingsFeed: () => ({
      liveSettings: answer.loading ? null : { ...actual.DEFAULT_HOST_SETTINGS, enableAgentBrowserAccess: true, blockedBrowserHosts: ["bank.example.com"] },
      setLiveSettings: vi.fn(),
      status: answer.loading ? "loading" : "live",
      unavailableReason: null,
      isRemoteScope: false,
      isAllEnvironments: false,
      remoteMachine: null,
      targetLabel: "This machine",
      localLabel: "This machine",
      scopeGeneration: 1,
      savePatch: vi.fn(async () => ({ ok: true })),
    }),
  };
});

vi.mock("./general/GeneralBrowserSection.tsx", () => ({
  GeneralBrowserSection: () => createElement("section", { id: "links-and-browser", "data-mock-general-browser": "" }, "Built-in browser prefs"),
}));

vi.mock("../surfaces.ts", () => ({
  V1Boundary: ({ children }: { children: React.ReactNode }) => children,
  setV1Location: vi.fn(),
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

describe("BrowserSettingsPage", () => {
  it("claims nothing about blocked sites before the host answered", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(() => new Promise(() => {}));
    answer.loading = true;
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => { answer.loading = false; act(() => root.unmount()); };
    await act(async () => root.render(createElement(BrowserSettingsMain)));
    expect(container.querySelector("header")?.textContent).not.toContain("No blocked sites");
    expect(container.querySelector("header")?.textContent).toContain("Loading");
  });

  it("renders status pills, AgentBrowserCard, live Chrome extension bridge card, and built-in browser preferences without Planned shells", async () => {
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(
        JSON.stringify({
          channel: "stable",
          hostName: "com.goat.browser_bridge",
          os: "macos",
          brokerState: "running",
          wrapperExists: true,
          wrapperPath: "~/.goat2/chrome-bridge/goat2-chrome-native-host",
          defaultExtensionId: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
          allowedExtensionIds: ["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
          connectedProfiles: [],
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
          ],
          doctorChecks: [
            { id: "native_host_wrapper", status: "ok" },
            { id: "native_messaging_manifests", status: "ok" },
          ],
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => {
      root.render(createElement(BrowserSettingsMain));
      await Promise.resolve();
      await Promise.resolve();
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    expect(container.querySelector('[data-settings-page="browser"]')).not.toBeNull();
    expect(container.querySelector("[data-agent-browser-card]")).not.toBeNull();
    expect(container.querySelector("[data-chrome-extension-card]")).not.toBeNull();
    expect(container.querySelector("[data-mock-general-browser]")).not.toBeNull();
    expect(container.textContent).toContain("Agent access on");
    expect(container.textContent).toContain("1 blocked");
    expect(container.textContent).toContain("Google Chrome");
    expect(container.textContent).not.toMatch(/\bPlanned\b/);

    // Diagnostics details stay calmly collapsed until requested.
    expect(container.querySelector("[data-chrome-extension-details]")).toBeNull();
    const toggle = container.querySelector<HTMLButtonElement>("[data-settings-disclosure]")!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    act(() => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector("[data-chrome-extension-details]")?.textContent).toContain("com.goat.browser_bridge");
  });
});
