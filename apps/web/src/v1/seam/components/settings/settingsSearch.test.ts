// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { LIVE_SETTINGS_SEARCH_ITEMS, searchSettings } from "./settingsSearch.ts";

beforeEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

afterEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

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

  it("indexes About, Permissions (macOS), and all 6 TYPOGRAPHY_ROWS", () => {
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

    // Permissions is hidden without darwin desktop bridge and visible on darwin desktop.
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
