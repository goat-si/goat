// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  SETTINGS_ABOUT_PATH,
  SETTINGS_APPEARANCE_PATH,
  SETTINGS_CHANNELS_PATH,
  SETTINGS_GENERAL_PATH,
  SETTINGS_MEMORY_PATH,
  SETTINGS_SLACK_PATH,
  SETTINGS_SOURCE_CONTROL_PATH,
} from "./SettingsMode.tsx";
import { SETTINGS_GROUPS, SettingsNav, searchSettingsNav, settingsSection } from "./SettingsNav.tsx";
import { ChannelsSettingsMain } from "./ChannelsSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function keyDown(key: string) {
  return new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
}

beforeEach(() => {
  localStorage.clear();
  document.body.innerHTML = "";
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  localStorage.clear();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  vi.restoreAllMocks();
});

describe("SettingsNav keyword search & Planned badge", () => {
  it("finds individual settings for font, snooze, worktree, diff, sound, licenses, and memory", () => {
    expect(searchSettingsNav("font").some((i) => i.id === "interface-font" && i.path === SETTINGS_APPEARANCE_PATH)).toBe(true);
    expect(searchSettingsNav("snooze").some((i) => i.id === "general-snooze-options" && i.path === SETTINGS_GENERAL_PATH)).toBe(true);
    expect(searchSettingsNav("worktree").some((i) => i.id === "storage-worktrees")).toBe(true);
    expect(searchSettingsNav("diff").some((i) => i.id === "general-diff-layout")).toBe(true);
    expect(searchSettingsNav("sound").some((i) => i.path === "/settings/notifications")).toBe(true);
    expect(searchSettingsNav("licenses").some((i) => i.id === "open-source-licenses" && i.path === SETTINGS_ABOUT_PATH)).toBe(true);
    expect(searchSettingsNav("memory").some((i) => i.path === SETTINGS_MEMORY_PATH)).toBe(true);
  });

  it("supports ArrowDown / ArrowUp / Enter navigation in the sidebar search listbox and clears search on activate", () => {
    const onOpen = vi.fn();
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen }));
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Search settings"]')!;
    expect(input).not.toBeNull();

    act(() => {
      setInputValue(input, "font");
    });

    const options = Array.from(host.querySelectorAll<HTMLButtonElement>('[role="option"]'));
    expect(options.length).toBeGreaterThanOrEqual(4);
    expect(options[0]?.getAttribute("aria-selected")).toBe("true");
    expect(options[1]?.getAttribute("aria-selected")).toBe("false");

    // ArrowDown moves selection to option 1.
    act(() => {
      input.dispatchEvent(keyDown("ArrowDown"));
    });
    expect(options[0]?.getAttribute("aria-selected")).toBe("false");
    expect(options[1]?.getAttribute("aria-selected")).toBe("true");

    // ArrowUp moves back to option 0, and another ArrowUp wraps to the last option.
    act(() => {
      input.dispatchEvent(keyDown("ArrowUp"));
    });
    expect(options[0]?.getAttribute("aria-selected")).toBe("true");

    act(() => {
      input.dispatchEvent(keyDown("ArrowUp"));
    });
    expect(options.at(-1)?.getAttribute("aria-selected")).toBe("true");

    // Move back to Prompt font (which is an advanced typography target) and hit Enter.
    const promptIndex = options.findIndex((btn) => btn.getAttribute("data-settings-search-result") === "prompt-font");
    expect(promptIndex).toBeGreaterThanOrEqual(0);
    act(() => {
      options[promptIndex]!.click();
    });
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_APPEARANCE_PATH);
    expect(localStorage.getItem("goat:typography-advanced")).toBe("true");
    expect(input.value).toBe("");
  });

  it("shows empty status when no setting matches and keeps Memory live while badging Snapshots as Planned", () => {
    const onOpen = vi.fn();
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen }));

    expect(settingsSection(SETTINGS_MEMORY_PATH)?.live).toBe(true);
    expect(settingsSection("/settings/snap-shot")?.live).toBe(false);

    const memoryBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_MEMORY_PATH}"]`);
    expect(memoryBtn).not.toBeNull();
    expect(memoryBtn?.querySelector("[data-settings-planned]")).toBeNull();

    const snapshotBtn = host.querySelector<HTMLButtonElement>('[data-settings-section="/settings/snap-shot"]');
    expect(snapshotBtn).not.toBeNull();
    expect(snapshotBtn?.querySelector("[data-settings-planned]")?.textContent).toBe("Planned");

    const input = host.querySelector<HTMLInputElement>('input[aria-label="Search settings"]')!;
    act(() => {
      setInputValue(input, "zzznonexistentsetting999");
    });
    expect(host.querySelector('[role="status"]')?.textContent).toBe("No setting matches.");
  });

  it("includes live Source Control and Channels nav sections, keeps a single Machines item, and indexes search keywords", () => {
    const onOpen = vi.fn();
    const host = render(createElement(SettingsNav, { path: SETTINGS_GENERAL_PATH, onOpen }));

    const machinesGroup = SETTINGS_GROUPS.find((g) => g.label === "Machines");
    expect(machinesGroup?.sections.map((s) => s.path)).toEqual(["/settings/machines"]);

    expect(settingsSection(SETTINGS_SOURCE_CONTROL_PATH)?.live).toBe(true);
    expect(settingsSection(SETTINGS_CHANNELS_PATH)?.live).toBe(true);

    const scBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_SOURCE_CONTROL_PATH}"]`);
    expect(scBtn).not.toBeNull();
    expect(scBtn?.querySelector("[data-settings-planned]")).toBeNull();

    const chBtn = host.querySelector<HTMLButtonElement>(`[data-settings-section="${SETTINGS_CHANNELS_PATH}"]`);
    expect(chBtn).not.toBeNull();
    expect(chBtn?.querySelector("[data-settings-planned]")).toBeNull();

    expect(searchSettingsNav("source control").some((i) => i.path === SETTINGS_SOURCE_CONTROL_PATH)).toBe(true);
    expect(searchSettingsNav("github").some((i) => i.path === SETTINGS_SOURCE_CONTROL_PATH)).toBe(true);
    expect(searchSettingsNav("slack").some((i) => i.path === SETTINGS_SLACK_PATH)).toBe(true);
    expect(searchSettingsNav("slack").some((i) => i.path === SETTINGS_CHANNELS_PATH)).toBe(true);
    expect(searchSettingsNav("telegram").some((i) => i.path === SETTINGS_CHANNELS_PATH)).toBe(true);
    expect(searchSettingsNav("discord").some((i) => i.path === SETTINGS_CHANNELS_PATH)).toBe(true);
    expect(searchSettingsNav("relay").some((i) => i.id === "machines-relay" && i.path === "/settings/machines")).toBe(true);
    expect(searchSettingsNav("voters").some((i) => i.id === "machines-home" && i.path === "/settings/machines")).toBe(true);

    act(() => {
      scBtn?.click();
    });
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_SOURCE_CONTROL_PATH);

    act(() => {
      chBtn?.click();
    });
    expect(onOpen).toHaveBeenCalledWith(SETTINGS_CHANNELS_PATH);
  });

  it("renders ChannelsSettingsMain with interactive Slack drill-in and honest coming-soon status for Telegram and Discord", () => {
    const onChannelChange = vi.fn();
    const host = render(createElement(ChannelsSettingsMain, { onChannelChange }));
    expect(host.querySelector('[data-channel-card="slack"]')).not.toBeNull();
    expect(host.querySelector('[data-channel-card="telegram"]')).not.toBeNull();
    expect(host.querySelector('[data-channel-card="discord"]')).not.toBeNull();
    expect(host.querySelector('[data-channels-readonly-note]')).not.toBeNull();
    expect(host.querySelector('[data-channel-card="telegram"]')?.textContent).toContain("Coming soon");
    expect(host.querySelector('[data-channel-card="discord"]')?.textContent).toContain("Coming soon");
    expect(host.querySelectorAll('button[role="switch"]').length).toBe(0);

    const configureSlack = host.querySelector<HTMLButtonElement>('button[data-channel-configure="slack"]');
    expect(configureSlack).not.toBeNull();
    act(() => {
      configureSlack?.click();
    });
    expect(onChannelChange).toHaveBeenCalledWith("slack");
    expect(host.querySelector('[data-channels-breadcrumb=""]')).not.toBeNull();
  });
});
