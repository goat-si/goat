// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { BrowserSettingsMain } from "./BrowserSettingsPage.tsx";

vi.mock("./scopedHostSettings.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./scopedHostSettings.ts")>();
  return {
    ...actual,
    useScopedHostSettingsFeed: () => ({
      liveSettings: { ...actual.DEFAULT_HOST_SETTINGS, enableAgentBrowserAccess: true, blockedBrowserHosts: ["bank.example.com"] },
      setLiveSettings: vi.fn(),
      status: "live",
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
  it("renders status pills, AgentBrowserCard, honest collapsible Chrome extension details, and built-in browser preferences without Planned shells", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => root.render(createElement(BrowserSettingsMain)));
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
    expect(container.textContent).not.toMatch(/\bPlanned\b/);

    // Extension details stay calmly collapsed until requested.
    expect(container.querySelector("[data-chrome-extension-details]")).toBeNull();
    const toggle = container.querySelector<HTMLButtonElement>("[data-settings-disclosure]")!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    act(() => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector("[data-chrome-extension-details]")?.textContent).toContain("goat2-host chrome-bridge status");
  });
});
