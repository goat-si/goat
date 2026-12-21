import { describe, expect, it } from "vitest";
import {
  GENERAL_SECTION_ANCHORS,
  GENERAL_SETTINGS_SEARCH_ENTRIES,
  OTHER_SETTINGS_SEARCH_ENTRIES,
  SETTINGS_SEARCH_ENTRIES,
  isSettingsSearchEntryVisible,
  matchSettingsSectionPaths,
  normalizeSettingsQuery,
  searchGeneralPageAndOtherSettings,
  searchSettingsEntries,
} from "./settingsSearch.ts";
import { EXTRA_SETTINGS_SEARCH_ENTRIES } from "./settingsSearchExtra.ts";

describe("settingsSearch", () => {
  it("normalizes diacritics, punctuation, casing, and whitespace while preserving Unicode letters", () => {
    expect(normalizeSettingsQuery("  Café — Tool-Calls!!  ")).toBe("cafe tool-calls");
    expect(normalizeSettingsQuery("  한국어  설정 ")).toBe("한국어 설정");
    expect(normalizeSettingsQuery("   ")).toBe("");
  });

  it("returns empty results for empty or whitespace queries", () => {
    expect(searchSettingsEntries("")).toEqual([]);
    expect(searchSettingsEntries("   ")).toEqual([]);
    expect(searchGeneralPageAndOtherSettings("  ")).toEqual({
      onThisPage: [],
      otherPages: [],
    });
    expect(matchSettingsSectionPaths("")).toEqual(new Set());
  });

  it("ranks exact title matches ahead of prefix, substring, and keyword matches", () => {
    const diffMatches = searchSettingsEntries("diff layout", { isMac: true });
    expect(diffMatches[0]?.id).toBe("general-diff-layout");

    const languageMatches = searchSettingsEntries("language", { isMac: true });
    expect(languageMatches[0]?.id).toBe("general-language");

    const mathMatches = searchSettingsEntries("katex", { isMac: true });
    expect(mathMatches[0]?.id).toBe("general-math-rendering");
  });

  it("supports multi-token queries across title, section, and keywords", () => {
    const matches = searchSettingsEntries("browser zoom", { isMac: true });
    expect(matches.map((entry) => entry.id)).toContain("general-browser-default-zoom");

    const sideChat = searchSettingsEntries("side chat confirm", { isMac: true });
    expect(sideChat[0]?.id).toBe("general-side-chat-confirmation");
  });

  it("separates General on-this-page matches from other Settings pages", () => {
    const grouped = searchGeneralPageAndOtherSettings("diff", { isMac: true });
    expect(grouped.onThisPage.some((entry) => entry.targetId === "diff-layout")).toBe(true);
    expect(grouped.otherPages.some((entry) => entry.path === "/settings/appearance")).toBe(true);

    const worktree = searchGeneralPageAndOtherSettings("worktree", { isMac: true });
    expect(worktree.otherPages.some((entry) => entry.id === "general-start-from-origin" && entry.path === "/settings/projects-git")).toBe(true);
    expect(worktree.otherPages.some((entry) => entry.path === "/settings/storage")).toBe(true);

    const diagnostics = searchGeneralPageAndOtherSettings("diagnostics", { isMac: false });
    expect(diagnostics.onThisPage).toEqual([]);
    expect(diagnostics.otherPages.map((entry) => entry.path)).toContain("/settings/developer");
  });

  it("gates macOS-only entries by platform", () => {
    const permissions = OTHER_SETTINGS_SEARCH_ENTRIES.find(
      (entry) => entry.path === "/settings/permissions",
    );
    expect(permissions).toBeDefined();
    if (!permissions) return;

    expect(isSettingsSearchEntryVisible(permissions, { isMac: false })).toBe(false);
    expect(isSettingsSearchEntryVisible(permissions, { isMac: true })).toBe(true);

    expect(
      searchSettingsEntries("accessibility", { isMac: false }).some(
        (entry) => entry.path === "/settings/permissions",
      ),
    ).toBe(false);
    expect(
      searchSettingsEntries("accessibility", { isMac: true }).some(
        (entry) => entry.path === "/settings/permissions",
      ),
    ).toBe(true);
  });

  it("gates open-at-login search entry to supported desktop platforms", () => {
    expect(
      searchSettingsEntries("open at login", { openAtLogin: false }).some(
        (entry) => entry.id === "general-open-at-login",
      ),
    ).toBe(false);
    expect(
      searchSettingsEntries("open at login", { openAtLogin: true }).some(
        (entry) => entry.id === "general-open-at-login" && entry.targetId === "open-at-login",
      ),
    ).toBe(true);
  });

  it("maps keyword queries to matching Settings page paths for navigation filtering", () => {
    expect(matchSettingsSectionPaths("theme", { isMac: false }).has("/settings/appearance")).toBe(true);
    expect(matchSettingsSectionPaths("updates", { isMac: false }).has("/settings/about")).toBe(true);
    expect(matchSettingsSectionPaths("mcp", { isMac: false }).has("/settings/integrations")).toBe(true);
    expect(matchSettingsSectionPaths("whitespace", { isMac: false }).has("/settings/general")).toBe(true);
    expect(matchSettingsSectionPaths("telemetry", { isMac: false }).has("/settings/developer")).toBe(true);
    expect(matchSettingsSectionPaths("secrets", { isMac: false }).has("/settings/secrets")).toBe(true);
    expect(matchSettingsSectionPaths("vault", { isMac: false }).has("/settings/secrets")).toBe(true);
    expect(matchSettingsSectionPaths("routines", { isMac: false }).has("/settings/routines")).toBe(true);
    expect(matchSettingsSectionPaths("cron", { isMac: false }).has("/settings/routines")).toBe(true);
  });

  it("matches bilingual Korean and English synonyms across control surfaces, vault, models, memory, and notifications", () => {
    const cases: ReadonlyArray<readonly [string, string]> = [
      ["비밀번호", "/settings/secrets"],
      ["볼트", "/settings/secrets"],
      ["금고", "/settings/secrets"],
      ["vault", "/settings/secrets"],
      ["컴퓨터", "/settings/computer-use"],
      ["컴퓨터유즈", "/settings/computer-use"],
      ["화면", "/settings/computer-use"],
      ["폰", "/settings/devices"],
      ["폰유즈", "/settings/devices"],
      ["아이폰", "/settings/devices"],
      ["안드로이드", "/settings/devices"],
      ["브라우저", "/settings/browser"],
      ["확장", "/settings/browser"],
      ["크롬 확장", "/settings/browser"],
      ["브라우저확장", "/settings/browser"],
      ["모델", "/settings/providers"],
      ["api", "/settings/providers"],
      ["메모리", "/settings/memory-storage"],
      ["저장", "/settings/storage"],
      ["알림", "/settings/notifications"],
      ["단축키", "/settings/keybindings"],
      ["hotkey", "/settings/keybindings"],
      ["keybind", "/settings/keybindings"],
      ["keymap", "/settings/keybindings"],
      ["chrome bridge", "/settings/browser"],
      ["native messaging", "/settings/browser"],
      ["브릿지", "/settings/browser"],
      ["네이티브 메시징", "/settings/browser"],
      ["mirroring", "/settings/computer-use"],
      ["미러링", "/settings/computer-use"],
      ["agent cursor", "/settings/computer-use"],
      ["다크모드", "/settings/appearance"],
    ];
    const allEntries = [...SETTINGS_SEARCH_ENTRIES, ...EXTRA_SETTINGS_SEARCH_ENTRIES];
    for (const [query, expectedPath] of cases) {
      const hit = searchSettingsEntries(query, { isMac: true, entries: allEntries }).some((e) => e.path === expectedPath);
      expect(hit, `query "${query}" should match ${expectedPath}`).toBe(true);
    }
  });

  it("maintains unique ids and valid anchors across all search entries", () => {
    const ids = new Set(SETTINGS_SEARCH_ENTRIES.map((entry) => entry.id));
    expect(ids.size).toBe(SETTINGS_SEARCH_ENTRIES.length);

    const anchorIds = new Set(GENERAL_SECTION_ANCHORS.map((anchor) => anchor.id));
    expect(anchorIds.size).toBe(GENERAL_SECTION_ANCHORS.length);

    for (const entry of GENERAL_SETTINGS_SEARCH_ENTRIES) {
      expect(entry.path).toBe("/settings/general");
      expect(entry.targetId && entry.targetId.length > 0).toBe(true);
      expect(entry.keywords.length).toBeGreaterThan(0);
    }
  });
});
