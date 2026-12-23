// Standalone keyword search index and ranking helpers for GOAT 2 Settings.
// Powers in-page search & quick-jump on Settings › General and is decoupled from SettingsNav.tsx
// so navigation sidebar search can adopt the same keyword index cleanly.
// Titles, descriptions, sections and page labels come from the GOAT 2 catalog; keywords stay English extra terms.
import { t, type WebTranslationKey } from "../i18n/index.ts";
import {
  GENERAL_SUBSECTION_SEARCH_SPECS,
  OTHER_SETTINGS_SEARCH_SPECS,
} from "./settingsSearchCatalog.ts";
import {
  certTrustSettingsAvailable,
  isMacSettingsPlatform,
  osPermissionsSettingsAvailable,
} from "./SettingsMode.tsx";
import {
  compactSearchValue,
  normalizeSettingsQuery,
  queryMatchesSynonym,
  tokenMatchesSearchFields,
} from "./settingsSearchSynonyms.ts";

export { normalizeSettingsQuery };

export type SettingsPagePath =
  | "/settings/general"
  | "/settings/account"
  | "/settings/appearance"
  | "/settings/computer-use"
  | "/settings/browser"
  | "/settings/devices"
  | "/settings/permissions"
  | "/settings/notifications"
  | "/settings/voice"
  | "/settings/keybindings"
  | "/settings/snap-shot"
  | "/settings/providers"
  | "/settings/goat-bot"
  | "/settings/bots-channels"
  | "/settings/integrations"
  | "/settings/skills-mcp"
  | "/settings/channels"
  | "/settings/routines"
  | "/settings/secrets"
  | "/settings/fleet"
  | "/settings/machines"
  | "/settings/projects"
  | "/settings/projects-git"
  | "/settings/source-control"
  | "/settings/storage"
  | "/settings/memory"
  | "/settings/memory-storage"
  | "/settings/archived"
  | "/settings/developer"
  | "/settings/about"
  | "/settings/security-system";

export type SettingsSearchScope = "host" | "device" | "page";

export interface SettingsSearchEntry {
  readonly id: string;
  readonly title: string;
  readonly description: string;
  readonly section: string;
  readonly path: SettingsPagePath;
  readonly pageLabel: string;
  readonly targetId?: string;
  readonly scope: SettingsSearchScope;
  readonly keywords: ReadonlyArray<string>;
  /** Renders only on a Mac, in the desktop app or a browser. */
  readonly macOnly?: boolean;
  /** Renders only where the desktop app shows OS permissions. */
  readonly permissionsOnly?: boolean;
  /** Renders only with the desktop certificate trust bridge. */
  readonly certTrustOnly?: boolean;
  readonly openAtLoginOnly?: boolean;
}

export interface GeneralSectionAnchor {
  readonly id: string;
  readonly label: string;
}

// Entries and anchors keep catalog keys and translate on every read, so a language switch shows at once.
export interface SettingsSearchEntrySpec {
  readonly id: string;
  readonly titleKey: WebTranslationKey;
  readonly descriptionKey: WebTranslationKey;
  readonly sectionKey: WebTranslationKey;
  readonly path: SettingsPagePath;
  readonly pageLabelKey: WebTranslationKey;
  readonly targetId?: string;
  readonly scope: SettingsSearchScope;
  readonly keywords: ReadonlyArray<string>;
  /** Renders only on a Mac, in the desktop app or a browser. */
  readonly macOnly?: boolean;
  /** Renders only where the desktop app shows OS permissions. */
  readonly permissionsOnly?: boolean;
  /** Renders only with the desktop certificate trust bridge. */
  readonly certTrustOnly?: boolean;
  readonly openAtLoginOnly?: boolean;
}

const ENTRY_SPECS = new WeakMap<SettingsSearchEntry, SettingsSearchEntrySpec>();

export function defineSettingsSearchEntry(spec: SettingsSearchEntrySpec): SettingsSearchEntry {
  const entry: SettingsSearchEntry = {
    id: spec.id,
    get title() { return t(spec.titleKey); },
    get description() { return t(spec.descriptionKey); },
    get section() { return t(spec.sectionKey); },
    path: spec.path,
    get pageLabel() { return t(spec.pageLabelKey); },
    ...(spec.targetId !== undefined ? { targetId: spec.targetId } : {}),
    scope: spec.scope,
    keywords: spec.keywords,
    ...(spec.macOnly ? { macOnly: true } : {}),
    ...(spec.permissionsOnly ? { permissionsOnly: true } : {}),
    ...(spec.certTrustOnly ? { certTrustOnly: true } : {}),
    ...(spec.openAtLoginOnly ? { openAtLoginOnly: true } : {}),
  };
  ENTRY_SPECS.set(entry, spec);
  return entry;
}

const defineSectionAnchor = (id: string, labelKey: WebTranslationKey): GeneralSectionAnchor => ({
  id,
  get label() { return t(labelKey); },
});

export const GENERAL_SECTION_ANCHORS: ReadonlyArray<GeneralSectionAnchor> = [
  defineSectionAnchor("general", "settings.general.jump.general"),
  defineSectionAnchor("screen-sharing", "settings.general.screenSharing.sectionTitle"),
  defineSectionAnchor("reading-and-accessibility", "settings.general.jump.reading"),
  defineSectionAnchor("diff-settings", "settings.general.jump.diff"),
  defineSectionAnchor("sidebar-navigation", "settings.general.jump.sidebar"),
  defineSectionAnchor("links-and-browser", "settings.general.jump.linksBrowser"),
  defineSectionAnchor("composer-settings", "settings.general.jump.composer"),
  defineSectionAnchor("snooze", "settings.general.jump.snooze"),
  defineSectionAnchor("usage-limits", "settings.general.jump.usageLimits"),
  defineSectionAnchor("text-generation", "settings.general.jump.textGeneration"),
  defineSectionAnchor("confirmations", "settings.general.jump.confirmations"),
  defineSectionAnchor("related-settings", "settings.general.jump.related"),
];

export const GENERAL_SETTINGS_SEARCH_ENTRIES: ReadonlyArray<SettingsSearchEntry> = [
  // General
  defineSettingsSearchEntry({
    id: "general-setup-checklist",
    titleKey: "setupChecklist.title",
    descriptionKey: "setupChecklist.searchDescription",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "setup-checklist",
    scope: "device",
    keywords: ["onboarding", "setup", "checklist", "welcome", "skipped", "pairing", "providers", "account"],
  }),
  defineSettingsSearchEntry({
    id: "general-global-instructions",
    titleKey: "help.globalInstructions.title",
    descriptionKey: "help.globalInstructions.description",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "global-instructions",
    scope: "host",
    keywords: ["global instructions", "custom instructions", "all bots", "all threads", "memory.md", "rules", "전역 지침", "공통 지침"],
  }),
  defineSettingsSearchEntry({
    id: "general-tool-call-visibility",
    titleKey: "settings.search.toolCallVisibility.title",
    descriptionKey: "settings.search.toolCallVisibility.description",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "tool-call-visibility",
    scope: "device",
    keywords: ["tools", "timeline", "zen", "hide successful", "hide all", "show all", "chat", "display"],
  }),
  defineSettingsSearchEntry({
    id: "general-language",
    titleKey: "settings.search.language.title",
    descriptionKey: "settings.search.language.description",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "language",
    scope: "device",
    keywords: ["locale", "i18n", "translation", "korean", "english", "japanese", "chinese", "system default"],
  }),
  defineSettingsSearchEntry({
    id: "general-open-at-login",
    titleKey: "settings.general.openAtLogin.title",
    descriptionKey: "settings.general.openAtLogin.description",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "open-at-login",
    scope: "device",
    openAtLoginOnly: true,
    keywords: ["startup", "autostart", "boot", "login", "login items", "launch", "windows", "macos", "mac", "시작", "로그인"],
  }),
  defineSettingsSearchEntry({
    id: "general-keep-awake",
    titleKey: "settings.search.keepAwake.title",
    descriptionKey: "settings.search.keepAwake.description",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "keep-awake-while-agents-work",
    scope: "host",
    keywords: ["sleep", "inhibit", "caffeinate", "idle", "power", "battery", "lid"],
  }),
  defineSettingsSearchEntry({
    id: "general-keep-awake-display",
    titleKey: "settings.search.keepAwakeDisplay.title",
    descriptionKey: "settings.search.keepAwakeDisplay.description",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "keep-awake-display",
    scope: "host",
    keywords: ["display", "screen", "dim", "monitor", "awake", "battery"],
  }),
  defineSettingsSearchEntry({
    id: "general-final-confirm",
    titleKey: "settings.general.finalConfirm.title",
    descriptionKey: "settings.general.finalConfirm.description",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "final-confirm",
    scope: "host",
    keywords: ["confirm", "confirmation", "submit", "send", "purchase", "delete", "pause", "ask"],
  }),
  defineSettingsSearchEntry({
    id: "general-time-format",
    titleKey: "settings.general.timeFormat.title",
    descriptionKey: "settings.search.timeFormat.description",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "time-format",
    scope: "device",
    keywords: ["clock", "timestamp", "12-hour", "24-hour", "am", "pm", "display"],
  }),

  ...GENERAL_SUBSECTION_SEARCH_SPECS.map(defineSettingsSearchEntry),
];

export const OTHER_SETTINGS_SEARCH_ENTRIES: ReadonlyArray<SettingsSearchEntry> =
  OTHER_SETTINGS_SEARCH_SPECS.map(defineSettingsSearchEntry);

export const SETTINGS_SEARCH_ENTRIES: ReadonlyArray<SettingsSearchEntry> = [
  ...GENERAL_SETTINGS_SEARCH_ENTRIES,
  ...OTHER_SETTINGS_SEARCH_ENTRIES,
];

function defaultOpenAtLoginVisible(): boolean {
  const bridge = typeof window === "undefined" ? undefined : window.goat2Desktop;
  return Boolean(
    bridge?.getLoginItemState &&
    bridge.setLoginItemEnabled &&
    (bridge.platform === "win32" || bridge.platform === "darwin"),
  );
}

/** What this app can show; each value defaults to a live check. */
export interface SettingsSearchVisibility {
  readonly isMac?: boolean;
  readonly osPermissions?: boolean;
  readonly certTrust?: boolean;
  readonly openAtLogin?: boolean;
}

export function isSettingsSearchEntryVisible(
  entry: SettingsSearchEntry,
  options?: SettingsSearchVisibility,
): boolean {
  if (entry.macOnly && !(options?.isMac ?? isMacSettingsPlatform())) return false;
  if (entry.permissionsOnly && !(options?.osPermissions ?? osPermissionsSettingsAvailable())) return false;
  if (entry.certTrustOnly && !(options?.certTrust ?? certTrustSettingsAvailable())) return false;
  if (entry.openAtLoginOnly && !(options?.openAtLogin ?? defaultOpenAtLoginVisible())) return false;
  return true;
}

/** English title, section, page and description of a catalog entry, so English queries keep matching in every language. */
function englishSearchFields(entry: SettingsSearchEntry): {
  readonly title: string;
  readonly others: ReadonlyArray<string>;
} | null {
  const spec = ENTRY_SPECS.get(entry);
  if (!spec) return null;
  const english = (key: WebTranslationKey) => normalizeSettingsQuery(t(key, undefined, "en"));
  return {
    title: english(spec.titleKey),
    others: [english(spec.sectionKey), english(spec.pageLabelKey), english(spec.descriptionKey)],
  };
}

export function rankSettingsEntry(
  entry: SettingsSearchEntry,
  normalizedQuery: string,
  tokens: ReadonlyArray<string>,
): number {
  const title = normalizeSettingsQuery(entry.title);
  const section = normalizeSettingsQuery(entry.section);
  const pageLabel = normalizeSettingsQuery(entry.pageLabel);
  const description = normalizeSettingsQuery(entry.description);
  const keywords = entry.keywords.map(normalizeSettingsQuery);
  const english = englishSearchFields(entry);
  const titles = english && english.title !== title ? [title, english.title] : [title];
  const searchable = [...titles, section, pageLabel, description, ...keywords, ...(english?.others ?? [])];
  const compactSearchable = searchable.map(compactSearchValue);

  if (
    !tokens.every((token) => tokenMatchesSearchFields(token, searchable, compactSearchable)) &&
    !queryMatchesSynonym(normalizedQuery, searchable, compactSearchable)
  ) {
    return -1;
  }

  const compactQuery = compactSearchValue(normalizedQuery);
  if (titles.some((value) => value === normalizedQuery || compactSearchValue(value) === compactQuery)) return 100;
  if (titles.some((value) => value.startsWith(normalizedQuery))) return 85;
  if (titles.some((value) => value.includes(normalizedQuery))) return 70;
  if (titles.some((value) => tokens.every((token) => value.includes(token)))) return 60;
  if (keywords.some((kw) => kw === normalizedQuery || compactSearchValue(kw) === compactQuery)) return 55;
  if (keywords.some((kw) => kw.startsWith(normalizedQuery))) return 45;
  if (section.includes(normalizedQuery) || pageLabel.includes(normalizedQuery)) return 35;
  if (keywords.some((kw) => kw.includes(normalizedQuery) || compactSearchValue(kw).includes(compactQuery))) return 25;
  if (description.includes(normalizedQuery)) return 15;
  return 10;
}

export function searchSettingsEntries(
  query: string,
  options?: SettingsSearchVisibility & {
    readonly path?: SettingsPagePath;
    readonly entries?: ReadonlyArray<SettingsSearchEntry>;
  },
): ReadonlyArray<SettingsSearchEntry> {
  const normalized = normalizeSettingsQuery(query);
  if (normalized.length === 0) return [];
  const tokens = normalized.split(" ");
  const source = options?.entries ?? SETTINGS_SEARCH_ENTRIES;
  const ranked: Array<{ readonly entry: SettingsSearchEntry; readonly score: number; readonly index: number }> = [];

  for (let index = 0; index < source.length; index += 1) {
    const entry = source[index];
    if (!entry) continue;
    if (options?.path && entry.path !== options.path) continue;
    if (!isSettingsSearchEntryVisible(entry, options)) continue;
    const score = rankSettingsEntry(entry, normalized, tokens);
    if (score >= 0) {
      ranked.push({ entry, score, index });
    }
  }

  ranked.sort((left, right) => right.score - left.score || left.index - right.index);
  return ranked.map((item) => item.entry);
}

export function searchGeneralPageAndOtherSettings(
  query: string,
  options?: SettingsSearchVisibility,
): {
  readonly onThisPage: ReadonlyArray<SettingsSearchEntry>;
  readonly otherPages: ReadonlyArray<SettingsSearchEntry>;
} {
  const matches = searchSettingsEntries(query, options);
  const onThisPage: SettingsSearchEntry[] = [];
  const otherPages: SettingsSearchEntry[] = [];
  for (const entry of matches) {
    if (entry.path === "/settings/general") onThisPage.push(entry);
    else otherPages.push(entry);
  }
  return { onThisPage, otherPages };
}

/** Returns every Settings page path that has at least one matching keyword entry (reusable by SettingsNav). */
export function matchSettingsSectionPaths(
  query: string,
  options?: SettingsSearchVisibility,
): ReadonlySet<SettingsPagePath> {
  const matches = searchSettingsEntries(query, options);
  return new Set(matches.map((entry) => entry.path));
}
