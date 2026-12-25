// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  SETTINGS_ACCOUNT_PATH,
  SETTINGS_APPEARANCE_PATH,
  SETTINGS_BOTS_CHANNELS_PATH,
  SETTINGS_BROWSER_PATH,
  SETTINGS_COMPUTER_USE_PATH,
  SETTINGS_DEVICES_PATH,
  SETTINGS_FLEET_PATH,
  SETTINGS_GENERAL_PATH,
  SETTINGS_MACHINES_PATH,
  SETTINGS_MEMORY_STORAGE_PATH,
  SETTINGS_PROJECTS_GIT_PATH,
  SETTINGS_PROVIDERS_PATH,
  SETTINGS_SECRETS_PATH,
  SETTINGS_SECURITY_SYSTEM_PATH,
  SETTINGS_SKILLS_MCP_PATH,
  resolveSettingsRoute,
  withPreservedScope,
} from "./SettingsMode.tsx";
import { SETTINGS_GROUPS, SettingsNav } from "./SettingsNav.tsx";
import { SettingsSegmentTabs, SettingsSkeleton } from "./SettingsPageShell.tsx";
import { UiStore, buildReturnPatch } from "../ui-state/uiState.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";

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

describe("Settings 5-group · 15-page IA + permanent redirects", () => {
  it("exposes 5 groups and 15 canonical pages (promoting Browser, Phone & Devices, and Vault & Secrets under Controls) with SVG icons and zero external jumps", () => {
    expect(SETTINGS_GROUPS.map((g) => g.label)).toEqual(["App", "Agents", "Controls", "Workspace", "System"]);
    const allSections = SETTINGS_GROUPS.flatMap((g) => g.sections);

    expect(allSections.map((s) => s.path)).toEqual([
      SETTINGS_GENERAL_PATH,
      SETTINGS_APPEARANCE_PATH,
      SETTINGS_ACCOUNT_PATH,
      SETTINGS_PROVIDERS_PATH,
      SETTINGS_BOTS_CHANNELS_PATH,
      SETTINGS_SKILLS_MCP_PATH,
      SETTINGS_COMPUTER_USE_PATH,
      SETTINGS_BROWSER_PATH,
      SETTINGS_DEVICES_PATH,
      SETTINGS_SECRETS_PATH,
      SETTINGS_PROJECTS_GIT_PATH,
      SETTINGS_MEMORY_STORAGE_PATH,
      SETTINGS_FLEET_PATH,
      SETTINGS_MACHINES_PATH,
      SETTINGS_SECURITY_SYSTEM_PATH,
    ]);

    const onOpen = vi.fn();
    const container = mount(
      <SettingsNav path={SETTINGS_GENERAL_PATH} onOpen={onOpen} />,
    );
    const navButtons = container.querySelectorAll<HTMLButtonElement>("[data-settings-section]");
    expect(navButtons.length).toBe(15);
    expect(container.querySelector("[data-settings-jump]")).toBeNull();
    for (const btn of navButtons) {
      expect(btn.querySelector("svg")).not.toBeNull();
    }

    for (const target of [SETTINGS_BROWSER_PATH, SETTINGS_SECRETS_PATH, SETTINGS_FLEET_PATH, SETTINGS_MACHINES_PATH, SETTINGS_DEVICES_PATH]) {
      const btn = container.querySelector<HTMLButtonElement>(`[data-settings-section="${target}"]`);
      expect(btn).not.toBeNull();
      act(() => btn?.click());
      expect(onOpen).toHaveBeenCalledWith(target);
    }
  });

  it("keeps Fleet, Machines, and Devices inside Settings and permanently redirects retired legacy /settings/* routes while preserving scopeMachine", () => {
    const scope = { scopeMachine: "mac-studio-1" };

    // First-class Settings infrastructure routes (stay inside Settings, zero mode bounce)
    expect(resolveSettingsRoute("/settings/fleet", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_FLEET_PATH,
      tab: "table",
      search: { scopeMachine: "mac-studio-1" },
      redirected: false,
    });
    expect(resolveSettingsRoute("/settings/fleet", { ...scope, tab: "routing" })).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_FLEET_PATH,
      tab: "routing",
      search: { scopeMachine: "mac-studio-1", tab: "routing" },
      redirected: false,
    });
    expect(resolveSettingsRoute("/settings/fleet", { ...scope, tab: "devices" })).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_DEVICES_PATH,
      search: { scopeMachine: "mac-studio-1" },
      redirected: true,
    });
    expect(resolveSettingsRoute("/settings/machines", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_MACHINES_PATH,
      search: { scopeMachine: "mac-studio-1" },
      redirected: false,
    });
    expect(resolveSettingsRoute("/settings/connections", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_MACHINES_PATH,
      search: { scopeMachine: "mac-studio-1" },
      redirected: true,
    });
    expect(resolveSettingsRoute("/settings/devices", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_DEVICES_PATH,
      search: { scopeMachine: "mac-studio-1" },
      redirected: false,
    });

    // Mode redirect (Routines stays on rail; reset settingsPath to General so re-opening Settings never loops)
    expect(resolveSettingsRoute("/settings/routines", scope)).toEqual({
      kind: "redirect-mode",
      patch: { mode: "routines", settingsPath: SETTINGS_GENERAL_PATH },
    });

    // General sub-route redirects
    expect(resolveSettingsRoute("/settings/notifications", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_GENERAL_PATH,
      tab: "notifications",
      search: { scopeMachine: "mac-studio-1", tab: "notifications" },
    });
    expect(resolveSettingsRoute("/settings/keybindings", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_GENERAL_PATH,
      tab: "shortcuts",
      search: { scopeMachine: "mac-studio-1", tab: "shortcuts" },
    });
    expect(resolveSettingsRoute("/settings/hub", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: "/settings/machines",
      search: { scopeMachine: "mac-studio-1" },
      redirected: true,
    });
    expect(resolveSettingsRoute("/settings/voice", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_GENERAL_PATH,
      tab: "shortcuts",
      anchor: "voice",
      search: { scopeMachine: "mac-studio-1", tab: "shortcuts" },
    });
    expect(resolveSettingsRoute("/settings/snap-shot", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_GENERAL_PATH,
      tab: "shortcuts",
      anchor: "snapshots",
      search: { scopeMachine: "mac-studio-1", tab: "shortcuts" },
    });

    // Agents redirects
    expect(resolveSettingsRoute("/settings/goat-bot", { ...scope, botId: "reviewer" })).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_BOTS_CHANNELS_PATH,
      search: { scopeMachine: "mac-studio-1", botId: "reviewer" },
    });
    expect(resolveSettingsRoute("/settings/channels", { ...scope, channel: "slack" })).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_BOTS_CHANNELS_PATH,
      search: { scopeMachine: "mac-studio-1", channel: "slack" },
    });
    expect(resolveSettingsRoute("/settings/integrations", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_SKILLS_MCP_PATH,
      search: { scopeMachine: "mac-studio-1" },
    });

    // Workspace redirects
    expect(resolveSettingsRoute("/settings/projects", { ...scope, projectId: "p1" })).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_PROJECTS_GIT_PATH,
      search: { scopeMachine: "mac-studio-1", projectId: "p1" },
    });
    expect(resolveSettingsRoute("/settings/source-control", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_PROJECTS_GIT_PATH,
      anchor: "source-control",
      search: { scopeMachine: "mac-studio-1" },
    });
    expect(resolveSettingsRoute("/settings/memory", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_MEMORY_STORAGE_PATH,
      tab: "memory",
      search: { scopeMachine: "mac-studio-1", tab: "memory" },
    });
    expect(resolveSettingsRoute("/settings/storage", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_MEMORY_STORAGE_PATH,
      tab: "storage",
      search: { scopeMachine: "mac-studio-1", tab: "storage" },
    });
    expect(resolveSettingsRoute("/settings/archived", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_MEMORY_STORAGE_PATH,
      tab: "archived",
      search: { scopeMachine: "mac-studio-1", tab: "archived" },
    });

    // Controls & System routes + aliases
    expect(resolveSettingsRoute("/settings/browser", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_BROWSER_PATH,
      search: { scopeMachine: "mac-studio-1" },
      redirected: false,
    });
    expect(resolveSettingsRoute("/settings/chrome-extension", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_BROWSER_PATH,
      search: { scopeMachine: "mac-studio-1" },
      redirected: true,
    });
    expect(resolveSettingsRoute("/settings/phone-use", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_DEVICES_PATH,
      search: { scopeMachine: "mac-studio-1" },
      redirected: true,
    });
    expect(resolveSettingsRoute("/settings/secrets", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_SECRETS_PATH,
      search: { scopeMachine: "mac-studio-1" },
      redirected: false,
    });
    expect(resolveSettingsRoute("/settings/vault", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_SECRETS_PATH,
      search: { scopeMachine: "mac-studio-1" },
      redirected: true,
    });
    expect(resolveSettingsRoute("/settings/permissions", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_SECURITY_SYSTEM_PATH,
      tab: "os-permissions",
      search: { scopeMachine: "mac-studio-1", tab: "os-permissions" },
    });
    expect(resolveSettingsRoute("/settings/developer", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_SECURITY_SYSTEM_PATH,
      tab: "developer",
      search: { scopeMachine: "mac-studio-1", tab: "developer" },
    });
    expect(resolveSettingsRoute("/settings/about", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_SECURITY_SYSTEM_PATH,
      tab: "about",
      search: { scopeMachine: "mac-studio-1", tab: "about" },
    });

    // Helper check
    expect(withPreservedScope({ scopeMachine: "node-2", botId: "b1" }, { projectId: "p9" })).toEqual({
      scopeMachine: "node-2",
      projectId: "p9",
    });
  });

  it("auto-captures universal ui.returnContext on entering Settings and restores via button or Escape", () => {
    const store = new UiStore({ mode: "threads", threadId: "thr-42" }, null);
    store.set({ mode: "settings", settingsPath: SETTINGS_GENERAL_PATH });
    expect(store.get().returnContext).toEqual({ mode: "threads", threadId: "thr-42" });

    // Switching pages inside Settings preserves the original returnContext.
    store.set({ settingsPath: SETTINGS_APPEARANCE_PATH });
    expect(store.get().returnContext).toEqual({ mode: "threads", threadId: "thr-42" });

    const onReturn = vi.fn(() => store.set(buildReturnPatch(store.get().returnContext)));
    const container = mount(
      <SettingsNav
        path={SETTINGS_APPEARANCE_PATH}
        onOpen={() => {}}
        returnControl={{ label: "Threads", targetId: "threads", onReturn }}
      />,
    );

    const backBtn = container.querySelector<HTMLButtonElement>("[data-return-banner-back]");
    expect(backBtn?.textContent).toContain("Back to Threads");
    expect(backBtn?.textContent).toContain("Esc");

    // Escape triggers 1-step return to previous workspace.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(onReturn).toHaveBeenCalledTimes(1);
    expect(store.get()).toMatchObject({ mode: "threads", threadId: "thr-42", returnContext: null });
  });

  it("migrates legacy persisted mode=fleet in localStorage into Settings > Fleet or Settings > Devices", () => {
    const key = "goat2-test-legacy-fleet-migration";
    localStorage.setItem(key, JSON.stringify({ mode: "fleet", fleetTab: "routing" }));
    const migratedFleet = new UiStore({}, key);
    expect(migratedFleet.get()).toMatchObject({
      mode: "settings",
      settingsPath: SETTINGS_FLEET_PATH,
      settingsSearch: { tab: "routing" },
    });

    localStorage.setItem(key, JSON.stringify({ mode: "fleet", fleetTab: "devices" }));
    const migratedDevices = new UiStore({}, key);
    expect(migratedDevices.get()).toMatchObject({
      mode: "settings",
      settingsPath: SETTINGS_DEVICES_PATH,
    });
    localStorage.removeItem(key);
  });

  it("supports WAI-ARIA roving tabIndex and arrow/Home/End navigation in SettingsSegmentTabs and renders accessible SettingsSkeleton", () => {
    const onSelect = vi.fn();
    const tabs = [
      { id: "general", label: "General" },
      { id: "notifications", label: "Notifications" },
      { id: "shortcuts", label: "Shortcuts" },
    ] as const;

    const container = mount(
      <div>
        <SettingsSegmentTabs
          ariaLabel="General sections"
          dataGroup="general"
          tabs={tabs}
          activeId="general"
          onSelect={onSelect}
        />
        <SettingsSkeleton compact rows={2} label="Loading settings" dataAttr={{ "data-test-skeleton": "" }} />
      </div>,
    );

    const buttons = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    expect(buttons).toHaveLength(3);
    expect(buttons[0]?.tabIndex).toBe(0);
    expect(buttons[1]?.tabIndex).toBe(-1);
    expect(buttons[2]?.tabIndex).toBe(-1);

    buttons[0]?.focus();
    act(() => {
      buttons[0]?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(onSelect).toHaveBeenCalledWith("notifications");
    expect(document.activeElement).toBe(buttons[1]);

    act(() => {
      buttons[1]?.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    });
    expect(onSelect).toHaveBeenCalledWith("shortcuts");
    expect(document.activeElement).toBe(buttons[2]);

    act(() => {
      buttons[2]?.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true, cancelable: true }));
    });
    expect(onSelect).toHaveBeenCalledWith("general");
    expect(document.activeElement).toBe(buttons[0]);

    const skeleton = container.querySelector<HTMLElement>("[data-test-skeleton]");
    expect(skeleton?.getAttribute("role")).toBe("status");
    expect(skeleton?.getAttribute("aria-busy")).toBe("true");
    expect(skeleton?.textContent).toContain("Loading settings");
    expect(skeleton?.querySelectorAll("[data-settings-skeleton-bar]").length).toBe(2);
  });
});
