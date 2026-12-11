// @vitest-environment jsdom
import "../hooks/localFontsFallback";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import * as appearanceFonts from "../../appearanceFonts";
import { TYPOGRAPHY_ADVANCED_STORAGE_KEY } from "../../appearanceFonts";
import { FontFamilyPicker, discoverInstalledFonts } from "../../components/settings/FontFamilyPicker";
import { TypographySection } from "../../components/settings/TypographySettings";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { GhosttyTerminalSurface } from "../../terminal/ghostty/surface";
import {
  isAdvancedTypographyTarget,
  revealSettingsSearchTarget,
  searchableSetting,
} from "../components/settings/settingsSearch";
import {
  CURATED_MONOSPACE_FONTS,
  CURATED_PROPORTIONAL_FONTS,
  __resetLocalFontsFallbackForTests,
  installLocalFontsFallback,
} from "../hooks/localFontsFallback";
import {
  __resetAppearancePrefsForTests,
  applyAppearanceDom,
  initializeAppearance,
} from "../hooks/useAppearancePrefs";
import { __setClientSettingsForTests, getClientSettings, updateClientSettings } from "../hooks/useSettings";
import { __resetThemeStoreForTests, setTheme } from "../hooks/useTheme";
import { V1I18n } from "./i18n.tsx";
import { FallbackToastProviders } from "./V1AppRootOverlay";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
let disposeClientSettings: Disposable | null = null;

function mockGhosttySurfacePending() {
  // Unit project runs without React Compiler; keep TerminalFontPreview's WASM load pending in jsdom
  // so unmemoized ref callbacks do not re-mount in a loop or fetch relative .wasm URLs.
  return vi
    .spyOn(GhosttyTerminalSurface, "create")
    .mockImplementation(() => new Promise<GhosttyTerminalSurface>(() => {}));
}

beforeEach(() => {
  localStorage.clear();
  // Keep curated-font assertions independent of the fonts installed on the test host.
  vi.spyOn(appearanceFonts, "isFontFamilyAvailable").mockReturnValue(true);
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  mockGhosttySurfacePending();
  // @legendapp/list reads clientHeight/offsetHeight to compute visible virtualized rows in jsdom.
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (
    this: HTMLElement,
  ) {
    return Number.parseFloat(this.style.height) || 288;
  });
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (
    this: HTMLElement,
  ) {
    return Number.parseFloat(this.style.height) || 30;
  });
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(288);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
    this: HTMLElement,
  ) {
    const height = Number.parseFloat(this.style.height) || 30;
    return {
      width: 288,
      height,
      top: 0,
      left: 0,
      bottom: height,
      right: 288,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    } as DOMRect;
  });

  globalThis.ResizeObserver = class {
    readonly #callback: ResizeObserverCallback;
    constructor(callback: ResizeObserverCallback) {
      this.#callback = callback;
    }
    observe(target: Element) {
      this.#callback(
        [
          {
            target,
            contentRect: {
              width: 288,
              height: 288,
              top: 0,
              left: 0,
              bottom: 288,
              right: 288,
              x: 0,
              y: 0,
              toJSON: () => ({}),
            },
            borderBoxSize: [{ inlineSize: 288, blockSize: 288 }],
            contentBoxSize: [{ inlineSize: 288, blockSize: 288 }],
            devicePixelContentBoxSize: [{ inlineSize: 288, blockSize: 288 }],
          } as ResizeObserverEntry,
        ],
        this,
      );
    }
    unobserve() {}
    disconnect() {}
  };
  // The curated fallback keeps only faces the canvas probe finds. jsdom with a working canvas measures the machine's
  // real fonts (CI Linux has no Georgia), so pin the probe to "unavailable": the fallback then returns the full
  // curated catalog, as on any machine without canvas metrics.
  vi.spyOn(appearanceFonts, "isFontFamilyAvailable").mockReturnValue(false);
  installLocalFontsFallback();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  disposeClientSettings?.[Symbol.dispose]();
  disposeClientSettings = null;
  vi.restoreAllMocks();
  localStorage.clear();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  document.body.innerHTML = "";
});

function setNativeInputValue(input: HTMLInputElement, nextValue: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, nextValue);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

async function flushAnimationFrame() {
  await act(async () => {
    await new Promise<void>((resolve) => setTimeout(resolve, 40));
  });
}

async function flushMicrotasks() {
  await act(async () => {
    for (let i = 0; i < 6; i += 1) {
      await Promise.resolve();
    }
  });
}

async function renderTypographySection() {
  initializeAppearance();
  discoverInstalledFonts();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      createElement(
        V1I18n,
        null,
        createElement(
          AppAtomRegistryProvider,
          null,
          createElement(FallbackToastProviders, null, createElement(TypographySection)),
        ),
      ),
    );
  });
  await flushMicrotasks();
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

describe("localFontsFallback seam", () => {
  it("tries native window.queryLocalFonts first and falls back to curated system + monospace fonts on failure", async () => {
    const nativeMock = vi
      .fn()
      .mockResolvedValueOnce([{ family: "Native Custom Sans" }, { family: "Native Mono" }])
      .mockRejectedValueOnce(new DOMException("Permission denied", "NotAllowedError"));

    const fakeWindow = { queryLocalFonts: nativeMock } as unknown as Window & {
      queryLocalFonts?: () => Promise<readonly { readonly family: string }[]>;
    };

    __resetLocalFontsFallbackForTests();
    installLocalFontsFallback(fakeWindow);

    const first = await fakeWindow.queryLocalFonts!();
    expect(nativeMock).toHaveBeenCalledTimes(1);
    expect(first.map((f) => f.family)).toEqual(["Native Custom Sans", "Native Mono"]);

    const fallback = await fakeWindow.queryLocalFonts!();
    expect(nativeMock).toHaveBeenCalledTimes(2);
    const families = fallback.map((f) => f.family);
    expect(families.length).toBeGreaterThanOrEqual(4);
    expect(families).toContain("Georgia");
    expect(families).toContain("Menlo");
    expect(CURATED_PROPORTIONAL_FONTS).toContain("Inter");
    expect(CURATED_MONOSPACE_FONTS).toContain("JetBrains Mono");
    expect(CURATED_MONOSPACE_FONTS).toContain("Fira Code");
    expect(CURATED_MONOSPACE_FONTS).toContain("Consolas");

    __resetLocalFontsFallbackForTests();
    installLocalFontsFallback();
  });
});

describe("Appearance font persistence and live CSS custom properties", () => {
  it("persists UI and code font families + sizes to localStorage and applies CSS vars in Light and Dark mode", async () => {
    initializeAppearance();
    setTheme("light");

    await updateClientSettings({
      fontFamilySans: "Georgia",
      fontFamilyCode: "Menlo",
      fontSizeInterface: 17,
      fontSizeCode: 14,
      fontSmoothing: false,
    });
    applyAppearanceDom();

    const persisted = JSON.parse(localStorage.getItem("goat2:v1-client-settings") ?? "{}");
    expect(persisted.fontFamilySans).toBe("Georgia");
    expect(persisted.fontFamilyCode).toBe("Menlo");
    expect(persisted.fontSizeInterface).toBe(17);
    expect(persisted.fontSizeCode).toBe(14);
    expect(persisted.fontSmoothing).toBe(false);

    const root = document.documentElement;
    expect(root.style.getPropertyValue("--font-sans")).toContain("Georgia");
    expect(root.style.getPropertyValue("--goat2-font-sans")).toContain("Georgia");
    expect(root.style.getPropertyValue("--font-mono")).toContain("Menlo");
    expect(root.style.getPropertyValue("--goat2-font-mono")).toContain("Menlo");
    expect(root.style.fontSize).toBe("17px");
    expect(root.style.getPropertyValue("--font-size-code")).toBe("14px");
    expect(root.style.getPropertyValue("--diffs-font-size")).toBe("14px");
    expect(root.style.getPropertyValue("-webkit-font-smoothing")).toBe("");

    // Switch to Dark mode and verify custom properties stay live.
    setTheme("dark");
    expect(root.classList.contains("dark")).toBe(true);
    expect(root.style.getPropertyValue("--font-sans")).toContain("Georgia");
    expect(root.style.getPropertyValue("--font-mono")).toContain("Menlo");

    // Enable advanced separate prompt font & size and verify live application.
    localStorage.setItem(TYPOGRAPHY_ADVANCED_STORAGE_KEY, "true");
    await updateClientSettings({
      fontFamilyComposer: "Fira Code",
      fontSizePrompt: 15,
    });
    window.dispatchEvent(
      new CustomEvent("goat:local_storage_change", {
        detail: { key: TYPOGRAPHY_ADVANCED_STORAGE_KEY },
      }),
    );
    expect(root.style.getPropertyValue("--font-composer")).toContain('"Fira Code"');
    expect(root.style.getPropertyValue("--font-size-prompt")).toBe("15px");

    // Resetting font families back to empty clears overrides so CSS defaults resume.
    await updateClientSettings({ fontFamilySans: "", fontFamilyCode: "" });
    expect(root.style.getPropertyValue("--font-sans")).toBe("");
    expect(root.style.getPropertyValue("--goat2-font-sans")).toBe("");
    expect(root.style.getPropertyValue("--font-mono")).toBe("");
    expect(root.style.getPropertyValue("--goat2-font-mono")).toBe("");
  });

  it("survives corrupted non-string localStorage font values and strips unsafe control/quote/backslash chars", () => {
    const corrupted = {
      ...DEFAULT_CLIENT_SETTINGS,
      fontFamilySans: 12345 as unknown as string,
      fontFamilyCode: { bad: true } as unknown as string,
      fontFamilyComposer: ["not-a-string"] as unknown as string,
    };
    using _corrupted = __setClientSettingsForTests(corrupted);
    localStorage.setItem(TYPOGRAPHY_ADVANCED_STORAGE_KEY, "true");

    expect(() => initializeAppearance()).not.toThrow();
    const root = document.documentElement;
    expect(root.style.getPropertyValue("--font-sans")).toBe("");
    expect(root.style.getPropertyValue("--font-mono")).toBe("");
    expect(root.style.getPropertyValue("--font-composer")).toBe("");

    // Also verify control characters, backslashes, and stray quotes are stripped cleanly.
    using _dirty = __setClientSettingsForTests({
      ...DEFAULT_CLIENT_SETTINGS,
      fontFamilySans: 'Geor\u0000gia\\"\'`',
      fontFamilyCode: "Men\nlo\\'",
    });
    expect(() => applyAppearanceDom()).not.toThrow();
    expect(root.style.getPropertyValue("--font-sans")).toContain("Georgia");
    expect(root.style.getPropertyValue("--font-sans")).not.toContain("\\");
    expect(root.style.getPropertyValue("--font-mono")).toContain("Menlo");
    expect(root.style.getPropertyValue("--font-mono")).not.toContain("\\");
  });
});

describe("Verbatim TypographySection & FontFamilyPicker", () => {
  it("strips text-[14px] and applies text-[length:var(--font-size-prompt,var(--text-sm))] in PromptFontPreview", async () => {
    const container = await renderTypographySection();
    const tiptap = container.querySelector<HTMLElement>(".composer-tiptap");
    expect(tiptap).not.toBeNull();
    const classes = tiptap!.className.split(/\s+/);
    expect(classes).not.toContain("text-[14px]");
    expect(classes).toContain("text-[length:var(--font-size-prompt,var(--text-sm))]");
    expect(classes).toContain("leading-normal");
  });
  it("searches, selects, persists, and resets UI & Monospace font families", async () => {
    const container = await renderTypographySection();

    // Open Interface font family picker combobox.
    const interfaceTrigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Interface font family"]',
    );
    expect(interfaceTrigger).not.toBeNull();

    await act(async () => {
      interfaceTrigger!.click();
    });

    const searchInput = document.querySelector<HTMLInputElement>(
      'input[placeholder="Search fonts…"]',
    );
    expect(searchInput).not.toBeNull();

    // Filter to Georgia and select it.
    await act(async () => {
      setNativeInputValue(searchInput!, "Georg");
    });
    await flushAnimationFrame();

    const georgiaOption = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (el) => el.textContent?.includes("Georgia"),
    );
    expect(georgiaOption).toBeDefined();

    await act(async () => {
      georgiaOption!.click();
    });

    expect(getClientSettings().fontFamilySans).toBe("Georgia");
    expect(document.documentElement.style.getPropertyValue("--font-sans")).toContain("Georgia");
    expect(document.documentElement.style.getPropertyValue("--goat2-font-sans")).toContain("Georgia");

    // Select Menlo in Monospace font picker.
    const monoTrigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Monospace font family"]',
    );
    expect(monoTrigger).not.toBeNull();

    await act(async () => {
      monoTrigger!.click();
    });
    await flushAnimationFrame();

    const monoSearch = document.querySelector<HTMLInputElement>(
      'input[placeholder="Search fonts…"]',
    );
    expect(monoSearch).not.toBeNull();
    await act(async () => {
      setNativeInputValue(monoSearch!, "Menlo");
    });
    await flushAnimationFrame();

    const menloOption = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (el) => el.textContent?.includes("Menlo"),
    );
    expect(menloOption).toBeDefined();
    await act(async () => {
      menloOption!.click();
    });

    expect(getClientSettings().fontFamilyCode).toBe("Menlo");
    expect(document.documentElement.style.getPropertyValue("--font-mono")).toContain("Menlo");

    // Reset Interface font via GOAT 1's SettingResetButton.
    const resetInterfaceBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Reset interface font to default"]',
    );
    expect(resetInterfaceBtn).not.toBeNull();
    await act(async () => {
      resetInterfaceBtn!.click();
    });
    expect(getClientSettings().fontFamilySans).toBe("");
    expect(document.documentElement.style.getPropertyValue("--font-sans")).toBe("");

    // Reset Monospace font via GOAT 1's SettingResetButton.
    const resetMonoBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Reset monospace font to default"]',
    );
    expect(resetMonoBtn).not.toBeNull();
    await act(async () => {
      resetMonoBtn!.click();
    });
    expect(getClientSettings().fontFamilyCode).toBe("");
    expect(document.documentElement.style.getPropertyValue("--font-mono")).toBe("");
  });

  it("rejects non-monospace fonts in requireMonospace FontFamilyPicker and keeps current font", async () => {
    discoverInstalledFonts();
    vi.spyOn(appearanceFonts, "isMonospaceFamily").mockImplementation(
      (family) => family.toLowerCase() !== "georgia",
    );
    const onSelect = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(
            FallbackToastProviders,
            null,
            createElement(FontFamilyPicker, {
              ariaLabel: "Code font family",
              defaultFamily: "SF Mono",
              selectedFamily: "Menlo",
              requireMonospace: true,
              onSelect,
            }),
          ),
        ),
      );
    });
    await flushMicrotasks();
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const trigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Code font family"]',
    )!;
    await act(async () => {
      trigger.click();
    });

    const searchInput = document.querySelector<HTMLInputElement>(
      'input[placeholder="Search fonts…"]',
    )!;
    await act(async () => {
      setNativeInputValue(searchInput, "Georgia");
    });
    await flushAnimationFrame();

    const georgiaOption = Array.from(document.querySelectorAll<HTMLElement>('[role="option"]')).find(
      (el) => el.textContent?.includes("Georgia"),
    )!;
    await act(async () => {
      georgiaOption.click();
    });

    expect(onSelect).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain('"Georgia" is not monospace');
  });

  it("toggles Advanced typography rows and persists goat:typography-advanced", async () => {
    const container = await renderTypographySection();

    // Simple mode hides Prompt font & Terminal font rows.
    expect(container.querySelector("#prompt-font")).toBeNull();
    expect(container.querySelector("#terminal-font")).toBeNull();

    const advancedSwitch = container.querySelector<HTMLElement>(
      '[aria-label="Show advanced typography settings"]',
    )!;
    await act(async () => {
      advancedSwitch.click();
    });

    expect(localStorage.getItem(TYPOGRAPHY_ADVANCED_STORAGE_KEY)).toBe("true");
    expect(container.querySelector("#prompt-font")).not.toBeNull();
    expect(container.querySelector("#code-font")).not.toBeNull();
    expect(container.querySelector("#terminal-font")).not.toBeNull();

    // Toggle Word wrap switch and verify persistence.
    const wordWrapSwitch = container.querySelector<HTMLElement>(
      '[aria-label="Wrap code, diffs, and file previews by default"]',
    )!;
    const beforeWrap = getClientSettings().wordWrap;
    await act(async () => {
      wordWrapSwitch.click();
    });
    expect(getClientSettings().wordWrap).toBe(!beforeWrap);
  });

  it("shows empty state in FontFamilyPicker when search matches nothing", async () => {
    discoverInstalledFonts();
    const onSelect = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        createElement(
          V1I18n,
          null,
          createElement(
            FallbackToastProviders,
            null,
            createElement(FontFamilyPicker, {
              ariaLabel: "Test font family",
              defaultFamily: "SF Pro",
              selectedFamily: "",
              onSelect,
            }),
          ),
        ),
      );
    });
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const trigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Test font family"]',
    )!;
    await act(async () => {
      trigger.click();
    });

    const searchInput = document.querySelector<HTMLInputElement>(
      'input[placeholder="Search fonts…"]',
    )!;
    await act(async () => {
      setNativeInputValue(searchInput, "zzz-no-such-font-xyz");
    });

    expect(document.body.textContent).toContain("No fonts found.");
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("exposes typography rows and advanced reveal logic in settingsSearch seam", () => {
    expect(searchableSetting("interface-font")).toEqual({
      id: "interface-font",
      title: "Interface font",
    });
    expect(searchableSetting("code-font")).toEqual({
      id: "code-font",
      title: "Code font",
    });
    expect(isAdvancedTypographyTarget("prompt-font")).toBe(true);
    expect(isAdvancedTypographyTarget("terminal-font")).toBe(true);
    expect(isAdvancedTypographyTarget("interface-font")).toBe(false);

    expect(localStorage.getItem(TYPOGRAPHY_ADVANCED_STORAGE_KEY)).toBeNull();
    revealSettingsSearchTarget("terminal-font");
    expect(localStorage.getItem(TYPOGRAPHY_ADVANCED_STORAGE_KEY)).toBe("true");
  });
});
