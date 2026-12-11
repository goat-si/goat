// @vitest-environment jsdom
// PRD part6 appearance (Open VSX, carried over from GOAT 1): Settings > Appearance searches open-source themes on
// Open VSX, installs one as a selectable GOAT 2 palette, updates it in place on a second install, and keeps it across
// a restart. Open VSX is faked at the fetch boundary with a real VSIX built from the same files GOAT 1's tests use.
import { sha256 } from "@noble/hashes/sha2.js";
import JSZip from "jszip";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { setWebLocaleForTest } from "../../../i18n/index.ts";
import { SETTINGS_APPEARANCE_PATH } from "../../../settings/SettingsMode.tsx";
import { GhosttyTerminalSurface } from "../../terminal/ghostty/surface";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { __resetAppearancePrefsForTests, initializeAppearance } from "../hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests, setTheme } from "../hooks/useTheme.ts";
import { setGoat2Location } from "../npm/tanstack-react-router.tsx";
import { AppearanceSettingsScreen } from "./AppearanceSettingsScreen.tsx";
import { __resetThemePaletteForTests, parseColorToRgba } from "./appearanceThemeImport.ts";
import { V1I18n } from "./i18n.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ROOT = "https://open-vsx.org/api/demo/theme/1.0.0/file";
const MANIFEST = {
  publisher: "demo",
  name: "theme",
  version: "1.0.0",
  license: "MIT",
  contributes: {
    themes: [
      { label: "Demo Dark", uiTheme: "vs-dark", path: "./themes/demo-dark.json" },
      { label: "Demo Light", uiTheme: "vs", path: "./themes/demo-light.json" },
    ],
  },
};

async function buildVsix(lightBackground: string) {
  const zip = new JSZip();
  zip.file("extension/package.json", JSON.stringify(MANIFEST));
  zip.file(
    "extension/themes/demo-dark.json",
    JSON.stringify({ colors: { "editor.background": "#111111", "editor.foreground": "#eeeeee", focusBorder: "#8b5cf6" } }),
  );
  zip.file(
    "extension/themes/demo-light.json",
    JSON.stringify({ colors: { "editor.background": lightBackground, "editor.foreground": "#222222", focusBorder: "#8b5cf6" } }),
  );
  const bytes = await zip.generateAsync({ type: "arraybuffer" });
  const checksum = [...sha256(new Uint8Array(bytes))].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  return { bytes, checksum };
}

function fakeOpenVsx(pkg: { bytes: ArrayBuffer; checksum: string }) {
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.includes("/-/search?")) {
      return new Response(JSON.stringify({ extensions: [{ namespace: "demo", name: "theme" }] }), { status: 200 });
    }
    if (url === "https://open-vsx.org/api/demo/theme") {
      return new Response(
        JSON.stringify({
          namespace: "demo",
          name: "theme",
          displayName: "Demo Theme",
          description: "A nice theme",
          version: "1.0.0",
          downloadCount: 123456,
          license: "MIT",
          files: {
            manifest: ROOT + "/package.json",
            sha256: ROOT + "/demo.theme-1.0.0.sha256",
            download: ROOT + "/demo.theme-1.0.0.vsix",
          },
        }),
        { status: 200 },
      );
    }
    if (url === ROOT + "/package.json") return new Response(JSON.stringify(MANIFEST), { status: 200 });
    if (url === ROOT + "/demo.theme-1.0.0.sha256") return new Response(pkg.checksum + "  demo.vsix", { status: 200 });
    if (url === ROOT + "/demo.theme-1.0.0.vsix") {
      if (init?.method === "HEAD") {
        return new Response(null, { status: 200, headers: { "content-length": String(pkg.bytes.byteLength) } });
      }
      return new Response(pkg.bytes, { status: 200, headers: { "Content-Length": String(pkg.bytes.byteLength) } });
    }
    return new Response(null, { status: 404 });
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

function installMatchMedia(dark: boolean) {
  const mql = {
    matches: dark,
    media: "(prefers-color-scheme: dark)",
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => true,
  } as unknown as MediaQueryList;
  Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: vi.fn(() => mql) });
}

function resetStores() {
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
}

let cleanup: (() => void) | null = null;
let disposeClientSettings: Disposable | null = null;

beforeEach(() => {
  localStorage.clear();
  setWebLocaleForTest(null);
  document.documentElement.lang = "en";
  resetStores();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  setGoat2Location({ pathname: SETTINGS_APPEARANCE_PATH, hash: "", search: {}, state: {} });
  vi.spyOn(GhosttyTerminalSurface, "create").mockImplementation(() => new Promise<GhosttyTerminalSurface>(() => {}));
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  disposeClientSettings?.[Symbol.dispose]();
  disposeClientSettings = null;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  localStorage.clear();
  resetStores();
  document.documentElement.removeAttribute("style");
  document.body.innerHTML = "";
});

async function renderScreen() {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(V1I18n, null, createElement(AppearanceSettingsScreen)));
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

async function until<T>(read: () => T | null | undefined, what: string): Promise<T> {
  for (let i = 0; i < 200; i += 1) {
    const value = read();
    if (value) return value;
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
  }
  throw new Error("timed out waiting for " + what);
}

function channels(color: string) {
  const rgba = parseColorToRgba(color)!;
  return { r: Math.round(rgba.r * 255), g: Math.round(rgba.g * 255), b: Math.round(rgba.b * 255) };
}

const painted = (property: string) => document.documentElement.style.getPropertyValue(property).trim();
const byLabel = (label: string) => document.body.querySelector<HTMLElement>('[aria-label="' + label + '"]');
const customCards = (container: HTMLElement) =>
  [...container.querySelectorAll<HTMLElement>("[data-custom-palette-card]")].map((card) => card.textContent ?? "");

async function searchDemo(container: HTMLElement) {
  const toggle = container.querySelector<HTMLButtonElement>("[data-theme-search-toggle]");
  expect(toggle, "Settings › Appearance offers Open VSX search").not.toBeNull();
  if (toggle?.getAttribute("aria-expanded") !== "true") {
    await act(async () => {
      toggle!.click();
    });
  }
  const box = await until(() => byLabel("Search Open VSX themes") as HTMLInputElement | null, "search box");
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    setter?.call(box, "demo");
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

describe("Settings › Appearance › Open VSX themes", () => {
  it("finds an open-source theme, installs it as one Light/Dark palette, updates it in place and keeps it after a restart", async () => {
    installMatchMedia(false);
    fakeOpenVsx(await buildVsix("#fafafa"));
    const container = await renderScreen();
    await searchDemo(container);

    const install = await until(() => byLabel("Install Demo Theme"), "the Demo Theme result");
    expect(document.body.textContent).toContain("A nice theme");
    await act(async () => {
      install.click();
    });
    await until(() => (customCards(container).length > 0 ? true : null), "the installed palette");

    expect(customCards(container)).toEqual([expect.stringContaining("Demo")]);
    const active = container.querySelector('[data-custom-palette-card] [role="radio"]');
    expect(active?.getAttribute("aria-checked")).toBe("true");
    expect(channels(painted("--background"))).toEqual({ r: 0xfa, g: 0xfa, b: 0xfa });
    await act(async () => {
      setTheme("dark");
    });
    expect(channels(painted("--background"))).toEqual({ r: 0x11, g: 0x11, b: 0x11 });

    // A newer version of the same extension replaces its palette after the person confirms.
    fakeOpenVsx(await buildVsix("#f0f0f0"));
    const update = await until(() => byLabel("Update Demo Theme"), "the Update action");
    await act(async () => {
      update.click();
    });
    const confirm = await until(
      () => [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "Update theme"),
      "the update confirmation",
    );
    await act(async () => {
      confirm.click();
    });
    await act(async () => {
      setTheme("light");
    });
    await until(() => (channels(painted("--background")).r === 0xf0 ? true : null), "the updated palette");
    expect(customCards(container)).toHaveLength(1);

    // Restart: the saved palette comes back before Settings is opened.
    cleanup?.();
    cleanup = null;
    document.documentElement.removeAttribute("style");
    resetStores();
    initializeAppearance();
    expect(channels(painted("--background"))).toEqual({ r: 0xf0, g: 0xf0, b: 0xf0 });
  });
});


describe("Settings › Appearance › Open VSX dark-only theme", () => {
  it("switches a light window to Dark when the installed theme only has a dark variant", async () => {
    installMatchMedia(false);
    const zip = new JSZip();
    zip.file(
      "extension/package.json",
      JSON.stringify({ ...MANIFEST, contributes: { themes: [{ label: "Demo Dark", uiTheme: "vs-dark", path: "./themes/demo-dark.json" }] } }),
    );
    zip.file(
      "extension/themes/demo-dark.json",
      JSON.stringify({ colors: { "editor.background": "#111111", "editor.foreground": "#eeeeee", focusBorder: "#8b5cf6" } }),
    );
    const bytes = await zip.generateAsync({ type: "arraybuffer" });
    const checksum = [...sha256(new Uint8Array(bytes))].map((byte) => byte.toString(16).padStart(2, "0")).join("");
    fakeOpenVsx({ bytes, checksum });
    const container = await renderScreen();
    await searchDemo(container);
    const install = await until(() => byLabel("Install Demo Theme"), "the Demo Theme result");
    await act(async () => {
      install.click();
    });
    await until(() => (customCards(container).length > 0 ? true : null), "the installed palette");

    expect(document.documentElement.classList.contains("dark")).toBe(true);
    expect(channels(painted("--background"))).toEqual({ r: 0x11, g: 0x11, b: 0x11 });
  });
});

