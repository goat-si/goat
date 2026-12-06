// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  SETTINGS_ACCOUNT_PATH,
  SETTINGS_APPEARANCE_PATH,
  SETTINGS_BOTS_CHANNELS_PATH,
  SETTINGS_COMPUTER_USE_PATH,
  SETTINGS_GENERAL_PATH,
  SETTINGS_MEMORY_STORAGE_PATH,
  SETTINGS_PROJECTS_GIT_PATH,
  SETTINGS_PROVIDERS_PATH,
  SETTINGS_SECURITY_SYSTEM_PATH,
  SETTINGS_SKILLS_MCP_PATH,
  resolveSettingsRoute,
  withPreservedScope,
} from "./SettingsMode.tsx";
import { SETTINGS_FLEET_JUMP_PATH, SETTINGS_GROUPS, SettingsNav } from "./SettingsNav.tsx";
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

describe("Settings 4-group · 10-page IA + permanent redirects", () => {
  it("exposes exactly 4 groups, 10 canonical pages, and 1 Fleet & Devices jump with SVG icons", () => {
    expect(SETTINGS_GROUPS.map((g) => g.label)).toEqual(["App", "Agents", "Workspace", "System"]);
    const allSections = SETTINGS_GROUPS.flatMap((g) => g.sections);
    const canonicalPages = allSections.filter((s) => !s.jumpTo);
    const jumps = allSections.filter((s) => s.jumpTo);

    expect(canonicalPages.map((s) => s.path)).toEqual([
      SETTINGS_GENERAL_PATH,
      SETTINGS_APPEARANCE_PATH,
      SETTINGS_ACCOUNT_PATH,
      SETTINGS_PROVIDERS_PATH,
      SETTINGS_BOTS_CHANNELS_PATH,
      SETTINGS_SKILLS_MCP_PATH,
      SETTINGS_PROJECTS_GIT_PATH,
      SETTINGS_MEMORY_STORAGE_PATH,
      SETTINGS_COMPUTER_USE_PATH,
      SETTINGS_SECURITY_SYSTEM_PATH,
    ]);
    expect(jumps.map((s) => s.path)).toEqual([SETTINGS_FLEET_JUMP_PATH]);

    const onOpenFleet = vi.fn();
    const container = mount(
      <SettingsNav path={SETTINGS_GENERAL_PATH} onOpen={() => {}} onOpenFleet={onOpenFleet} />,
    );
    const navButtons = container.querySelectorAll<HTMLButtonElement>("[data-settings-section]");
    expect(navButtons.length).toBe(11);
    for (const btn of navButtons) {
      expect(btn.querySelector("svg")).not.toBeNull();
    }

    const fleetBtn = container.querySelector<HTMLButtonElement>('[data-settings-jump="fleet"]');
    expect(fleetBtn).not.toBeNull();
    act(() => fleetBtn?.click());
    expect(onOpenFleet).toHaveBeenCalledTimes(1);
  });

  it("permanently redirects all legacy /settings/* routes with zero loss and preserves scopeMachine", () => {
    const scope = { scopeMachine: "mac-studio-1" };

    // Mode redirects (reset settingsPath to General so re-opening Settings never loops)
    expect(resolveSettingsRoute("/settings/machines", scope)).toEqual({
      kind: "redirect-mode",
      patch: { mode: "fleet", fleetTab: "table", settingsPath: SETTINGS_GENERAL_PATH },
    });
    expect(resolveSettingsRoute("/settings/devices", scope)).toEqual({
      kind: "redirect-mode",
      patch: { mode: "fleet", fleetTab: "devices", settingsPath: SETTINGS_GENERAL_PATH },
    });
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

    // System redirects
    expect(resolveSettingsRoute("/settings/secrets", scope)).toMatchObject({
      kind: "settings",
      canonicalPath: SETTINGS_SECURITY_SYSTEM_PATH,
      tab: "secrets",
      search: { scopeMachine: "mac-studio-1", tab: "secrets" },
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
});
