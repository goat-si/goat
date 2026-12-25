import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { LIVE_SETTINGS_SEARCH_ITEMS } from "../components/settings/settingsSearch.ts";
import { loadWebLocale, setWebLocaleForTest, type WebLocale } from "../i18n/index.ts";
import { resolveSettingsRoute } from "./SettingsMode.tsx";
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

/** The two lists the Settings sidebar searches. */
const SIDEBAR_ENTRIES = [...SETTINGS_SEARCH_ENTRIES, ...EXTRA_SETTINGS_SEARCH_ENTRIES];
/** Every visibility value is given, so no test depends on the machine that runs it. */
const EVERYTHING = { isMac: true, osPermissions: true, certTrust: true, openAtLogin: true, entries: SIDEBAR_ENTRIES };
const NOTHING = { isMac: false, osPermissions: false, certTrust: false, openAtLogin: false, entries: SIDEBAR_ENTRIES };

/** Ids that production components render: id="x", id={cond ? "x" : "y"} and the searchable row props setting("x"). */
function renderedIds(): ReadonlySet<string> {
  const src = fileURLToPath(new URL("..", import.meta.url));
  const ids = new Set<string>();
  for (const name of readdirSync(src, { recursive: true, encoding: "utf8" })) {
    if (!name.endsWith(".tsx") || name.endsWith(".test.tsx")) continue;
    const code = readFileSync(join(src, name), "utf8");
    for (const match of code.matchAll(/\sid="([a-z0-9-]+)"/g)) ids.add(match[1]!);
    for (const match of code.matchAll(/\sid=\{[^{}]*\?\s*"([a-z0-9-]+)"\s*:\s*"([a-z0-9-]+)"\s*\}/g)) ids.add(match[1]!).add(match[2]!);
    for (const match of code.matchAll(/(?:\bsetting|useTranslatedSearchableSetting\(\))\("([a-z0-9-]+)"\)/g)) ids.add(match[1]!);
  }
  return ids;
}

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

  it("still finds a page by the word its texts used before a language settled on one name", async () => {
    const former: ReadonlyArray<readonly [WebLocale, string, string]> = [
      ["de", "Rechner", "/settings/machines"],
      ["es", "máquinas", "/settings/machines"],
      ["pt-BR", "árvores de trabalho", "/settings/storage"],
      ["ru", "компьютеры", "/settings/machines"],
      ["ru", "потоки", "/settings/fleet"],
      ["zh", "机器", "/settings/machines"],
      ["ja", "コンピュータ操作", "/settings/computer-use"],
    ];
    for (const [locale, word, path] of former) {
      await loadWebLocale(locale);
      setWebLocaleForTest(locale);
      expect(searchSettingsEntries(word, EVERYTHING).map((entry) => entry.path), locale + " " + word).toContain(path);
    }
    setWebLocaleForTest(null);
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

  it("gives every entry of both sidebar lists its own id", () => {
    const ids = SIDEBAR_ENTRIES.map((entry) => entry.id);
    expect(ids.filter((id, index) => ids.indexOf(id) !== index)).toEqual([]);
  });

  it("targets only ids that a component renders", () => {
    const ids = renderedIds();
    // Names that were targets once and that nothing renders: the scan has to tell them apart.
    for (const dead of ["provider-health-interval", "storage-worktree-keep-when", "routing", "analysis"]) {
      expect(ids.has(dead), dead).toBe(false);
    }
    const missing = [...SIDEBAR_ENTRIES, ...LIVE_SETTINGS_SEARCH_ITEMS]
      .filter((entry) => entry.targetId !== undefined && !ids.has(entry.targetId))
      .map((entry) => entry.id + " -> " + entry.targetId);
    expect(missing).toEqual([]);
    // Rendered only while a Dev install is there to import, which the search list cannot know.
    expect(SIDEBAR_ENTRIES.some((entry) => entry.targetId === "import-from-dev")).toBe(false);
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

  it("finds webhooks on the one Routines entry", () => {
    for (const query of ["webhook", "webhooks", "웹훅"]) {
      const hits = searchSettingsEntries(query, EVERYTHING).filter((entry) => entry.path === "/settings/routines");
      expect(hits.map((entry) => entry.id), query).toEqual(["page-routines"]);
    }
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

    it.each([
      ["cert-trust", "self-signed certificate", "인증서"],
      ["voice-byok", "elevenlabs", "음성 키"],
      ["theme-mode", "dark mode", "다크 모드"],
      ["color-palette", "palette", "팔레트"],
      ["theme-search", "open vsx", "커뮤니티 테마"],
      ["theme-import", "import theme", "테마 가져오기"],
      ["appearance-prompt", "customize", "꾸미기"],
      ["agent-theme-writes", "agent themes", "에이전트 테마"],
      ["appearance-history", "recent themes", "최근 테마"],
      ["appearance-reset", "reset", "초기화"],
      ["high-contrast", "contrast", "고대비"],
      ["diff-color-scheme", "color blind", "색약"],
      ["chat-width", "chat width", "읽기 너비"],
      ["bot-fold-long-answers", "long answers", "긴 답변"],
      ["reduced-motion", "reduced motion", "애니메이션"],
      ["thread-alerts", "thread alerts", "스레드 알림"],
      ["notification-sound-completed", "chime", "완료 소리"],
      ["notification-sound-needs-input", "needs input sound", "알림음"],
      ["test-notification", "test notification", "테스트 알림"],
      ["goat-bot-alerts", "bot alerts", "봇 알림"],
      ["quiet-hours", "do not disturb", "방해 금지"],
      ["turn-complete-notifications", "finished turns", "완료 알림"],
      ["agent-notification-scope", "only my agents", "알림 범위"],
      ["phone-only-when-away", "phone away", "자리 비움"],
      ["held-escalation-delay", "grace", "알림 지연"],
      ["hide-notification-previews", "hide previews", "알림 미리보기"],
      ["sidebar-view", "sidebar view", "사이드바 보기"],
      ["sidebar-row-layout", "two lines", "두 줄"],
      ["source-control-writing-style", "commit message", "커밋 메시지"],
      ["follow-change-request-templates", "pr template", "템플릿"],
      ["related-help-docs", "manual", "도움말"],
      ["related-report-problem", "bug", "버그"],
      ["welcome-replay", "welcome", "온보딩"],
      ["connectors-hub", "notion", "커넥터"],
      ["mcp-servers", "mcp servers", "mcp 서버"],
      ["global-skills", "global skills", "전역 스킬"],
      ["agent-tools", "agent tools", "에이전트 도구"],
      ["computer-use-screen-capture", "screenshot", "화면 캡처"],
      ["device-block-sensitive-apps", "banking", "은행 앱"],
      ["device-phone-secure-screen-curtain", "secure screen", "화면 가리기"],
      ["storage-disk-usage", "free space", "디스크 사용량"],
      ["storage-worktree-rules", "worktree rules", "워크트리 규칙"],
      ["developer-providers", "provider health", "프로바이더 상태"],
      ["developer-snapshot", "copy json", "진단"],
      ["app-updates", "updates", "업데이트"],
      ["open-source-licenses", "licenses", "라이선스"],
      ["storage-worktree-keep-when", "local changes", "워크트리"],
    ])("finds %s by %s and %s", async (id, english, korean) => {
      await loadWebLocale(locale);
      setWebLocaleForTest(locale);
      for (const query of [english, korean]) {
        expect(searchSettingsEntries(query, EVERYTHING).map((entry) => entry.id), query).toContain(id);
      }
    });
  });
});

/** The tab a sidebar result opens. */
function openedTab(id: string): string | undefined {
  const entry = SIDEBAR_ENTRIES.find((candidate) => candidate.id === id)!;
  const route = resolveSettingsRoute(entry.path, {}, "#" + entry.targetId);
  return route.kind === "settings" ? route.tab : undefined;
}
