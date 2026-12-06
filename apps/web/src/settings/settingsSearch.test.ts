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
