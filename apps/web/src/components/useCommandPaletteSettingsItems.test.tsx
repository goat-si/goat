// @vitest-environment jsdom
// Settings pages are found by words of the interface language, and still by the English ones.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { V1I18n } from "../i18n.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { filterCommandPaletteGroups, type CommandPaletteActionItem } from "./CommandPalette.logic";
import { LIVE_SETTINGS_SEARCH_ITEMS, settingsForThisPlatform } from "./settings/settingsSearch";
import { useCommandPaletteSettingsItems } from "./useCommandPaletteSettingsItems";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));

async function pagesFor(locale: "en" | "ko", query: string): Promise<string[]> {
  await loadWebLocale(locale);
  setWebLocaleForTest(locale);
  let items: ReadonlyArray<CommandPaletteActionItem> = [];
  function Probe() {
    items = useCommandPaletteSettingsItems(true);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<V1I18n><Probe /></V1I18n>));
  act(() => root.unmount());
  return filterCommandPaletteGroups({ activeGroups: [], query, isInSubmenu: false, projectSearchItems: [], threadSearchItems: [], settingsSearchLabel: "Settings", settingsSearchItems: items })
    .flatMap((group) => group.items.map((item) => item.value));
}

it("lists the settings pages for the Korean word for settings", async () => {
  const found = await pagesFor("ko", "설정");
  for (const page of ["general", "appearance", "notifications", "storage", "providers"]) expect(found).toContain("setting:" + page);
});

it("finds a page by a Korean word of its description, and by an English word", async () => {
  expect(await pagesFor("ko", "글꼴")).toContain("setting:appearance");
  expect(await pagesFor("ko", "disk usage")).toContain("setting:storage");
  expect(await pagesFor("ko", "hotkeys")).toContain("setting:keybindings");
});

it("lists in English what it listed before", async () => {
  // Permissions is there too where the computer has them (settingsForThisPlatform).
  expect((await pagesFor("en", "settings")).filter((value) => value !== "setting:permissions")).toEqual(["setting:storage"]);
});

it("gives every settings page words in the interface language", async () => {
  const found = await pagesFor("ko", "설정");
  const pages = settingsForThisPlatform(LIVE_SETTINGS_SEARCH_ITEMS).filter((item) => item.targetId === undefined && item.to === "/settings/" + item.id);
  expect(pages.length).toBeGreaterThan(15);
  for (const page of pages) expect(found, page.id).toContain("setting:" + page.id);
});
