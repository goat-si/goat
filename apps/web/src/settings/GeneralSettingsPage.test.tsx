// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { connectSnoozeSettings, loadDeferredSurfaces } from "../surfaces.ts";
import {
  DEFAULT_GENERAL_CLIENT_SETTINGS,
  updateGeneralClientSettings,
  useGeneralClientSettings,
  type GeneralClientSettings,
} from "../surfaces.settings.ts";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { GeneralSettingsMain, type GeneralSettingsMainProps } from "./GeneralSettingsPage.tsx";
import {
  SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY,
  writeConfirmSideChatClose,
} from "./general/GeneralSideChatConfirmRow.tsx";
import {
  GENERAL_SECTION_ANCHORS,
  GENERAL_SETTINGS_SEARCH_ENTRIES,
  type SettingsPagePath,
} from "./settingsSearch.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const HIDE_TEST_FILES_STORAGE_KEY = "goat.diffHideTestFiles";

const cleanups: Array<() => void> = [];
let originalScrollIntoView: typeof Element.prototype.scrollIntoView;
let originalMatchMedia: typeof window.matchMedia;
let originalResizeObserver: typeof globalThis.ResizeObserver;

const stubMatchMedia: typeof window.matchMedia = (media) =>
  ({
    matches: false, media, onchange: null,
    addListener: () => {}, removeListener: () => {},
    addEventListener: () => {}, removeEventListener: () => {},
    dispatchEvent: () => false,
  }) as MediaQueryList;

class StubResizeObserver implements ResizeObserver {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

beforeEach(async () => {
  originalScrollIntoView = Element.prototype.scrollIntoView;
  originalMatchMedia = window.matchMedia;
  originalResizeObserver = globalThis.ResizeObserver;
  Element.prototype.scrollIntoView = vi.fn();
  Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: stubMatchMedia });
  globalThis.ResizeObserver = StubResizeObserver;
  localStorage.clear();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  writeConfirmSideChatClose(true);
  await updateGeneralClientSettings({ ...DEFAULT_GENERAL_CLIENT_SETTINGS });
});

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  await updateGeneralClientSettings({ ...DEFAULT_GENERAL_CLIENT_SETTINGS });
  writeConfirmSideChatClose(true);
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  localStorage.clear();
  Element.prototype.scrollIntoView = originalScrollIntoView;
  Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: originalMatchMedia });
  globalThis.ResizeObserver = originalResizeObserver;
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function requireElement<T extends Element>(root: ParentNode, selector: string): T {
  const found = root.querySelector<T>(selector);
  if (!found) throw new Error(`Expected element matching selector: ${selector}`);
  return found;
}

function findButton(root: ParentNode, label: string): HTMLButtonElement | undefined {
  return Array.from(root.querySelectorAll<HTMLButtonElement>("button")).find(
    (btn) => btn.textContent?.trim() === label,
  );
}

function setNativeControlValue(control: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const proto = control instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, "value")?.set;
  if (!setter) throw new Error("Could not resolve native value setter");
  setter.call(control, value);
  control.dispatchEvent(new Event("input", { bubbles: true }));
}

async function selectBaseUiOption(container: HTMLElement, ariaLabel: string, optionLabel: string): Promise<void> {
  const trigger = requireElement<HTMLElement>(container, `[aria-label="${ariaLabel}"]`);
  await act(async () => { trigger.click(); });
  await flushMicrotasks();
  const controlsId = trigger.getAttribute("aria-controls");
  const openPopup =
    document.querySelector<HTMLElement>('[data-slot="select-popup"][data-open]') ??
    (controlsId ? document.getElementById(controlsId) : null);
  const options = Array.from((openPopup ?? document).querySelectorAll<HTMLElement>('[role="option"]'));
  const target = options.find((el) => el.textContent?.trim() === optionLabel);
  if (!target) {
    throw new Error(`Option "${optionLabel}" not found for "${ariaLabel}". Found: [${options.map((el) => el.textContent?.trim() ?? "").join(", ")}]`);
  }
  await act(async () => { target.click(); });
  await flushMicrotasks();
}

async function clickResetButton(container: HTMLElement, label: string): Promise<void> {
  const button = requireElement<HTMLButtonElement>(container, `button[aria-label="Reset ${label} to default"]`);
  await act(async () => { button.click(); });
  await flushMicrotasks();
}

function SettingsObserver({ onSnapshot }: { readonly onSnapshot: (snapshot: GeneralClientSettings) => void }) {
  onSnapshot(useGeneralClientSettings());
  return null;
}

// discipline-allow: test-polling-timeout shared waitFor helper preserves 10s React commit budget
const wait = (fn: () => void) => vi.waitFor(fn, { timeout: 10_000 });

async function mountGeneralPage(initialProps: GeneralSettingsMainProps = {}) {
  const fake = new FakeHost(demoWorld(), { connect: "open", now: () => "2026-11-30T09:00:00.000Z" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "general-settings-page" });
  const disconnectSnooze = connectSnoozeSettings(client);
  await wait(() => expect(client.getSnapshot().connection).toBe("open"));

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  let latestSettings: GeneralClientSettings = { ...DEFAULT_GENERAL_CLIENT_SETTINGS };
  const renderTree = (props: GeneralSettingsMainProps) => (
    <HostProvider value={{ client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null }}>
      <SettingsObserver onSnapshot={(snapshot) => { latestSettings = snapshot; }} />
      <GeneralSettingsMain {...props} />
    </HostProvider>
  );

  await act(async () => { root.render(renderTree(initialProps)); });
  cleanups.push(() => {
    disconnectSnooze();
    act(() => root.unmount());
    container.remove();
    client.close();
  });
  await flushMicrotasks();

  return {
    container,
    fake,
    client,
    getSettings: (): GeneralClientSettings => latestSettings,
    rerender: async (nextProps: GeneralSettingsMainProps) => {
      await act(async () => { root.render(renderTree(nextProps)); });
      await flushMicrotasks();
    },
  };
}

beforeAll(loadDeferredSurfaces, 30_000);

describe("GeneralSettingsPage integration", () => {
  it("renders data-settings-page='general' plus every section anchor and search targetId in the DOM", async () => {
    const { container, fake, rerender } = await mountGeneralPage();
    expect(container.querySelector<HTMLElement>('[data-settings-page="general"]')).not.toBeNull();

    for (const anchor of GENERAL_SECTION_ANCHORS) {
      expect(document.getElementById(anchor.id), `missing section anchor #${anchor.id}`).not.toBeNull();
    }

    // Import from GOAT 2 (Dev) stays hidden until host_status advertises devImport.available.
    expect(document.getElementById("import-from-dev")).toBeNull();
    await act(async () => { fake.enableDevImportScene({ available: true, offerPrompt: false }); });
    await flushMicrotasks();

    // Open at login stays hidden outside packaged Windows/macOS desktop builds with the login-item bridge.
    expect(document.getElementById("open-at-login")).toBeNull();
    const loginState = { supported: true, enabled: false, systemState: "disabled", unsupportedReason: null, ok: true, errorCode: null };
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
      getLoginItemState: async () => loginState,
      setLoginItemEnabled: async () => loginState,
    };
    await rerender({});

    for (const entry of GENERAL_SETTINGS_SEARCH_ENTRIES) {
      expect(entry.targetId).toBeDefined();
      if (entry.targetId) {
        expect(document.getElementById(entry.targetId), `missing search target #${entry.targetId} (${entry.id})`).not.toBeNull();
      }
    }
  }, 15_000);

  it("reads and updates live HostSettings via update_settings for keep awake, worktree origin, and thread title instructions", async () => {
    const { container, fake } = await mountGeneralPage();

    // 1. Keep awake while agents work
    await act(async () => { fake.setKeepAwakeSupported(true); });
    const keepAwakeSwitch = requireElement<HTMLElement>(container, '[role="switch"][aria-label="Keep awake while agents work"]');
    await wait(() => expect(keepAwakeSwitch.getAttribute("aria-disabled")).not.toBe("true"));
    expect(keepAwakeSwitch.getAttribute("aria-checked")).toBe("true");

    await act(async () => { keepAwakeSwitch.click(); });
    await wait(() => {
      expect(fake.received).toContainEqual(expect.objectContaining({ type: "update_settings", keepAwakeWhileAgentsWork: false }));
      expect(keepAwakeSwitch.getAttribute("aria-checked")).toBe("false");
    });

    // 2. Duplicate Start new worktrees from remote toggle is removed from General (canonical copy lives in Projects & Git)
    expect(container.querySelector('[role="switch"][aria-label="Start new worktrees from remote by default"]')).toBeNull();

    // 3. Thread title instructions edit/blur (trimmed) and Reset back to ""
    const textarea = requireElement<HTMLTextAreaElement>(container, 'textarea[aria-label="Thread title instructions"]');
    expect(textarea.disabled).toBe(false);
    const titleFrames = () =>
      fake.received.filter(
        (frame): frame is Extract<typeof frame, { type: "update_settings" }> =>
          frame.type === "update_settings" && frame.threadTitleInstructions !== undefined,
      );

    await act(async () => { textarea.focus(); setNativeControlValue(textarea, "  Prefix titles with subsystem  "); });
    await act(async () => { textarea.blur(); });
    await wait(() => expect(titleFrames().at(-1)?.threadTitleInstructions).toBe("Prefix titles with subsystem"));

    await clickResetButton(container, "thread title instructions");
    await wait(() => expect(titleFrames().at(-1)?.threadTitleInstructions).toBe(""));
    expect(textarea.value).toBe("");
  }, 15_000);

  it("persists and resets Reading & accessibility and Diff client preference stores", async () => {
    const { container, getSettings } = await mountGeneralPage();

    for (const [label, resetLabel, key] of [
      ["Math rendering", "math rendering", "mathRenderingEnabled"],
      ["Collapse diff files by default", "collapse diff files by default", "diffFilesCollapsed"],
      ["Ignore whitespace in diffs", "ignore whitespace in diffs", "diffIgnoreWhitespace"],
    ] as const) {
      const sw = requireElement<HTMLElement>(container, `[role="switch"][aria-label="${label}"]`);
      expect(getSettings()[key]).toBe(true);
      expect(sw.getAttribute("aria-checked")).toBe("true");
      await act(async () => { sw.click(); });
      await flushMicrotasks();
      expect(getSettings()[key]).toBe(false);
      expect(sw.getAttribute("aria-checked")).toBe("false");
      await clickResetButton(container, resetLabel);
      expect(getSettings()[key]).toBe(true);
      expect(sw.getAttribute("aria-checked")).toBe("true");
    }

    for (const [label, resetLabel, key, optionLabel, nextValue] of [
      ["Screen reader announcements", "screen reader announcements", "screenReaderAnnouncements", "Every step", "everything"],
      ["Panel animation speed", "panel animation speed", "panelAnimationDurationMs", "Fast (150 ms)", 150],
      ["Diff layout", "diff layout", "diffLayout", "Side by side", "split"],
    ] as const) {
      expect(getSettings()[key]).toBe(DEFAULT_GENERAL_CLIENT_SETTINGS[key]);
      await selectBaseUiOption(container, label, optionLabel);
      expect(getSettings()[key]).toBe(nextValue);
      await clickResetButton(container, resetLabel);
      expect(getSettings()[key]).toBe(DEFAULT_GENERAL_CLIENT_SETTINGS[key]);
    }

    // Hide test files in diffs -> localStorage["goat.diffHideTestFiles"] === "true" and reset
    const hideTestsSwitch = requireElement<HTMLElement>(container, '[role="switch"][aria-label="Hide test files in diffs"]');
    expect(hideTestsSwitch.getAttribute("aria-checked")).toBe("false");
    await act(async () => { hideTestsSwitch.click(); });
    await flushMicrotasks();
    expect(hideTestsSwitch.getAttribute("aria-checked")).toBe("true");
    expect(localStorage.getItem(HIDE_TEST_FILES_STORAGE_KEY)).toBe("true");

    await clickResetButton(container, "hide test files in diffs");
    expect(hideTestsSwitch.getAttribute("aria-checked")).toBe("false");
    expect(localStorage.getItem(HIDE_TEST_FILES_STORAGE_KEY)).toBe("false");
  }, 15_000);

  it("updates Sidebar & navigation, Destination rail layout, Links & browser, and Side-chat confirmation", async () => {
    const onResetRail = vi.fn();
    const { container, getSettings, rerender } = await mountGeneralPage({ railCustomized: false, onResetRail });

    for (const [label, option, key, expected] of [
      ["Project grouping", "Separate", "sidebarProjectGroupingMode", "separate"],
      ["Project sort order", "Manual order", "sidebarProjectSortOrder", "manual"],
      ["Thread sort order", "Creation date", "sidebarThreadSortOrder", "created_at"],
      ["Open links in", "Built-in browser", "browserLinkTarget", "app"],
    ] as const) {
      await selectBaseUiOption(container, label, option);
      expect(getSettings()[key]).toBe(expected);
    }

    // Destination rail layout: default vs customized
    const railRow = requireElement<HTMLElement>(container, "#destination-rail-layout");
    expect(railRow.textContent).toContain("Using default destination rail layout.");
    expect(findButton(railRow, "Reset rail")?.disabled).toBe(true);

    await rerender({ railCustomized: true, onResetRail });
    expect(railRow.textContent).toContain("Custom destination order or visibility is active on this device.");
    const resetRailBtn = findButton(railRow, "Reset rail");
    expect(resetRailBtn?.disabled).toBe(false);
    await act(async () => { resetRailBtn?.click(); });
    expect(onResetRail).toHaveBeenCalledTimes(1);

    // Address bar search engine -> Custom URL + validation + trim-on-blur persistence
    expect(container.querySelector('input[aria-label="Custom search URL template"]')).toBeNull();
    await selectBaseUiOption(container, "Address bar search engine", "Custom URL");
    expect(getSettings().browserSearchEngine).toBe("custom");

    const customUrlInput = requireElement<HTMLInputElement>(container, 'input[aria-label="Custom search URL template"]');
    const searchEngineRow = requireElement<HTMLElement>(container, "#browser-search-engine");
    await act(async () => { customUrlInput.focus(); setNativeControlValue(customUrlInput, "not-a-url"); });
    await flushMicrotasks();
    // Should not interrupt the user with an alert mid-typing before blur/Enter
    expect(searchEngineRow.querySelector('[role="alert"]')).toBeNull();

    await act(async () => { customUrlInput.blur(); });
    await flushMicrotasks();
    expect(searchEngineRow.querySelector<HTMLElement>('[role="alert"]')?.textContent).toContain("%s");
    expect(getSettings().browserCustomSearchUrl).toBe("");

    await act(async () => { customUrlInput.focus(); setNativeControlValue(customUrlInput, "  https://search.example.com/?q=%s  "); });
    await act(async () => { customUrlInput.blur(); });
    await flushMicrotasks();
    expect(searchEngineRow.querySelector('[role="alert"]')).toBeNull();
    expect(getSettings().browserCustomSearchUrl).toBe("https://search.example.com/?q=%s");
    expect(customUrlInput.value).toBe("https://search.example.com/?q=%s");

    // Browser recording toggles
    const keyPressSwitch = requireElement<HTMLElement>(container, '[role="switch"][aria-label="Show key presses in recordings"]');
    const mouseClickSwitch = requireElement<HTMLElement>(container, '[role="switch"][aria-label="Show mouse clicks in recordings"]');
    expect(getSettings().browserRecordingShowKeyPresses).toBe(false);
    expect(getSettings().browserRecordingShowMousePresses).toBe(false);
    await act(async () => { keyPressSwitch.click(); mouseClickSwitch.click(); });
    await flushMicrotasks();
    expect(getSettings().browserRecordingShowKeyPresses).toBe(true);
    expect(getSettings().browserRecordingShowMousePresses).toBe(true);

    // Side-chat confirmation toggle + Reset
    const sideChatSwitch = requireElement<HTMLElement>(container, '[role="switch"][aria-label="Confirm closing side chat"]');
    expect(sideChatSwitch.getAttribute("aria-checked")).toBe("true");
    expect(localStorage.getItem(SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY)).toBeNull();
    await act(async () => { sideChatSwitch.click(); });
    await flushMicrotasks();
    expect(sideChatSwitch.getAttribute("aria-checked")).toBe("false");
    expect(localStorage.getItem(SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY)).toBe("1");

    await clickResetButton(container, "confirm closing side chat");
    expect(localStorage.getItem(SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY)).toBeNull();
    expect(sideChatSwitch.getAttribute("aria-checked")).toBe("true");
  }, 15_000);

  it("removes duplicate in-page search bar, exposes General/Notifications/Shortcuts tabs, and keeps honest Related settings", async () => {
    const onOpenSettings = vi.fn<(path: SettingsPagePath, hash?: string) => void>();
    const { container } = await mountGeneralPage({ onOpenSettings });

    // 1. Duplicate GeneralSettingsSearchBar is removed (SettingsNav `/` search is canonical)
    expect(container.querySelector("[data-general-section-jumps]")).toBeNull();
    expect(container.querySelector("input[data-general-settings-search]")).toBeNull();

    // 2. Segmented tabs expose General, Notifications, and Shortcuts
    const tabs = Array.from(requireElement<HTMLElement>(container, '[data-settings-tabs="general"]').querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    expect(tabs.map((tab) => tab.getAttribute("data-settings-tab"))).toEqual(["general", "notifications", "shortcuts"]);

    // 3. Related settings buttons & honest PR/Forge status (zero fake switch)
    onOpenSettings.mockClear();
    const relatedSection = requireElement<HTMLElement>(container, "#related-settings");
    const buttons = ["Open Storage", "Open Developer", "Open About"].map((label) => {
      const btn = findButton(relatedSection, label);
      expect(btn).toBeDefined();
      return btn!;
    });
    await act(async () => { for (const btn of buttons) btn.click(); });
    expect(onOpenSettings).toHaveBeenNthCalledWith(1, "/settings/storage", "storage-worktrees");
    expect(onOpenSettings).toHaveBeenNthCalledWith(2, "/settings/developer");
    expect(onOpenSettings).toHaveBeenNthCalledWith(3, "/settings/about");

    const prStatusRow = requireElement<HTMLElement>(container, "#pr-watch-status");
    expect(prStatusRow.textContent).toContain("Forge integration is not available on this host.");
    expect(prStatusRow.querySelector('[role="switch"]')).toBeNull();
    expect(prStatusRow.querySelector('input[type="checkbox"]')).toBeNull();
  }, 15_000);
});
