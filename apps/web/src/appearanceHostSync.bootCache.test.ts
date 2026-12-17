// @vitest-environment jsdom
// A cold boot paints the kept host environment theme on frame 0, before the host answers (owner report 2026-12-12:
// Desktop and Web showed the default dark look for 1-2 s, then switched once the WebSocket delivered the theme).
import type { ClientAppearanceSettings, EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "./host/client.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { memoryStorage } from "./host/outbox.ts";
import {
  __resetAppearancePrefsForTests,
  connectAppearanceHost,
  initializeAppearance,
} from "./hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests } from "./hooks/useTheme.ts";
import {
  getAppearancePaletteState,
  reloadAppearancePaletteFromStorage,
  setActiveThemePalette,
} from "./appearanceHostSync.ts";
import { ENVIRONMENT_THEME_STORAGE_KEY, THEME_BOOT_CSS_PROPERTIES } from "./appearanceBootCache.ts";
import { APPLIED_CSS_PROPERTIES, __resetThemePaletteForTests } from "./appearanceThemeImport.ts";

const KEPT: EnvironmentThemeRecord = {
  id: "env-slate",
  label: "Slate Lab",
  appearance: "dark",
  colors: { canvas: "#202631", text: "#f0f4f8", accent: "#3b82f6", sidebar: "#1a1f29" },
  updatedAt: "2026-12-12T00:00:00Z",
};

const WITH_THEME: ClientAppearanceSettings = {
  themeMode: "dark",
  themeId: "env-slate",
  customThemes: [],
  environmentTheme: KEPT,
};

function installMatchMedia(): void {
  const mql = {
    matches: false,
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

async function settle(): Promise<void> {
  for (let turn = 0; turn < 200; turn += 1) await Promise.resolve();
}

const open: Array<{ stop: () => void; client: HostClient }> = [];

async function connected(initial: ClientAppearanceSettings) {
  const fake = new FakeHost(demoWorld(), { connect: "open" });
  fake.setAppearance(initial);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const stop = connectAppearanceHost(client);
  open.push({ stop, client });
  await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"));
  return fake;
}

function closeHosts(): void {
  for (const { stop, client } of open.splice(0)) {
    stop();
    client.close();
  }
}

function resetModules(): void {
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
  document.documentElement.removeAttribute("style");
}

/** A fresh page load: module state and the painted DOM are gone, localStorage is what the last session left. */
function coldBoot(): void {
  closeHosts();
  resetModules();
  initializeAppearance();
}

const root = () => document.documentElement;
const themeColorMeta = () => document.head.querySelector('meta[name="theme-color"]');

beforeEach(() => {
  localStorage.clear();
  installMatchMedia();
  resetModules();
  initializeAppearance();
});

afterEach(() => {
  closeHosts();
  vi.restoreAllMocks();
  localStorage.clear();
  resetModules();
});

describe("appearance boot cache", () => {
  it("paints the kept environment theme on the first frame of a cold boot, before any host answers", async () => {
    await connected(WITH_THEME);
    expect(root().getAttribute("data-theme-palette")).toBe("env-slate");

    coldBoot();

    const state = getAppearancePaletteState();
    expect(state.hostSyncStatus).toBe("local");
    expect(state.environmentTheme?.id).toBe("env-slate");
    expect(state.environmentTheme?.colors["canvas"]).toBe("#202631");
    expect(root().getAttribute("data-theme-palette")).toBe("env-slate");
    expect(root().style.getPropertyValue("--goat2-canvas")).toBe("#202631");
    expect(root().style.getPropertyValue("--goat2-bg")).toBe("#1a1f29");
  });

  it("keeps the environment theme while the connection is down and clears it when the host reports none", async () => {
    const fake = await connected(WITH_THEME);
    fake.drop();
    await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("local"));
    expect(getAppearancePaletteState().environmentTheme?.id).toBe("env-slate");
    expect(root().getAttribute("data-theme-palette")).toBe("env-slate");

    // The host is back and its appearance no longer carries an environment theme (reset to Default).
    fake.setAppearance({ themeMode: "dark", customThemes: [] });
    fake.reconnect();
    await vi.waitFor(() => expect(getAppearancePaletteState().environmentTheme).toBeNull());
    await settle();
    expect(root().hasAttribute("data-theme-palette")).toBe(false);

    coldBoot();
    expect(getAppearancePaletteState().environmentTheme).toBeNull();
    expect(root().hasAttribute("data-theme-palette")).toBe(false);
    expect(root().style.getPropertyValue("--goat2-canvas")).toBe("");
  });

  it("clears the kept environment theme when a live push drops it", async () => {
    const fake = await connected(WITH_THEME);
    fake.pushAppearance({ themeMode: "dark", themeId: "ocean", customThemes: [] });
    await settle();
    expect(getAppearancePaletteState().environmentTheme).toBeNull();

    coldBoot();
    expect(getAppearancePaletteState().environmentTheme).toBeNull();
    expect(getAppearancePaletteState().activePaletteId).toBe("ocean");
  });

  it("reports the painted background as the page theme colour, the default look's included", async () => {
    const fake = await connected(WITH_THEME);
    expect(themeColorMeta()?.getAttribute("content")).toBe("#1a1f29");
    fake.pushAppearance({ themeMode: "dark", customThemes: [] });
    await settle();
    expect(themeColorMeta()?.getAttribute("content")).toBe("#0b0b0d");
    fake.pushAppearance({ themeMode: "light", customThemes: [] });
    await settle();
    expect(themeColorMeta()?.getAttribute("content")).toBe("#f1f2f4");
  });

  it("reports an oklch palette background as #rrggbb, and leaves the theme colour alone in safe mode", async () => {
    const oklchEnv: EnvironmentThemeRecord = {
      id: "env-oklch",
      label: "OKLCH Lab",
      appearance: "dark",
      colors: {
        canvas: "oklch(0.242641 0.024125 250.573)",
        chrome: "oklch(0.205 0.02 250.573)",
        sidebar: "oklch(0.22 0.02 250.573)",
        text: "oklch(0.96 0.004 250)",
        accent: "oklch(0.76 0.11 241.5)",
      },
      updatedAt: "2026-12-17T00:00:00Z",
    };
    await connected({ themeMode: "dark", themeId: "env-oklch", customThemes: [], environmentTheme: oklchEnv });
    expect(root().style.getPropertyValue("--goat2-bg")).toMatch(/^oklch\(/);
    expect(themeColorMeta()?.getAttribute("content")).toMatch(/^#[0-9a-f]{6}$/);
    const reported = themeColorMeta()?.getAttribute("content");

    // Safe mode paints the default look; removing the theme colour would make Desktop forget its kept window colour.
    root().setAttribute("data-safe-appearance", "requested");
    setActiveThemePalette("grove");
    expect(root().hasAttribute("data-theme-palette")).toBe(false);
    expect(themeColorMeta()?.getAttribute("content")).toBe(reported);
    root().removeAttribute("data-safe-appearance");
  });

  it("reads the environment theme another window stored along with the palette that points at it", async () => {
    await connected(WITH_THEME);
    closeHosts();
    const other = { id: "env-dune", label: "Dune", appearance: "dark", colors: { canvas: "#2b2118", text: "#f5ecd9" }, source: "host-environment" };
    // Another window applied a host frame: environment theme first, then the palette.
    localStorage.setItem(ENVIRONMENT_THEME_STORAGE_KEY, JSON.stringify(other));
    localStorage.setItem("goat2:theme-palette", "env-dune");
    reloadAppearancePaletteFromStorage();

    expect(getAppearancePaletteState().environmentTheme?.id).toBe("env-dune");
    expect(root().getAttribute("data-theme-palette")).toBe("env-dune");
    const boot = JSON.parse(localStorage.getItem("goat2:theme-boot") ?? "null") as { palette?: string; dark?: Record<string, string> };
    expect(boot.palette).toBe("env-dune");
    expect(boot.dark?.["--goat2-canvas"]).toBe("#2b2118");
  });

  it("drops a kept environment theme when the first read finds a pristine host", async () => {
    // The last session kept an environment theme; this host has since been reset to a fresh appearance.
    await connected(WITH_THEME);
    closeHosts();
    resetModules();
    initializeAppearance();
    expect(getAppearancePaletteState().environmentTheme?.id).toBe("env-slate");

    await connected({ themeMode: "system", customThemes: [] });
    expect(getAppearancePaletteState().environmentTheme).toBeNull();
    expect(localStorage.getItem(ENVIRONMENT_THEME_STORAGE_KEY)).toBeNull();
  });

  it("reads a malformed or unsafe stored environment theme as none", () => {
    localStorage.setItem("goat2:theme-palette", "env-slate");
    for (const raw of [
      "{not json",
      JSON.stringify([KEPT]),
      JSON.stringify({ ...KEPT, colors: { canvas: "url(https://example.invalid/x)", text: "#ffffff" } }),
      JSON.stringify({ ...KEPT, colors: { canvas: "#202631" } }),
    ]) {
      localStorage.setItem(ENVIRONMENT_THEME_STORAGE_KEY, raw);
      coldBoot();
      expect(getAppearancePaletteState().environmentTheme, raw).toBeNull();
      expect(root().hasAttribute("data-theme-palette"), raw).toBe(false);
    }
  });

  it("keeps theme-boot.js painting only properties the applier clears", () => {
    const boot = readFileSync(path.join(import.meta.dirname, "../public/theme-boot.js"), "utf8");
    const list = /for \(const prop of \[([^\]]*)\]\)/.exec(boot)?.[1] ?? "";
    const listed = [...list.matchAll(/"(--[a-z0-9-]+)"/g)].map((match) => match[1]);
    expect(listed).toEqual([...THEME_BOOT_CSS_PROPERTIES]);
    for (const prop of THEME_BOOT_CSS_PROPERTIES) expect(APPLIED_CSS_PROPERTIES).toContain(prop);
  });
});

