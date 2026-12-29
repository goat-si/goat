import { afterEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { resolveSettingsRoute } from "./SettingsMode.tsx";
import {
  OTHER_SETTINGS_SEARCH_ENTRIES,
  SETTINGS_SEARCH_ENTRIES,
  isSettingsSearchEntryVisible,
  normalizeSettingsQuery,
  searchGeneralPageAndOtherSettings,
  searchSettingsEntries,
} from "./settingsSearch.ts";
import { EXTRA_SETTINGS_SEARCH_ENTRIES } from "./settingsSearchExtra.ts";

/** The two lists the Settings sidebar searches. */
const SIDEBAR_ENTRIES = [...SETTINGS_SEARCH_ENTRIES, ...EXTRA_SETTINGS_SEARCH_ENTRIES];
/** Every visibility value is given, so no test depends on the machine that runs it. */
const EVERYTHING = { isMac: true, osPermissions: true, certTrust: true, openAtLogin: true, entries: SIDEBAR_ENTRIES };
const NOTHING = { isMac: false, osPermissions: false, certTrust: false, openAtLogin: false, entries: SIDEBAR_ENTRIES };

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

  it("shows OS permissions by desktop support and not by Mac", () => {
    const permissions = OTHER_SETTINGS_SEARCH_ENTRIES.find((entry) => entry.path === "/settings/permissions")!;
    expect(isSettingsSearchEntryVisible(permissions, { ...NOTHING, isMac: true })).toBe(false);
    expect(isSettingsSearchEntryVisible(permissions, { ...NOTHING, osPermissions: true })).toBe(true);

    const finds = (query: string, osPermissions: boolean) =>
      searchSettingsEntries(query, { ...NOTHING, osPermissions }).some((entry) => entry.id === "page-permissions");
    for (const query of ["accessibility", "windows permissions", "권한"]) {
      expect(finds(query, false), query).toBe(false);
      expect(finds(query, true), query).toBe(true);
    }
  });

  it("shows font smoothing by Mac and not by desktop support", () => {
    const finds = (visibility: typeof NOTHING) =>
      searchSettingsEntries("font smoothing", visibility).some((entry) => entry.id === "font-smoothing");
    expect(finds({ ...NOTHING, isMac: true })).toBe(true);
    expect(finds({ ...NOTHING, osPermissions: true })).toBe(false);
  });

  it("shows certificate trust only with the desktop bridge and opens it on the Secrets tab", () => {
    for (const query of ["certificate", "https", "ssl", "인증서"]) {
      const finds = (certTrust: boolean) =>
        searchSettingsEntries(query, { ...EVERYTHING, certTrust }).some((entry) => entry.id === "cert-trust");
      expect(finds(false), query).toBe(false);
      expect(finds(true), query).toBe(true);
    }
    expect(openedTab("cert-trust")).toBe("secrets");
    expect(resolveSettingsRoute("/settings/security-system", {}, "#os-permissions")).toMatchObject({ tab: "os-permissions" });
    expect(resolveSettingsRoute("/settings/security-system", {}, "#agent-approvals")).toMatchObject({ tab: "agent-approvals" });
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

  it("opens targets behind a tab on that tab", () => {
    const tabs = {
      "voice-byok": "shortcuts",
      "quiet-hours": "notifications",
      "thread-alerts": "notifications",
      "sidebar-view": "general",
      "storage-disk-usage": "storage",
      "storage-worktree-keep-when": "storage",
      "developer-providers": "developer",
      "fleet-routing": "routing",
      "fleet-analysis": "analysis",
    };
    for (const [id, tab] of Object.entries(tabs)) expect(openedTab(id), id).toBe(tab);
    // Links saved with the old names keep working.
    expect(resolveSettingsRoute("/settings/fleet", {}, "#routing")).toMatchObject({ tab: "routing", search: { tab: "routing" } });
  });

  describe.each(["en", "ko"] as const)("with GOAT in %s", (locale) => {
    afterEach(() => setWebLocaleForTest(null));

    it("ranks the setting a short query means first", async () => {
      await loadWebLocale(locale);
      setWebLocaleForTest(locale);
      const ids = (query: string) => searchSettingsEntries(query, EVERYTHING).map((entry) => entry.id);
      expect(ids("api 키")).toContain("page-providers");
      expect(ids("api 키").slice(0, ids("api 키").indexOf("page-providers"))).not.toContain("voice-byok");
      expect(ids("음소거")[0]).toBe("quiet-hours");
      expect(ids("음소거")).not.toContain("high-contrast");
      expect(ids("신고")).toEqual(["related-report-problem"]);
      expect(ids("버그")).toEqual(["related-report-problem"]);
      expect(["color-palette", "theme-mode"]).toContain(ids("색상")[0]);
      expect(ids("색상").filter((id) => id.startsWith("general-sidebar"))).toEqual([]);
      // In Korean both titles really contain the query.
      if (locale === "en") expect(ids("보안")).not.toContain("device-phone-secure-screen-curtain");
      if (locale === "en") expect(ids("기기")).not.toContain("hide-notification-previews");
      for (const vendor of ["openai", "grok", "xai"]) expect(ids(vendor), vendor).toEqual(expect.arrayContaining(["page-providers", "voice-byok"]));
    });
  });
});

/** The tab a sidebar result opens. */
function openedTab(id: string): string | undefined {
  const entry = SIDEBAR_ENTRIES.find((candidate) => candidate.id === id)!;
  const route = resolveSettingsRoute(entry.path, {}, "#" + entry.targetId);
  return route.kind === "settings" ? route.tab : undefined;
}
