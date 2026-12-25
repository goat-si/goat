// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import { V1I18n } from "../../i18n.tsx";
import { permissionsAvailable } from "../../settings/PermissionsPage.tsx";
import { osPermissionsSettingsAvailable } from "../../settings/SettingsMode.tsx";
import { searchSettingsNav } from "../../settings/SettingsNav.tsx";
import { LIVE_SETTINGS_SEARCH_ITEMS, SETTINGS_SECTION_LABELS, searchSettings } from "./settingsSearch.ts";
import { useTranslatedSearchableSetting } from "./useTranslatedSearchableSetting.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

beforeEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

afterEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

const onPlatform = (platform: string) => vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
const desktop = (bridge: object) => { (window as { goat2Desktop?: unknown }).goat2Desktop = bridge; };
const paletteFinds = (query: string, id: string) => searchSettings(query, LIVE_SETTINGS_SEARCH_ITEMS).some((item) => item.id === id);
const sidebarFinds = (query: string, id: string) => searchSettingsNav(query).some((item) => item.id === id);

describe("LIVE_SETTINGS_SEARCH_ITEMS", () => {
  it("finds Source Control and Bots by their navigation labels", () => {
    for (const [title, path] of [["Source Control", "/settings/source-control"], ["Bots", "/settings/goat-bot"]] as const) {
      expect(searchSettings(title, LIVE_SETTINGS_SEARCH_ITEMS)).toContainEqual(
        expect.objectContaining({ title, to: path }),
      );
    }
    expect(searchSettings("GOAT Bot", LIVE_SETTINGS_SEARCH_ITEMS)).toContainEqual(
      expect.objectContaining({ title: "Bots", to: "/settings/goat-bot" }),
    );
  });

  it("indexes About, Permissions (desktop), and all 6 TYPOGRAPHY_ROWS", () => {
    onPlatform("MacIntel");
    for (const id of [
      "interface-font",
      "prompt-font",
      "code-font",
      "terminal-font",
      "font-smoothing",
      "word-wrap",
    ]) {
      const hits = searchSettings(id.replace("-", " "), LIVE_SETTINGS_SEARCH_ITEMS);
      expect(
        hits.some((item) => item.id === id && item.to === "/settings/appearance"),
        `missing ${id}`,
      ).toBe(true);
    }

    expect(
      searchSettings("licenses", LIVE_SETTINGS_SEARCH_ITEMS).some(
        (i) => i.to === "/settings/about",
      ),
    ).toBe(true);
    expect(
      searchSettings("about", LIVE_SETTINGS_SEARCH_ITEMS).some(
        (i) => i.to === "/settings/about",
      ),
    ).toBe(true);
    expect(
      searchSettings("snooze", LIVE_SETTINGS_SEARCH_ITEMS).some(
        (i) => i.targetId === "snooze-options",
      ),
    ).toBe(true);

    // Permissions is hidden in a browser and visible in the desktop app.
    expect(
      searchSettings("permissions", LIVE_SETTINGS_SEARCH_ITEMS).some(
        (i) => i.to === "/settings/permissions",
      ),
    ).toBe(false);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { platform: "darwin" };
    expect(
      searchSettings("permissions", LIVE_SETTINGS_SEARCH_ITEMS).some(
        (i) => i.to === "/settings/permissions",
      ),
    ).toBe(true);
  });
});

describe("results that depend on the platform", () => {
  it.each([
    ["Mac browser", "MacIntel", undefined, true, false],
    ["Mac desktop", "MacIntel", "darwin", true, true],
    ["Windows browser", "Win32", undefined, false, false],
    ["Windows desktop", "Win32", "win32", false, true],
    ["Linux desktop", "Linux x86_64", "linux", false, true],
  ] as const)("on a %s", (_name, navigatorPlatform, bridge, fontSmoothing, permissions) => {
    onPlatform(navigatorPlatform);
    if (bridge) desktop({ platform: bridge });
    expect(osPermissionsSettingsAvailable()).toBe(permissionsAvailable());
    expect(paletteFinds("font smoothing", "font-smoothing")).toBe(fontSmoothing);
    expect(sidebarFinds("font smoothing", "font-smoothing")).toBe(fontSmoothing);
    expect(paletteFinds("permissions", "permissions")).toBe(permissions);
    expect(sidebarFinds("permissions", "page-permissions")).toBe(permissions);
  });

  it("list certificate trust only with the desktop bridge", () => {
    for (const bridge of [undefined, { platform: "darwin" }, { platform: "darwin", preview: {} }]) {
      if (bridge) desktop(bridge);
      expect(paletteFinds("certificate", "cert-trust")).toBe(false);
      expect(sidebarFinds("certificate", "cert-trust")).toBe(false);
    }
    desktop({ platform: "darwin", preview: { certTrust: {} } });
    for (const query of ["certificate", "인증서"]) {
      expect(paletteFinds(query, "cert-trust")).toBe(true);
      expect(sidebarFinds(query, "cert-trust")).toBe(true);
      // The card is this computer's, so it is not there while Settings shows another machine.
      expect(searchSettingsNav(query, { scopeMachine: "node-mac-b" }).some((item) => item.id === "cert-trust")).toBe(false);
    }
  });
});

describe("registry titles GOAT 1's catalog lacks", () => {
  it("show in Korean from GOAT 2's catalog and still match the English", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    expect(SETTINGS_SECTION_LABELS["/settings/developer"]).toBe("개발자");
    const developer = LIVE_SETTINGS_SEARCH_ITEMS.find((item) => item.id === "developer");
    expect(developer?.title).toBe("개발자");
    expect(developer?.searchTerms).toContain("Developer");
    expect(searchSettings("developer", LIVE_SETTINGS_SEARCH_ITEMS)[0]?.id).toBe("developer");
    expect(searchSettings("개발자", LIVE_SETTINGS_SEARCH_ITEMS)[0]?.id).toBe("developer");
    expect(LIVE_SETTINGS_SEARCH_ITEMS.find((item) => item.id === "general-browser-recording")?.title).toBe("브라우저 녹화");

    setWebLocaleForTest("en");
    expect(SETTINGS_SECTION_LABELS["/settings/developer"]).toBe("Developer");
    expect(developer?.title).toBe("Developer");
    expect(developer?.searchTerms).not.toContain("Developer");
  });
});

describe("useTranslatedSearchableSetting", () => {
  // Vitest renders the lifted catalog in English (i18n.tsx startWebLanguage), so this checks the row, not a translation.
  it("returns the anchor id and title of a row that Settings renders", async () => {
    function Row() {
      const { id, title } = useTranslatedSearchableSetting()("storage-worktrees");
      return createElement("span", { id }, title);
    }
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => root.render(createElement(V1I18n, null, createElement(Row))));
    expect(container.querySelector("#storage-worktrees")?.textContent).toBe("Worktree cleanup");
    act(() => root.unmount());
    container.remove();
  });
});
