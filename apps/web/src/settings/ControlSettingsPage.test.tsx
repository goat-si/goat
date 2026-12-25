// @vitest-environment jsdom
import "../i18n/groups/settings.ts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  SETTINGS_BROWSER_PATH,
  SETTINGS_COMPUTER_USE_PATH,
  SETTINGS_CONTROL_PATH,
  SETTINGS_DEVICES_PATH,
  resolveSettingsRoute,
} from "./SettingsMode.tsx";
import {
  ControlSettingsHub,
  controlPathForTab,
  controlTabForPath,
  type ControlSettingsTab,
} from "./ControlSettingsPage.tsx";

const feed = vi.hoisted(() => ({ value: { liveSettings: { computerUseEnabled: true, enableAgentBrowserAccess: false } as object | null, status: "live" } }));
vi.mock("./scopedHostSettings.ts", () => ({ useScopedHostSettingsFeed: () => feed.value }));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function mount(node: React.ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

beforeEach(() => {
  setWebLocaleForTest("en");
  document.body.innerHTML = "";
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

describe("ControlSettingsPage (Unified 3-Tab Hub)", () => {
  it("says neither on nor off before the host answered", () => {
    const answered = feed.value;
    feed.value = { liveSettings: null, status: "loading" };
    try {
      const pills = mount(<ControlSettingsHub activeTab="computer" onSelectTab={() => {}}>{null}</ControlSettingsHub>).querySelector("[data-control-hub-status-pills]")!.textContent!;
      expect(pills).toBe("Loading…Loading…");
    } finally {
      feed.value = answered;
    }
  });

  it("resolves /settings/control alias tabs to canonical Control routes while preserving scopeMachine", () => {
    const scope = { scopeMachine: "node-mac-studio" };
    expect(resolveSettingsRoute(SETTINGS_CONTROL_PATH, scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_COMPUTER_USE_PATH,
      search: scope,
      redirected: true,
    });
    expect(resolveSettingsRoute(SETTINGS_CONTROL_PATH, { ...scope, tab: "browser" })).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_BROWSER_PATH,
      search: scope,
      redirected: true,
    });
    expect(resolveSettingsRoute(SETTINGS_CONTROL_PATH, { ...scope, tab: "devices" })).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_DEVICES_PATH,
      search: scope,
      redirected: true,
    });
    expect(resolveSettingsRoute(SETTINGS_CONTROL_PATH, scope, "#phone")).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_DEVICES_PATH,
      search: scope,
      redirected: true,
    });

    expect(controlTabForPath(SETTINGS_COMPUTER_USE_PATH)).toBe("computer");
    expect(controlTabForPath(SETTINGS_BROWSER_PATH)).toBe("browser");
    expect(controlTabForPath(SETTINGS_DEVICES_PATH)).toBe("devices");
    expect(controlPathForTab("computer")).toBe(SETTINGS_COMPUTER_USE_PATH);
    expect(controlPathForTab("browser")).toBe(SETTINGS_BROWSER_PATH);
    expect(controlPathForTab("devices")).toBe(SETTINGS_DEVICES_PATH);
  });

  it("renders all 3 tabs using nav-matched labels, status pills, and switches tabs cleanly", () => {
    const selected: ControlSettingsTab[] = [];
    const container = mount(
      <ControlSettingsHub activeTab="computer" onSelectTab={(tab) => selected.push(tab)}>
        <div data-child-panel="">Computer content</div>
      </ControlSettingsHub>,
    );

    const tabs = container.querySelectorAll<HTMLButtonElement>('[role="tab"]');
    expect(tabs.length).toBe(3);
    expect(Array.from(tabs).map((t) => t.textContent)).toEqual([
      "Computer use",
      "Browser",
      "Phone & Devices",
    ]);
    expect(tabs[0]?.getAttribute("aria-selected")).toBe("true");
    expect(container.querySelector("[data-control-hub-status-pills]")?.textContent).toContain(
      "Computer on",
    );
    expect(container.querySelector("[data-control-hub-status-pills]")?.textContent).toContain(
      "Browser off",
    );

    act(() => tabs[1]?.click());
    act(() => tabs[2]?.click());
    expect(selected).toEqual(["browser", "devices"]);
  });
});
