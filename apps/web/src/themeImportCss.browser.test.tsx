// Theme CSS inside an imported theme file reaches the screen (GOAT 1 ThemeImportDialog.tsx:44-47 and 286-296
// @916b5ccc1b2): Settings > Appearance keeps the CSS of an uploaded GOAT 1 or GOAT 2 theme file, checks it with the same
// strict [data-goat-theme-root] data-slot sanitizer that shows it, and refuses the file with a localized reason when that
// sanitizer refuses its CSS. Imported themes never take a built-in palette id, so a built-in palette never shows file CSS.
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import type { ClientAppearanceSettings, EnvironmentThemeRecord } from "@goat2/contracts-rs";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "./host/client.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { memoryStorage } from "./host/outbox.ts";
import { loadWebLocale, resetWebCatalogsForTest, setWebLocaleForTest } from "./i18n/index.ts";
import { SETTINGS_APPEARANCE_PATH } from "./settings/SettingsMode.tsx";
import { GhosttyTerminalSurface } from "./terminal/ghostty/surface";
import { __setClientSettingsForTests } from "./hooks/useSettings.ts";
import { __resetAppearancePrefsForTests, connectAppearanceHost, initializeAppearance } from "./hooks/useAppearancePrefs.ts";
import { __resetThemeStoreForTests } from "./hooks/useTheme.ts";
import { setGoat2Location } from "./npm-shims/tanstack-react-router.tsx";
import { AppearanceSettingsScreen } from "./AppearanceSettingsScreen.tsx";
import { getAppearancePaletteState, removeImportedCustomTheme, setActiveThemePalette } from "./appearanceHostSync.ts";
import { __resetThemePaletteForTests } from "./appearanceThemeImport.ts";
import { V1I18n } from "./i18n.tsx";

const SIDEBAR_CSS = '[data-slot="sidebar"]{color:rgb(1, 2, 3)}';
const PAINTED = "rgb(1, 2, 3)";
const BASE: ClientAppearanceSettings = { themeMode: "dark", themeId: "goat-chat", customThemes: [] };
const WAIT = { timeout: 10_000 };

const open: Array<{ stop: () => void; client: HostClient }> = [];
const mounted: Array<{ root: Root; container: HTMLElement }> = [];
let disposeClientSettings: Disposable | null = null;

function goat1File(css: string): string {
  return JSON.stringify({
    version: 1,
    name: "Harbor Night",
    appearance: "dark",
    colors: { canvas: "#0d1321", text: "#f0f4f8" },
    css,
  });
}

function sidebar(): HTMLElement {
  const element = document.createElement("div");
  element.setAttribute("data-slot", "sidebar");
  element.textContent = "Sidebar";
  document.body.append(element);
  return element;
}

async function connected(): Promise<FakeHost> {
  const fake = new FakeHost(demoWorld(), { connect: "open" });
  fake.setAppearance(BASE);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const stop = connectAppearanceHost(client);
  open.push({ stop, client });
  await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"), WAIT);
  return fake;
}

async function renderScreen(): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  mounted.push({ root, container });
  await act(async () => root.render(createElement(V1I18n, null, createElement(AppearanceSettingsScreen))));
  return container;
}

async function upload(container: HTMLElement, name: string, body: string): Promise<void> {
  await uploadFiles(container, [{ name, body }]);
}

async function uploadFiles(container: HTMLElement, files: ReadonlyArray<{ name: string; body: string }>): Promise<void> {
  const toggle = container.querySelector<HTMLButtonElement>("[data-theme-import-toggle]")!;
  if (toggle.getAttribute("aria-expanded") !== "true") await act(async () => toggle.click());
  const input = container.querySelector<HTMLInputElement>("[data-theme-import-file]")!;
  Object.defineProperty(input, "files", {
    configurable: true,
    value: files.map((file) => new File([file.body], file.name, { type: "application/json" })),
  });
  await act(async () => {
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

function importError(container: HTMLElement): string | null {
  return container.querySelector("[data-theme-import-error]")?.textContent ?? null;
}

function themeIds(): ReadonlyArray<string> {
  return getAppearancePaletteState().customThemes.map((theme) => theme.id);
}

// A theme with CSS joins the list while the host checks it. Under load that can take longer than vi.waitFor's 1 s default,
// so callers wait WAIT; an import the window refused (offline, invalid) fails here with its error instead of an empty list.
// The theme joins the list before the host is asked, so this fails on the host's frames when the import never got that
// far (file read or CSS check) and on the list when the window dropped the theme after asking.
function expectProvisionalTheme(fake: FakeHost, container: HTMLElement, id: string): void {
  expect(importError(container)).toBeNull();
  const asked = fake.received.some(
    (frame) =>
      (frame as { type?: string }).type === "update_appearance" &&
      ((frame as { customThemes?: ReadonlyArray<EnvironmentThemeRecord> }).customThemes ?? []).some((theme) => theme.id === id),
  );
  expect(asked, "the host was asked to save " + id).toBe(true);
  expect(themeIds()).toEqual([id]);
}

function savedThemes(fake: FakeHost): ReadonlyArray<EnvironmentThemeRecord> | undefined {
  const frames = fake.received.filter((frame) => (frame as { type?: string }).type === "update_appearance") as Array<{
    readonly customThemes?: ReadonlyArray<EnvironmentThemeRecord>;
  }>;
  return frames.at(-1)?.customThemes;
}

beforeEach(() => {
  localStorage.clear();
  resetWebCatalogsForTest();
  setWebLocaleForTest(null);
  document.documentElement.lang = "en";
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
  disposeClientSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  setGoat2Location({ pathname: SETTINGS_APPEARANCE_PATH, hash: "", search: {}, state: {} });
  vi.spyOn(GhosttyTerminalSurface, "create").mockImplementation(() => new Promise<GhosttyTerminalSurface>(() => {}));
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
  disposeClientSettings?.[Symbol.dispose]();
  disposeClientSettings = null;
  vi.restoreAllMocks();
  document.querySelectorAll('[data-slot="sidebar"]').forEach((element) => element.remove());
  setWebLocaleForTest(null);
  localStorage.clear();
  __resetThemeStoreForTests();
  __resetAppearancePrefsForTests();
  __resetThemePaletteForTests();
});

describe("Settings › Appearance › theme file CSS", () => {
  it("keeps an imported GOAT 1 theme file's CSS: it paints its data-slot selector and is saved to the host", async () => {
    const target = sidebar();
    const fake = await connected();
    const container = await renderScreen();
    await upload(container, "harbor-night.json", goat1File(SIDEBAR_CSS));

    await vi.waitFor(() => expect(getComputedStyle(target).color).toBe(PAINTED), WAIT);
    expect(importError(container)).toBeNull();
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("custom-harbor-night");
    expect(document.documentElement.hasAttribute("data-goat-theme-root")).toBe(true);
    await vi.waitFor(
      () => expect(savedThemes(fake)?.map((theme) => [theme.id, theme.css])).toEqual([["custom-harbor-night", SIDEBAR_CSS]]),
      WAIT,
    );
  });

  it("refuses a file whose CSS the strict sanitizer refuses, says why in the window's language and saves nothing", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    const target = sidebar();
    const fake = await connected();
    const container = await renderScreen();
    await upload(container, "panel.json", goat1File('.panel{color:rgb(9, 9, 9)} [data-slot="sidebar"]{color:rgb(1, 2, 3)}'));

    await vi.waitFor(
      () => expect(importError(container)).toBe("이 테마의 CSS는 지원하지 않아서 가져오지 않았어요. 테마 CSS는 지원되는 화면 요소의 색상만 바꿀 수 있어요."),
      WAIT,
    );
    expect(getAppearancePaletteState().customThemes).toEqual([]);
    expect(savedThemes(fake)).toBeUndefined();
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("goat-chat");
    expect(getComputedStyle(target).color).not.toBe(PAINTED);
  });

  it("names images as the reason when the file's CSS loads a resource", async () => {
    await connected();
    const container = await renderScreen();
    await upload(container, "images.json", goat1File("[data-slot=\"sidebar\"]{background-color:url('/api/assets/bg.png')}"));

    await vi.waitFor(
      () => expect(importError(container)).toBe("Theme CSS cannot load images, so the theme was not imported."),
      WAIT,
    );
    expect(getAppearancePaletteState().customThemes).toEqual([]);
  });

  it("imports a file named after a built-in palette under its own id, and the built-in palette shows no file CSS", async () => {
    const target = sidebar();
    await connected();
    const container = await renderScreen();
    const body = JSON.stringify({ id: "ocean", name: "Ocean", colors: { canvas: "#101820", text: "#f5f5f5" }, css: SIDEBAR_CSS });
    await upload(container, "ocean.json", body);

    await vi.waitFor(() => expect(getComputedStyle(target).color).toBe(PAINTED), WAIT);
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("custom-ocean");

    await act(async () => {
      setActiveThemePalette("ocean");
    });
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("ocean");
    await vi.waitFor(() => expect(getComputedStyle(target).color).not.toBe(PAINTED), WAIT);
  });

  it("keeps nothing when the host refuses the theme's CSS (its sanitizer also checks contrast) and says so", async () => {
    const target = sidebar();
    const fake = await connected();
    fake.refuseAppearanceUpdates("customThemes[0]: css: NEEDS_CONTRAST_LOW");
    const container = await renderScreen();
    await upload(container, "harbor-night.json", goat1File(SIDEBAR_CSS));

    await vi.waitFor(
      () => expect(importError(container)).toBe("The GOAT host did not accept this theme's CSS, so the theme was not imported."),
      WAIT,
    );
    expect(getAppearancePaletteState().customThemes).toEqual([]);
    expect(localStorage.getItem("goat2:custom-themes")).toBeNull();
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("goat-chat");
    expect(getComputedStyle(target).color).not.toBe(PAINTED);
  });

  it("asks for a host connection before importing a theme with CSS, which only the host can fully check", async () => {
    const container = await renderScreen();
    await upload(container, "harbor-night.json", goat1File(SIDEBAR_CSS));

    await vi.waitFor(
      () => expect(importError(container)).toBe("Connect to a GOAT host to import a theme with CSS."),
      WAIT,
    );
    expect(getAppearancePaletteState().customThemes).toEqual([]);
  });

  it("keeps a change made while the host checks a theme's CSS: both themes end up saved and the newer one selected", async () => {
    const fake = await connected();
    let answer: () => void = () => {};
    fake.holdAppearanceUpdates(new Promise<void>((resolve) => (answer = resolve)));
    const container = await renderScreen();
    await upload(container, "harbor-night.json", goat1File(SIDEBAR_CSS));
    await vi.waitFor(() => expectProvisionalTheme(fake, container, "custom-harbor-night"), WAIT);

    const plain = JSON.stringify({ name: "Sand Dune", colors: { canvas: "#101010", text: "#f5f5f5" } });
    await upload(container, "sand-dune.json", plain);
    fake.holdAppearanceUpdates(null);
    await act(async () => answer());

    const both = ["custom-harbor-night", "custom-sand-dune"];
    await vi.waitFor(() => expect(fake.getAppearance().customThemes?.map((theme) => theme.id)).toEqual(both), WAIT);
    await vi.waitFor(() => expect(getAppearancePaletteState().customThemes.map((theme) => theme.id)).toEqual(both), WAIT);
    expect(getAppearancePaletteState().activePaletteId).toBe("custom-sand-dune");
    expect(fake.getAppearance().themeId).toBe("custom-sand-dune");
  });

  it("keeps a palette chosen while the host checks a theme's CSS", async () => {
    const fake = await connected();
    let answer: () => void = () => {};
    fake.holdAppearanceUpdates(new Promise<void>((resolve) => (answer = resolve)));
    const container = await renderScreen();
    await upload(container, "harbor-night.json", goat1File(SIDEBAR_CSS));
    await vi.waitFor(() => expectProvisionalTheme(fake, container, "custom-harbor-night"), WAIT);
    await act(async () => {
      setActiveThemePalette("ocean");
    });
    fake.holdAppearanceUpdates(null);
    await act(async () => answer());
    await vi.waitFor(() => expect(fake.getAppearance().customThemes?.map((theme) => theme.id)).toEqual(["custom-harbor-night"]), WAIT);
    await vi.waitFor(() => expect(fake.getAppearance().themeId).toBe("ocean"), WAIT);
    expect(getAppearancePaletteState().activePaletteId).toBe("ocean");
    expect(importError(container)).toBeNull();
  });

  it("keeps a theme whose CSS the host is checking when the window reads the host again meanwhile", async () => {
    const fake = await connected();
    let answer: () => void = () => {};
    fake.holdAppearanceUpdates(new Promise<void>((resolve) => (answer = resolve)));
    const container = await renderScreen();
    await upload(container, "harbor-night.json", goat1File(SIDEBAR_CSS));
    await vi.waitFor(() => expectProvisionalTheme(fake, container, "custom-harbor-night"), WAIT);

    // The host stops and starts advertising appearance sync while it checks the CSS, so the window reads the host again.
    // That answer predates the unanswered save and must not take the theme out of the list.
    const reads = () => fake.received.filter((frame) => (frame as { type?: string }).type === "read_appearance").length;
    const readsBefore = reads();
    fake.setAppearanceSyncSupported(false);
    await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("unsupported"), WAIT);
    fake.setAppearanceSyncSupported(true);
    await vi.waitFor(() => expect(reads()).toBe(readsBefore + 1), WAIT);
    await vi.waitFor(() => expect(getAppearancePaletteState().hostSyncStatus).toBe("synced"), WAIT);
    expect(themeIds()).toEqual(["custom-harbor-night"]);

    fake.holdAppearanceUpdates(null);
    await act(async () => answer());
    await vi.waitFor(() => expect(fake.getAppearance().customThemes?.map((theme) => theme.id)).toEqual(["custom-harbor-night"]), WAIT);
    await vi.waitFor(() => expect(getAppearancePaletteState().activePaletteId).toBe("custom-harbor-night"), WAIT);
    expect(themeIds()).toEqual(["custom-harbor-night"]);
    expect(fake.getAppearance().themeId).toBe("custom-harbor-night");
    expect(importError(container)).toBeNull();
  });

  it("never brings back a theme removed while the host checks its CSS", async () => {
    const fake = await connected();
    let answer: () => void = () => {};
    fake.holdAppearanceUpdates(new Promise<void>((resolve) => (answer = resolve)));
    const container = await renderScreen();
    const sand = JSON.stringify({ version: 1, name: "Sand Dune", appearance: "dark", colors: { canvas: "#101010", text: "#f5f5f5" }, css: SIDEBAR_CSS });
    await upload(container, "sand-dune.json", sand);
    await vi.waitFor(() => expectProvisionalTheme(fake, container, "custom-sand-dune"), WAIT);
    await act(async () => {
      removeImportedCustomTheme("custom-sand-dune");
    });
    fake.holdAppearanceUpdates(null);
    await act(async () => answer());
    await vi.waitFor(() => expect(fake.received.filter((frame) => frame.type === "update_appearance").length).toBe(2), WAIT);
    await vi.waitFor(() => expect(fake.getAppearance().customThemes).toEqual([]), WAIT);
    expect(getAppearancePaletteState().customThemes).toEqual([]);
    expect(getAppearancePaletteState().activePaletteId).toBe("goat-chat");
  });

  it("keeps the themes of a batch whose CSS the host accepts when it refuses another theme's CSS", async () => {
    const target = sidebar();
    const fake = await connected();
    fake.refuseAppearanceUpdates("customThemes[1]: css: NEEDS_CONTRAST_LOW", "#fefefe");
    const container = await renderScreen();
    const glare = JSON.stringify({
      version: 1,
      name: "Glare",
      appearance: "dark",
      colors: { canvas: "#0d1321", text: "#f0f4f8" },
      // In two rules, which only the host reads together.
      css: '[data-slot="sidebar"]{background-color:#ffffff}[data-slot="sidebar"]{color:#fefefe}',
    });
    await uploadFiles(container, [
      { name: "harbor-night.json", body: goat1File(SIDEBAR_CSS) },
      { name: "glare.json", body: glare },
    ]);

    await vi.waitFor(
      () => expect(importError(container)).toBe("Glare: The GOAT host did not accept this theme's CSS, so the theme was not imported."),
      WAIT,
    );
    expect(getAppearancePaletteState().customThemes.map((theme) => theme.id)).toEqual(["custom-harbor-night"]);
    expect(getAppearancePaletteState().activePaletteId).toBe("custom-harbor-night");
    await vi.waitFor(() => expect(getComputedStyle(target).color).toBe(PAINTED), WAIT);
    await vi.waitFor(() => expect(fake.getAppearance().customThemes?.map((theme) => theme.id)).toEqual(["custom-harbor-night"]), WAIT);
  });

  it("lets only the latest selection import: a slower earlier file read never replaces a newer import", async () => {
    await connected();
    const container = await renderScreen();
    const toggle = container.querySelector<HTMLButtonElement>("[data-theme-import-toggle]")!;
    await act(async () => toggle.click());
    const input = container.querySelector<HTMLInputElement>("[data-theme-import-file]")!;
    const choose = async (file: File) => {
      Object.defineProperty(input, "files", { configurable: true, value: [file] });
      await act(async () => {
        input.dispatchEvent(new Event("change", { bubbles: true }));
      });
    };
    const slowBody = JSON.stringify({ name: "Slow Dusk", colors: { canvas: "#111111", text: "#f5f5f5" } });
    let finishSlowRead: (text: string) => void = () => {};
    const slow = new File([slowBody], "slow.json", { type: "application/json" });
    Object.defineProperty(slow, "text", {
      value: () => new Promise<string>((resolve) => (finishSlowRead = resolve)),
    });
    await choose(slow);
    await upload(container, "fast.json", JSON.stringify({ name: "Fast Dawn", colors: { canvas: "#101820", text: "#f5f5f5" } }));
    await vi.waitFor(() => expect(document.documentElement.getAttribute("data-theme-palette")).toBe("custom-fast-dawn"), WAIT);

    await act(async () => finishSlowRead(slowBody));
    for (let turn = 0; turn < 20; turn += 1) await act(async () => Promise.resolve());
    expect(getAppearancePaletteState().customThemes.map((theme) => theme.id)).toEqual(["custom-fast-dawn"]);
    expect(document.documentElement.getAttribute("data-theme-palette")).toBe("custom-fast-dawn");
  });
});
