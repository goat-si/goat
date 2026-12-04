// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  connectSnoozeSettings,
  DEFAULT_GENERAL_CLIENT_SETTINGS,
  updateGeneralClientSettings,
  useGeneralClientSettings,
  type GeneralClientSettings,
} from "@v1/surfaces";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  MENU_BAR_RESIDENCY_STORAGE_KEY,
  readMenuBarResidencyEnabled,
  resetResidencyPreferences,
  writeMenuBarResidencyEnabled,
} from "../onboarding/residencyStore.ts";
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
let scrollIntoViewSpy = vi.fn<(arg?: boolean | ScrollIntoViewOptions) => void>();
let originalScrollIntoView: typeof Element.prototype.scrollIntoView;
let originalMatchMedia: typeof window.matchMedia;
let originalResizeObserver: typeof globalThis.ResizeObserver;

function createStubMatchMedia(): typeof window.matchMedia {
  return (query: string) =>
    ({
      matches: false,
      media: query,
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

class StubResizeObserver implements ResizeObserver {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

beforeEach(async () => {
  originalScrollIntoView = Element.prototype.scrollIntoView;
  originalMatchMedia = window.matchMedia;
  originalResizeObserver = globalThis.ResizeObserver;

  scrollIntoViewSpy = vi.fn<(arg?: boolean | ScrollIntoViewOptions) => void>();
  Element.prototype.scrollIntoView = scrollIntoViewSpy;
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: createStubMatchMedia(),
  });
  globalThis.ResizeObserver = StubResizeObserver;

  localStorage.clear();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  resetResidencyPreferences();
  writeConfirmSideChatClose(true);
  await updateGeneralClientSettings({ ...DEFAULT_GENERAL_CLIENT_SETTINGS });
});

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) {
    cleanup();
  }
  await updateGeneralClientSettings({ ...DEFAULT_GENERAL_CLIENT_SETTINGS });
  writeConfirmSideChatClose(true);
  resetResidencyPreferences();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  localStorage.clear();

  Element.prototype.scrollIntoView = originalScrollIntoView;
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: originalMatchMedia,
  });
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

async function flushMacrotasks(ms = 20): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

function requireElement<T extends Element>(root: ParentNode, selector: string): T {
  const found = root.querySelector<T>(selector);
  if (!found) {
    throw new Error(`Expected element matching selector: ${selector}`);
  }
  return found;
}

function setNativeControlValue(
  control: HTMLInputElement | HTMLTextAreaElement,
  value: string,
): void {
  const proto =
    control instanceof HTMLTextAreaElement
      ? HTMLTextAreaElement.prototype
      : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, "value")?.set;
  if (!setter) {
    throw new Error("Could not resolve native value setter");
  }
  setter.call(control, value);
  control.dispatchEvent(new Event("input", { bubbles: true }));
}

async function selectBaseUiOption(
  container: HTMLElement,
  ariaLabel: string,
  optionLabel: string,
): Promise<void> {
  const trigger = requireElement<HTMLElement>(container, `[aria-label="${ariaLabel}"]`);
  await act(async () => {
    trigger.click();
  });
  await flushMicrotasks();

  const openPopup =
    document.querySelector<HTMLElement>('[data-slot="select-popup"][data-open]') ??
    (() => {
      const controlsId = trigger.getAttribute("aria-controls");
      return controlsId ? document.getElementById(controlsId) : null;
    })();
  const scope: ParentNode = openPopup ?? document;
  const options = Array.from(scope.querySelectorAll<HTMLElement>('[role="option"]'));
  const target = options.find((el) => el.textContent?.trim() === optionLabel);
  if (!target) {
    const labels = options.map((el) => el.textContent?.trim() ?? "").join(", ");
    throw new Error(`Option "${optionLabel}" not found for "${ariaLabel}". Found: [${labels}]`);
  }
  await act(async () => {
    target.click();
  });
  await flushMicrotasks();
}

async function clickResetButton(container: HTMLElement, label: string): Promise<void> {
  const button = requireElement<HTMLButtonElement>(
    container,
    `button[aria-label="Reset ${label} to default"]`,
  );
  await act(async () => {
    button.click();
  });
  await flushMicrotasks();
}

function SettingsObserver({
  onSnapshot,
}: {
  readonly onSnapshot: (snapshot: GeneralClientSettings) => void;
}) {
  const settings = useGeneralClientSettings();
  onSnapshot(settings);
  return null;
}

async function mountGeneralPage(initialProps: GeneralSettingsMainProps = {}) {
  const fake = new FakeHost(demoWorld(), {
    connect: "open",
    now: () => "2026-11-30T09:00:00.000Z",
  });
  const client = new HostClient(fake, {
    outbox: memoryStorage(),
    cache: null,
    demo: "general-settings-page",
  });
  const disconnectSnooze = connectSnoozeSettings(client);
  await new Promise((resolve) => setTimeout(resolve, 15));

  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);

  let latestSettings: GeneralClientSettings = { ...DEFAULT_GENERAL_CLIENT_SETTINGS };
  const renderTree = (props: GeneralSettingsMainProps) => (
    <HostProvider
      value={{
        client,
        now: () => new Date("2026-11-30T09:00:00.000Z"),
        desktop: true,
        build: null,
      }}
    >
      <SettingsObserver
        onSnapshot={(snapshot) => {
          latestSettings = snapshot;
        }}
      />
      <GeneralSettingsMain {...props} />
    </HostProvider>
  );

  act(() => {
    root.render(renderTree(initialProps));
  });

  cleanups.push(() => {
    disconnectSnooze();
    act(() => {
      root.unmount();
    });
    container.remove();
    client.close();
  });

  await flushMacrotasks();

  return {
    container,
    fake,
    client,
    getSettings: (): GeneralClientSettings => latestSettings,
    rerender: async (nextProps: GeneralSettingsMainProps) => {
      act(() => {
        root.render(renderTree(nextProps));
      });
      await flushMicrotasks();
    },
  };
}

describe("GeneralSettingsPage integration", () => {
  it("renders data-settings-page='general' plus every section anchor and search targetId in the DOM", async () => {
    const { container, fake } = await mountGeneralPage();

    const pageRoot = container.querySelector<HTMLElement>('[data-settings-page="general"]');
    expect(pageRoot).not.toBeNull();

    for (const anchor of GENERAL_SECTION_ANCHORS) {
      expect(document.getElementById(anchor.id), `missing section anchor #${anchor.id}`).not.toBeNull();
    }

    // Import from GOAT 2 (Dev) stays hidden until host_status advertises devImport.available.
    expect(document.getElementById("import-from-dev")).toBeNull();
    await act(async () => {
      fake.enableDevImportScene({ available: true, offerPrompt: false });
    });
    await flushMicrotasks();

    for (const entry of GENERAL_SETTINGS_SEARCH_ENTRIES) {
      expect(entry.targetId).toBeDefined();
      if (entry.targetId) {
        expect(
          document.getElementById(entry.targetId),
          `missing search target #${entry.targetId} (${entry.id})`,
        ).not.toBeNull();
      }
    }
  }, 15_000);

  it("reads and updates live HostSettings via update_settings for keep awake, worktree origin, and thread title instructions", async () => {
    const { container, fake } = await mountGeneralPage();

    // 1. Keep awake while agents work
    await act(async () => {
      fake.setKeepAwakeSupported(true);
    });
    await flushMicrotasks();

    const keepAwakeSwitch = requireElement<HTMLElement>(
      container,
      '[role="switch"][aria-label="Keep awake while agents work"]',
    );
    expect(keepAwakeSwitch.getAttribute("aria-disabled")).not.toBe("true");
    expect(keepAwakeSwitch.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      keepAwakeSwitch.click();
    });
    await flushMacrotasks();

    expect(fake.received).toContainEqual(
      expect.objectContaining({
        type: "update_settings",
        keepAwakeWhileAgentsWork: false,
      }),
    );
    expect(keepAwakeSwitch.getAttribute("aria-checked")).toBe("false");

    // 2. Start new worktrees from remote by default
    const originSwitch = requireElement<HTMLElement>(
      container,
      '[role="switch"][aria-label="Start new worktrees from remote by default"]',
    );
    expect(originSwitch.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      originSwitch.click();
    });
    await flushMacrotasks();

    expect(fake.received).toContainEqual(
      expect.objectContaining({
        type: "update_settings",
        newWorktreesStartFromOrigin: false,
      }),
    );
    expect(originSwitch.getAttribute("aria-checked")).toBe("false");

    // 3. Thread title instructions edit/blur (trimmed) and Reset back to ""
    const textarea = requireElement<HTMLTextAreaElement>(
      container,
      'textarea[aria-label="Thread title instructions"]',
    );
    expect(textarea.disabled).toBe(false);

    await act(async () => {
      textarea.focus();
      setNativeControlValue(textarea, "  Prefix titles with subsystem  ");
    });
    await act(async () => {
      textarea.blur();
    });
    await flushMacrotasks();

    const savedFrames = fake.received.filter(
      (frame): frame is Extract<typeof frame, { type: "update_settings" }> =>
        frame.type === "update_settings" && frame.threadTitleInstructions !== undefined,
    );
    expect(savedFrames.at(-1)?.threadTitleInstructions).toBe("Prefix titles with subsystem");

    await clickResetButton(container, "thread title instructions");
    await flushMacrotasks();

    const resetFrames = fake.received.filter(
      (frame): frame is Extract<typeof frame, { type: "update_settings" }> =>
        frame.type === "update_settings" && frame.threadTitleInstructions !== undefined,
    );
    expect(resetFrames.at(-1)?.threadTitleInstructions).toBe("");
    expect(textarea.value).toBe("");
  }, 15_000);

  it("persists and resets Reading & accessibility and Diff client preference stores", async () => {
    const { container, getSettings } = await mountGeneralPage();

    // Math rendering
    const mathSwitch = requireElement<HTMLElement>(
      container,
      '[role="switch"][aria-label="Math rendering"]',
    );
    expect(getSettings().mathRenderingEnabled).toBe(false);
    expect(mathSwitch.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      mathSwitch.click();
    });
    await flushMicrotasks();
    expect(getSettings().mathRenderingEnabled).toBe(true);
    expect(mathSwitch.getAttribute("aria-checked")).toBe("true");

    await clickResetButton(container, "math rendering");
    expect(getSettings().mathRenderingEnabled).toBe(false);
    expect(mathSwitch.getAttribute("aria-checked")).toBe("false");

    // Screen reader announcements
    expect(getSettings().screenReaderAnnouncements).toBe("status");
    await selectBaseUiOption(container, "Screen reader announcements", "Every step");
    expect(getSettings().screenReaderAnnouncements).toBe("everything");

    await clickResetButton(container, "screen reader announcements");
    expect(getSettings().screenReaderAnnouncements).toBe(
      DEFAULT_GENERAL_CLIENT_SETTINGS.screenReaderAnnouncements,
    );

    // Panel animation speed
    expect(getSettings().panelAnimationDurationMs).toBe(
      DEFAULT_GENERAL_CLIENT_SETTINGS.panelAnimationDurationMs,
    );
    await selectBaseUiOption(container, "Panel animation speed", "Fast (150 ms)");
    expect(getSettings().panelAnimationDurationMs).toBe(150);

    await clickResetButton(container, "panel animation speed");
    expect(getSettings().panelAnimationDurationMs).toBe(
      DEFAULT_GENERAL_CLIENT_SETTINGS.panelAnimationDurationMs,
    );

    // Diff layout -> Side by side ("split") and reset
    expect(getSettings().diffLayout).toBe("stacked");
    await selectBaseUiOption(container, "Diff layout", "Side by side");
    expect(getSettings().diffLayout).toBe("split");

    await clickResetButton(container, "diff layout");
    expect(getSettings().diffLayout).toBe(DEFAULT_GENERAL_CLIENT_SETTINGS.diffLayout);

    // Collapse diff files by default -> false and reset
    const collapseSwitch = requireElement<HTMLElement>(
      container,
      '[role="switch"][aria-label="Collapse diff files by default"]',
    );
    expect(getSettings().diffFilesCollapsed).toBe(true);
    await act(async () => {
      collapseSwitch.click();
    });
    await flushMicrotasks();
    expect(getSettings().diffFilesCollapsed).toBe(false);

    await clickResetButton(container, "collapse diff files by default");
    expect(getSettings().diffFilesCollapsed).toBe(true);

    // Ignore whitespace in diffs -> false and reset
    const whitespaceSwitch = requireElement<HTMLElement>(
      container,
      '[role="switch"][aria-label="Ignore whitespace in diffs"]',
    );
    expect(getSettings().diffIgnoreWhitespace).toBe(true);
    await act(async () => {
      whitespaceSwitch.click();
    });
    await flushMicrotasks();
    expect(getSettings().diffIgnoreWhitespace).toBe(false);

    await clickResetButton(container, "ignore whitespace in diffs");
    expect(getSettings().diffIgnoreWhitespace).toBe(true);

    // Hide test files in diffs -> localStorage["goat.diffHideTestFiles"] === "true" and reset
    const hideTestsSwitch = requireElement<HTMLElement>(
      container,
      '[role="switch"][aria-label="Hide test files in diffs"]',
    );
    expect(hideTestsSwitch.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      hideTestsSwitch.click();
    });
    await flushMicrotasks();
    expect(hideTestsSwitch.getAttribute("aria-checked")).toBe("true");
    expect(localStorage.getItem(HIDE_TEST_FILES_STORAGE_KEY)).toBe("true");

    await clickResetButton(container, "hide test files in diffs");
    expect(hideTestsSwitch.getAttribute("aria-checked")).toBe("false");
    expect(localStorage.getItem(HIDE_TEST_FILES_STORAGE_KEY)).toBe("false");
  }, 15_000);

  it("updates Sidebar & navigation, Destination rail layout, Links & browser, and Side-chat confirmation", async () => {
    const onResetRail = vi.fn();
    const { container, getSettings, rerender } = await mountGeneralPage({
      railCustomized: false,
      onResetRail,
    });

    // Sidebar selects
    await selectBaseUiOption(container, "Project grouping", "Separate");
    expect(getSettings().sidebarProjectGroupingMode).toBe("separate");

    await selectBaseUiOption(container, "Project sort order", "Manual order");
    expect(getSettings().sidebarProjectSortOrder).toBe("manual");

    await selectBaseUiOption(container, "Thread sort order", "Creation date");
    expect(getSettings().sidebarThreadSortOrder).toBe("created_at");

    // Destination rail layout: default vs customized
    const railRow = requireElement<HTMLElement>(container, "#destination-rail-layout");
    expect(railRow.textContent).toContain("Using default destination rail layout.");
    const disabledResetRailBtn = Array.from(
      railRow.querySelectorAll<HTMLButtonElement>("button"),
    ).find((btn) => btn.textContent?.trim() === "Reset rail");
    expect(disabledResetRailBtn).toBeDefined();
    expect(disabledResetRailBtn?.disabled).toBe(true);

    await rerender({ railCustomized: true, onResetRail });
    expect(railRow.textContent).toContain(
      "Custom destination order or visibility is active on this device.",
    );
    const enabledResetRailBtn = Array.from(
      railRow.querySelectorAll<HTMLButtonElement>("button"),
    ).find((btn) => btn.textContent?.trim() === "Reset rail");
    expect(enabledResetRailBtn).toBeDefined();
    expect(enabledResetRailBtn?.disabled).toBe(false);

    await act(async () => {
      enabledResetRailBtn?.click();
    });
    expect(onResetRail).toHaveBeenCalledTimes(1);

    // Links & browser: Open links in -> Built-in browser ("app")
    await selectBaseUiOption(container, "Open links in", "Built-in browser");
    expect(getSettings().browserLinkTarget).toBe("app");

    // Address bar search engine -> Custom URL + validation + trim-on-blur persistence
    expect(
      container.querySelector('input[aria-label="Custom search URL template"]'),
    ).toBeNull();
    await selectBaseUiOption(container, "Address bar search engine", "Custom URL");
    expect(getSettings().browserSearchEngine).toBe("custom");

    const customUrlInput = requireElement<HTMLInputElement>(
      container,
      'input[aria-label="Custom search URL template"]',
    );
    const searchEngineRow = requireElement<HTMLElement>(container, "#browser-search-engine");

    await act(async () => {
      customUrlInput.focus();
      setNativeControlValue(customUrlInput, "not-a-url");
    });
    await flushMicrotasks();
    // Should not interrupt the user with an alert mid-typing before blur/Enter
    expect(searchEngineRow.querySelector('[role="alert"]')).toBeNull();

    await act(async () => {
      customUrlInput.blur();
    });
    await flushMicrotasks();

    const alertEl = searchEngineRow.querySelector<HTMLElement>('[role="alert"]');
    expect(alertEl).not.toBeNull();
    expect(alertEl?.textContent).toContain("%s");
    expect(getSettings().browserCustomSearchUrl).toBe("");

    await act(async () => {
      customUrlInput.focus();
      setNativeControlValue(customUrlInput, "  https://search.example.com/?q=%s  ");
    });
    await act(async () => {
      customUrlInput.blur();
    });
    await flushMicrotasks();

    expect(searchEngineRow.querySelector('[role="alert"]')).toBeNull();
    expect(getSettings().browserCustomSearchUrl).toBe("https://search.example.com/?q=%s");
    expect(customUrlInput.value).toBe("https://search.example.com/?q=%s");

    // Browser recording toggles
    const keyPressSwitch = requireElement<HTMLElement>(
      container,
      '[role="switch"][aria-label="Show key presses in recordings"]',
    );
    const mouseClickSwitch = requireElement<HTMLElement>(
      container,
      '[role="switch"][aria-label="Show mouse clicks in recordings"]',
    );
    expect(getSettings().browserRecordingShowKeyPresses).toBe(false);
    expect(getSettings().browserRecordingShowMousePresses).toBe(false);

    await act(async () => {
      keyPressSwitch.click();
      mouseClickSwitch.click();
    });
    await flushMicrotasks();

    expect(getSettings().browserRecordingShowKeyPresses).toBe(true);
    expect(getSettings().browserRecordingShowMousePresses).toBe(true);

    // Side-chat confirmation toggle + Reset
    const sideChatSwitch = requireElement<HTMLElement>(
      container,
      '[role="switch"][aria-label="Confirm closing side chat"]',
    );
    expect(sideChatSwitch.getAttribute("aria-checked")).toBe("true");
    expect(localStorage.getItem(SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY)).toBeNull();

    await act(async () => {
      sideChatSwitch.click();
    });
    await flushMicrotasks();

    expect(sideChatSwitch.getAttribute("aria-checked")).toBe("false");
    expect(localStorage.getItem(SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY)).toBe("1");

    await clickResetButton(container, "confirm closing side chat");
    expect(localStorage.getItem(SIDE_CHAT_CLOSE_WITHOUT_ASKING_KEY)).toBeNull();
    expect(sideChatSwitch.getAttribute("aria-checked")).toBe("true");
  }, 15_000);

  it("supports section quick-jumps, in-page/cross-page settings search, and honest Related settings", async () => {
    const onOpenSettings = vi.fn<(path: SettingsPagePath, hash?: string) => void>();
    const { container } = await mountGeneralPage({ onOpenSettings });

    // 1. Section quick-jump pills render when query is empty and scroll + focus target section
    const jumpsNav = requireElement<HTMLElement>(container, "[data-general-section-jumps]");
    const jumpButtons = Array.from(jumpsNav.querySelectorAll<HTMLButtonElement>("button"));
    expect(jumpButtons).toHaveLength(GENERAL_SECTION_ANCHORS.length);

    const diffPill = jumpButtons.find((btn) => btn.textContent?.trim() === "Diff");
    expect(diffPill).toBeDefined();
    await act(async () => {
      diffPill?.click();
    });
    expect(scrollIntoViewSpy).toHaveBeenCalled();
    expect(document.activeElement).toBe(document.getElementById("diff-settings"));

    // 2. Typing "whitespace" shows "Ignore whitespace in diffs" under "On this page"; clicking focuses target & clears input
    const searchInput = requireElement<HTMLInputElement>(
      container,
      "input[data-general-settings-search]",
    );
    scrollIntoViewSpy.mockClear();

    await act(async () => {
      searchInput.focus();
      setNativeControlValue(searchInput, "whitespace");
    });
    await flushMicrotasks();

    const listbox = requireElement<HTMLElement>(
      container,
      '[role="listbox"][aria-label="Matching settings"]',
    );
    expect(listbox.textContent).toContain("On this page");
    const whitespaceOption = Array.from(
      listbox.querySelectorAll<HTMLButtonElement>('[role="option"]'),
    ).find((el) => el.textContent?.includes("Ignore whitespace in diffs"));
    expect(whitespaceOption).toBeDefined();

    await act(async () => {
      whitespaceOption?.click();
    });
    await flushMicrotasks();

    expect(scrollIntoViewSpy).toHaveBeenCalled();
    expect(document.activeElement).toBe(document.getElementById("diff-ignore-whitespace"));
    expect(searchInput.value).toBe("");

    // 3. Typing "diagnostics" shows "Developer" under "Other settings pages"; pressing Enter opens it and clears search
    await act(async () => {
      searchInput.focus();
      setNativeControlValue(searchInput, "diagnostics");
    });
    await flushMicrotasks();

    const diagnosticsListbox = requireElement<HTMLElement>(
      container,
      '[role="listbox"][aria-label="Matching settings"]',
    );
    expect(diagnosticsListbox.textContent).toContain("Other settings pages");
    expect(diagnosticsListbox.textContent).toContain("Developer");

    await act(async () => {
      searchInput.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }),
      );
    });
    await flushMicrotasks();

    expect(onOpenSettings).toHaveBeenCalledWith("/settings/developer", undefined);
    expect(searchInput.value).toBe("");

    // 4. Typing "worktree cleanup" and clicking "Storage" opens "/settings/storage" with "storage-worktrees"
    onOpenSettings.mockClear();
    await act(async () => {
      searchInput.focus();
      setNativeControlValue(searchInput, "worktree cleanup");
    });
    await flushMicrotasks();

    const storageListbox = requireElement<HTMLElement>(
      container,
      '[role="listbox"][aria-label="Matching settings"]',
    );
    const storageOption = Array.from(
      storageListbox.querySelectorAll<HTMLButtonElement>('[role="option"]'),
    ).find((el) => el.textContent?.includes("Storage"));
    expect(storageOption).toBeDefined();

    await act(async () => {
      storageOption?.click();
    });
    await flushMicrotasks();

    expect(onOpenSettings).toHaveBeenCalledWith("/settings/storage", "storage-worktrees");
    expect(searchInput.value).toBe("");

    // 5. Typing "zzzznonexistent" shows empty state; pressing Escape clears input
    await act(async () => {
      searchInput.focus();
      setNativeControlValue(searchInput, "zzzznonexistent");
    });
    await flushMicrotasks();

    const emptyListbox = requireElement<HTMLElement>(
      container,
      '[role="listbox"][aria-label="Matching settings"]',
    );
    expect(emptyListbox.textContent).toContain("No matching settings found.");

    await act(async () => {
      searchInput.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
      );
    });
    await flushMicrotasks();

    expect(searchInput.value).toBe("");
    expect(container.querySelector("[data-general-section-jumps]")).not.toBeNull();

    // 6. Related settings buttons & honest PR/Forge status (zero fake switch)
    onOpenSettings.mockClear();
    const relatedSection = requireElement<HTMLElement>(container, "#related-settings");
    const relatedButtons = Array.from(relatedSection.querySelectorAll<HTMLButtonElement>("button"));

    const openStorageBtn = relatedButtons.find((btn) => btn.textContent?.trim() === "Open Storage");
    const openDeveloperBtn = relatedButtons.find(
      (btn) => btn.textContent?.trim() === "Open Developer",
    );
    const openAboutBtn = relatedButtons.find((btn) => btn.textContent?.trim() === "Open About");
    expect(openStorageBtn).toBeDefined();
    expect(openDeveloperBtn).toBeDefined();
    expect(openAboutBtn).toBeDefined();

    await act(async () => {
      openStorageBtn?.click();
      openDeveloperBtn?.click();
      openAboutBtn?.click();
    });

    expect(onOpenSettings).toHaveBeenNthCalledWith(1, "/settings/storage", "storage-worktrees");
    expect(onOpenSettings).toHaveBeenNthCalledWith(2, "/settings/developer");
    expect(onOpenSettings).toHaveBeenNthCalledWith(3, "/settings/about");

    const prStatusRow = requireElement<HTMLElement>(container, "#pr-watch-status");
    expect(prStatusRow.textContent).toContain("Forge integration is not available on this host.");
    expect(prStatusRow.querySelector('[role="switch"]')).toBeNull();
    expect(prStatusRow.querySelector('input[type="checkbox"]')).toBeNull();
  }, 15_000);

  it("hides the menu-bar residency section in plain web browsers without a desktop bridge", async () => {
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    const { container } = await mountGeneralPage();

    expect(container.querySelector("#menu-bar-residency")).toBeNull();
    expect(container.querySelector("#menu-bar-residency-toggle")).toBeNull();
    expect(container.textContent).not.toContain("Menu bar & background");
  }, 15_000);

  it("renders the menu-bar residency toggle on desktop macOS, mirrors residencyStore, forwards to desktop bridge, and localizes in EN and KO", async () => {
    const setMenuBarResidency = vi.fn<(enabled: boolean) => void>();
    (window as { goat2Desktop?: unknown }).goat2Desktop = {
      platform: "darwin",
      setMenuBarResidency,
    };

    const { container, rerender } = await mountGeneralPage();

    const residencySection = requireElement<HTMLElement>(container, "#menu-bar-residency");
    expect(residencySection.textContent).toContain("Menu bar & background");
    expect(residencySection.textContent).toContain(
      "Keep running in menu bar when closing the window",
    );

    const residencySwitch = requireElement<HTMLElement>(
      residencySection,
      '[role="switch"][aria-label="Keep running in menu bar when closing the window"]',
    );
    expect(readMenuBarResidencyEnabled()).toBe(true);
    expect(residencySwitch.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      residencySwitch.click();
    });
    await flushMicrotasks();

    expect(residencySwitch.getAttribute("aria-checked")).toBe("false");
    expect(readMenuBarResidencyEnabled()).toBe(false);
    expect(localStorage.getItem(MENU_BAR_RESIDENCY_STORAGE_KEY)).toBe("false");
    expect(setMenuBarResidency).toHaveBeenLastCalledWith(false);

    // External update from onboarding J1 mirrors immediately into Settings › General and desktop bridge
    await act(async () => {
      writeMenuBarResidencyEnabled(true);
    });
    await flushMicrotasks();

    expect(residencySwitch.getAttribute("aria-checked")).toBe("true");
    expect(localStorage.getItem(MENU_BAR_RESIDENCY_STORAGE_KEY)).toBe("true");
    expect(setMenuBarResidency).toHaveBeenLastCalledWith(true);

    // Korean localization
    await act(async () => {
      setWebLocaleForTest("ko");
    });
    await flushMicrotasks();

    expect(residencySection.textContent).toContain("메뉴 막대 및 백그라운드");
    const koSwitch = requireElement<HTMLElement>(
      residencySection,
      '[role="switch"][aria-label="창을 닫아도 메뉴 막대에서 계속 실행"]',
    );
    expect(koSwitch.getAttribute("aria-checked")).toBe("true");

    // Explicit showMenuBarResidency prop can override capability detection
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    await rerender({ showMenuBarResidency: true });
    expect(container.querySelector("#menu-bar-residency")).not.toBeNull();

    await rerender({ showMenuBarResidency: false });
    expect(container.querySelector("#menu-bar-residency")).toBeNull();
  }, 15_000);
});
