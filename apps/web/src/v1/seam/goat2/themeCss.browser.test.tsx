// Theme CSS from the host reaches the screen (GOAT 1 apps/web/src/themeCss.ts and hooks/useTheme.ts:384-428 @916b5ccc1b2).
// An agent's appearance.theme_set environment theme and a host-stored custom theme carry CSS; it is applied through
// GOAT 1's strict client sanitizer (colors on the listed data-slot selectors, scoped under [data-goat-theme-root]),
// a refused stylesheet shows GOAT 1's notice while the palette colors still apply, and saving keeps the CSS.
import "../../../app.css";
import "../../index.css";
import "../v1-entry.css";
import type { ClientAppearanceSettings, EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { memoryStorage } from "../../../host/outbox.ts";
import { __resetAppearancePrefsForTests, connectAppearanceHost, initializeAppearance } from "../hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests } from "../hooks/useTheme.ts";
import { addImportedCustomTheme, getAppearancePaletteState } from "./appearanceHostSync.ts";
import { __resetThemePaletteForTests } from "./appearanceThemeImport.ts";
import { V1AppRootOverlay } from "./V1AppRootOverlay.tsx";

const SIDEBAR_CSS = '[data-slot="sidebar"]{color:rgb(1, 2, 3)}';
const COBALT: EnvironmentThemeRecord = {
  id: "env-cobalt",
  label: "Cobalt Lab",
  appearance: "dark",
  colors: { canvas: "#0d1321", text: "#f0f4f8", accent: "#3b82f6" },
  updatedAt: "2026-12-01T00:00:00Z",
};
const BASE: ClientAppearanceSettings = { themeMode: "dark", themeId: "ocean", customThemes: [] };
const INVALID_NOTICE = "This theme's CSS is not supported, so only its colors are applied.";
const RESOURCE_NOTICE = "Theme CSS cannot load images, so only this theme's colors are applied.";

const open: Array<{ stop: () => void; client: HostClient }> = [];
const mounted: Array<{ root: Root; container: HTMLElement }> = [];

function sidebar(): HTMLElement {
  const element = document.createElement("div");
  element.setAttribute("data-slot", "sidebar");
  element.textContent = "Sidebar";
  document.body.append(element);
  return element;
}

async function connected(initial: ClientAppearanceSettings) {
  const fake = new FakeHost(demoWorld(), { connect: "open" });
  fake.setAppearance(initial);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const stop = connectAppearanceHost(client);
  open.push({ stop, client });
  await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"));
  return fake;
}

async function renderOverlay(): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  mounted.push({ root, container });
  await act(async () => root.render(<V1AppRootOverlay />));
  return container;
}

function notice(): string | null {
  return document.querySelector<HTMLElement>("[data-theme-css-rejection]")?.textContent ?? null;
}

function updateFrames(fake: FakeHost) {
  return fake.received.filter((frame) => (frame as { type?: string }).type === "update_appearance") as Array<{
    readonly customThemes?: ReadonlyArray<EnvironmentThemeRecord>;
  }>;
}

beforeEach(() => {
  localStorage.clear();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
  initializeAppearance();
});

afterEach(async () => {
  for (const { root, container } of mounted.splice(0)) {
    await act(async () => root.unmount());
    container.remove();
  }
  for (const { stop, client } of open.splice(0)) {
    stop();
    client.close();
  }
  document.querySelectorAll('[data-slot="sidebar"]').forEach((element) => element.remove());
  localStorage.clear();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
});

describe("theme CSS from the host", () => {
  it("applies an environment theme's CSS on its data-slot selector and removes it when another palette is chosen", async () => {
    const target = sidebar();
    const fake = await connected({ ...BASE, themeId: "env-cobalt", environmentTheme: { ...COBALT, css: SIDEBAR_CSS } });

    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("env-cobalt");
    await vi.waitFor(() => expect(getComputedStyle(target).color).toBe("rgb(1, 2, 3)"));
    expect(document.documentElement.hasAttribute("data-goat-theme-root")).toBe(true);

    fake.pushAppearance({ ...BASE, environmentTheme: { ...COBALT, css: SIDEBAR_CSS } });
    await vi.waitFor(() => expect(document.documentElement.getAttribute("data-theme-palette")).toBe("ocean"));
    await vi.waitFor(() => expect(getComputedStyle(target).color).not.toBe("rgb(1, 2, 3)"));
  });

  it("applies a host-stored custom theme's CSS and keeps it when this window saves its theme list", async () => {
    const target = sidebar();
    const custom: EnvironmentThemeRecord = { ...COBALT, id: "custom-cobalt", css: SIDEBAR_CSS };
    const fake = await connected({ ...BASE, themeId: "custom-cobalt", customThemes: [custom] });
    await vi.waitFor(() => expect(getComputedStyle(target).color).toBe("rgb(1, 2, 3)"));

    addImportedCustomTheme({
      id: "custom-sand",
      label: "Sand",
      appearance: "dark",
      colors: { canvas: "#101010", text: "#f5f5f5" },
      source: "native-json",
    });
    await vi.waitFor(() => expect(updateFrames(fake).length).toBeGreaterThan(0));
    const saved = updateFrames(fake).at(-1)?.customThemes ?? [];
    expect(saved.map((theme) => [theme.id, theme.css])).toEqual([
      ["custom-cobalt", SIDEBAR_CSS],
      ["custom-sand", undefined],
    ]);
    await vi.waitFor(() => expect(getComputedStyle(target).color).not.toBe("rgb(1, 2, 3)"));
  });

  it("refuses CSS outside the supported selectors and properties: the palette still applies, the notice says why", async () => {
    const target = sidebar();
    await renderOverlay();
    const css = '.panel{color:rgb(9, 9, 9)} [data-slot="sidebar"]{color:rgb(1, 2, 3)}';
    const fake = await connected({ ...BASE, themeId: "env-cobalt", environmentTheme: { ...COBALT, css } });

    await vi.waitFor(() => expect(notice()).toBe(INVALID_NOTICE));
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("env-cobalt");
    expect(getComputedStyle(target).color).toBe("rgb(240, 244, 248)");

    fake.pushAppearance(BASE);
    await vi.waitFor(() => expect(notice()).toBeNull());
  });

  it("names images as the reason when the CSS loads a resource", async () => {
    sidebar();
    await renderOverlay();
    const css = "[data-slot=\"sidebar\"]{background-color:url('/api/assets/bg.png')}";
    await connected({ ...BASE, themeId: "env-cobalt", environmentTheme: { ...COBALT, css } });

    await vi.waitFor(() => expect(notice()).toBe(RESOURCE_NOTICE));
  });

  it("never shows a theme's CSS under a built-in palette id, as the built-in colors win", async () => {
    const target = sidebar();
    await connected({ ...BASE, themeId: "ocean", environmentTheme: { ...COBALT, id: "ocean", css: SIDEBAR_CSS } });

    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("ocean");
    // A wrongly requested stylesheet would land once the lazy sanitizer import resolves: await it, then drain microtasks.
    await import("../../../../../../packages/v1/shared/src/themeCssSanitizer.ts");
    for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();
    expect(getComputedStyle(target).color).not.toBe("rgb(1, 2, 3)");
  });
});

