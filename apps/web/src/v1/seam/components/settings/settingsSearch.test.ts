// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index.ts";
import { V1I18n } from "../../goat2/i18n.tsx";
import { LIVE_SETTINGS_SEARCH_ITEMS, SETTINGS_SECTION_LABELS, searchSettings } from "./settingsSearch.ts";
import { useTranslatedSearchableSetting } from "./useTranslatedSearchableSetting.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

beforeEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
});

afterEach(() => {
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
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

  it("pass through useTranslatedSearchableSetting in Korean", async () => {
    setWebLocaleForTest("ko");
    await loadWebLocale("ko");
    function Title() {
      const setting = useTranslatedSearchableSetting();
      return createElement("span", null, setting("provider-health-interval").title);
    }
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => root.render(createElement(V1I18n, null, createElement(Title))));
    expect(container.textContent).toBe("프로바이더 상태 확인");
    act(() => root.unmount());
    container.remove();
  });
});
