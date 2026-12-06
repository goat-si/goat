// The Settings sidebar (board 2O2I-3 rule: Settings configures, the rail operates; boards 1PBB-2 and siblings in the
// Settings frame): keyword search across individual settings (matching GOAT 1 SettingsSidebarNav.tsx:134-207), then
// the sections in the boards' groups. Icons are v1's Solar glyphs (components/settings/SettingsSidebarNav.tsx
// SETTINGS_SECTION_ICONS, lifted under src/v1). Non-live sections carry a subtle Planned badge.
import { useEffect, useRef, useState, type ComponentType, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { scrollToSettingsTarget, setV1Location } from "@v1/surfaces";
import {
  ArchiveIcon, BellIcon, BlocksIcon, BotIcon, BrainIcon, CalendarClockIcon, CodeIcon, FolderIcon, GitBranchIcon, HardDriveIcon, InfoIcon, KeyboardIcon, LockIcon, MessageCircleIcon, MessagesSquareIcon, MonitorIcon, PaletteIcon, ServerIcon, Settings2Icon, SmartphoneIcon, SnapShotIcon, UserRoundIcon, XIcon,
} from "../v1/components/solar/index.tsx";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { SETTINGS_ABOUT_PATH, SETTINGS_ACCOUNT_PATH, SETTINGS_APPEARANCE_PATH, SETTINGS_ARCHIVED_PATH, SETTINGS_CHANNELS_PATH, SETTINGS_COMPUTER_USE_PATH, SETTINGS_DEVELOPER_PATH, SETTINGS_DEVICES_PATH, SETTINGS_GENERAL_PATH, SETTINGS_GOAT_BOT_PATH, SETTINGS_INTEGRATIONS_PATH, SETTINGS_KEYBINDINGS_PATH, SETTINGS_MEMORY_PATH, SETTINGS_PROJECTS_PATH, SETTINGS_PROVIDERS_PATH, SETTINGS_ROUTINES_PATH, SETTINGS_SECRETS_PATH, SETTINGS_SNAP_SHOT_PATH, SETTINGS_SOURCE_CONTROL_PATH, SETTINGS_STORAGE_PATH, SETTINGS_VOICE_PATH } from "./SettingsMode.tsx";
import { VoiceMicIcon } from "./VoiceSettingsPage.tsx";

import { SETTINGS_PERMISSIONS_PATH, permissionsAvailable } from "./PermissionsPage.tsx";
import { normalizeSettingsQuery, SETTINGS_SEARCH_ENTRIES } from "./settingsSearch.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { t, useWebLocale, useWebT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";

export interface SettingsSection {
  path: string;
  label: string;
  labelKey?: WebTranslationKey;
  icon: ComponentType<{ size?: number }>;
  live: boolean;
}
export interface SettingsGroup {
  label: string;
  labelKey?: WebTranslationKey;
  sections: ReadonlyArray<SettingsSection>;
}

export function settingsSectionDisplayLabel(
  item: { readonly label: string; readonly labelKey?: WebTranslationKey },
  _locale: WebLocale,
  translate: (key: WebTranslationKey) => string,
): string {
  return item.labelKey ? translate(item.labelKey) : item.label;
}

export const SETTINGS_GROUPS: ReadonlyArray<SettingsGroup> = [
  { label: "General", labelKey: "settings.group.general", sections: [
    { path: SETTINGS_GENERAL_PATH, label: "General", labelKey: "settings.section.general", icon: Settings2Icon, live: true },
    { path: SETTINGS_ACCOUNT_PATH, label: "Account", labelKey: "settings.section.account", icon: UserRoundIcon, live: true },
    { path: SETTINGS_APPEARANCE_PATH, label: "Appearance", labelKey: "settings.section.appearance", icon: PaletteIcon, live: true },
    { path: SETTINGS_COMPUTER_USE_PATH, label: "Computer use", labelKey: "settings.section.computerUse", icon: MonitorIcon, live: true },
    { path: SETTINGS_DEVICES_PATH, label: "Devices", labelKey: "settings.section.devices", icon: SmartphoneIcon, live: true },
    { path: SETTINGS_PERMISSIONS_PATH, label: "Permissions", labelKey: "settings.section.permissions", icon: Settings2Icon, live: true },
    { path: "/settings/notifications", label: "Notifications", labelKey: "settings.section.notifications", icon: BellIcon, live: true },
    { path: SETTINGS_VOICE_PATH, label: "Voice", labelKey: "settings.section.voice", icon: VoiceMicIcon, live: true },
    { path: SETTINGS_KEYBINDINGS_PATH, label: "Shortcuts", labelKey: "settings.section.shortcuts", icon: KeyboardIcon, live: true },
  ] },
  { label: "Agents", labelKey: "settings.group.agents", sections: [
    { path: SETTINGS_PROVIDERS_PATH, label: "Providers", labelKey: "settings.section.providers", icon: BotIcon, live: true },
    { path: SETTINGS_GOAT_BOT_PATH, label: "Bots", labelKey: "settings.section.bots", icon: MessageCircleIcon, live: true },
    { path: SETTINGS_INTEGRATIONS_PATH, label: "Skills & MCP", labelKey: "settings.section.skillsMcp", icon: BlocksIcon, live: true },
    { path: SETTINGS_CHANNELS_PATH, label: "Channels", labelKey: "settings.section.channels", icon: MessagesSquareIcon, live: true },
  ] },
  { label: "Automation", labelKey: "settings.group.automation", sections: [
    { path: SETTINGS_ROUTINES_PATH, label: "Routines", labelKey: "nav.routines", icon: CalendarClockIcon, live: true },
  ] },
  { label: "Security & Access", labelKey: "settings.group.securityAccess", sections: [
    { path: SETTINGS_SECRETS_PATH, label: "Secrets", labelKey: "settings.section.secrets", icon: LockIcon, live: true },
  ] },
  { label: "Machines", labelKey: "settings.group.machines", sections: [{ path: "/settings/machines", label: "Machines", labelKey: "settings.section.machines", icon: ServerIcon, live: true }] },
  { label: "Data", labelKey: "settings.group.data", sections: [
    { path: SETTINGS_PROJECTS_PATH, label: "Projects", labelKey: "settings.section.projects", icon: FolderIcon, live: true },
    { path: SETTINGS_SOURCE_CONTROL_PATH, label: "Source Control", labelKey: "settings.section.sourceControl", icon: GitBranchIcon, live: true },
    { path: SETTINGS_STORAGE_PATH, label: "Storage", labelKey: "settings.section.storage", icon: HardDriveIcon, live: true },
    { path: SETTINGS_MEMORY_PATH, label: "Memory", labelKey: "settings.section.memory", icon: BrainIcon, live: true },
    { path: SETTINGS_ARCHIVED_PATH, label: "Archived threads", labelKey: "settings.section.archivedThreads", icon: ArchiveIcon, live: true },
    { path: SETTINGS_SNAP_SHOT_PATH, label: "Snapshots", labelKey: "settings.section.snapshots", icon: SnapShotIcon, live: true },
  ] },
  { label: "Advanced", labelKey: "settings.group.advanced", sections: [
    { path: SETTINGS_DEVELOPER_PATH, label: "Developer", labelKey: "settings.section.developer", icon: CodeIcon, live: true },
    { path: SETTINGS_ABOUT_PATH, label: "About", labelKey: "settings.section.about", icon: InfoIcon, live: true },
  ] },
];
export const settingsSection = (path: string) => SETTINGS_GROUPS.flatMap((g) => g.sections).find((s) => s.path === path) ?? null;

interface NavSearchItem {
  readonly id: string;
  readonly title: string;
  readonly description: string;
  readonly section: string;
  readonly path: string;
  readonly pageLabel: string;
  readonly targetId?: string;
  readonly keywords: ReadonlyArray<string>;
  readonly macOnly?: boolean;
}

interface NavSearchItemSpec {
  readonly id: string;
  readonly titleKey: WebTranslationKey;
  readonly descriptionKey: WebTranslationKey;
  readonly sectionKey: WebTranslationKey;
  readonly path: string;
  readonly pageLabelKey: WebTranslationKey;
  readonly targetId?: string;
  readonly keywords: ReadonlyArray<string>;
  readonly macOnly?: boolean;
}

function defineExtraNavSearchItem(spec: NavSearchItemSpec): NavSearchItem {
  return {
    id: spec.id,
    get title() { return t(spec.titleKey); },
    get description() { return t(spec.descriptionKey); },
    get section() { return t(spec.sectionKey); },
    path: spec.path,
    get pageLabel() { return t(spec.pageLabelKey); },
    ...(spec.targetId !== undefined ? { targetId: spec.targetId } : {}),
    keywords: spec.keywords,
    ...(spec.macOnly ? { macOnly: true } : {}),
  };
}

// Individual settings rows beyond GENERAL_SETTINGS_SEARCH_ENTRIES so sidebar search finds Typography, Storage, About,
// Notifications, Providers, and Memory directly (mirroring v1 settingsSearch.ts).
const EXTRA_NAV_SEARCH_ITEMS: ReadonlyArray<NavSearchItem> = [
  defineExtraNavSearchItem({
    id: "account-profile",
    titleKey: "settings.section.account",
    descriptionKey: "settings.search.account.description",
    sectionKey: "settings.group.general",
    path: SETTINGS_ACCOUNT_PATH,
    pageLabelKey: "settings.section.account",
    keywords: ["account", "sign in", "sign out", "login", "logout", "local", "profile", "plan", "devices"],
  }),
  defineExtraNavSearchItem({
    id: "interface-font",
    titleKey: "settings.search.interfaceFont.title",
    descriptionKey: "settings.search.interfaceFont.description",
    sectionKey: "settings.search.typography.section",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabelKey: "settings.section.appearance",
    targetId: "interface-font",
    keywords: ["typography", "font", "family", "size", "system", "sans", "ui"],
  }),
  defineExtraNavSearchItem({
    id: "prompt-font",
    titleKey: "settings.search.promptFont.title",
    descriptionKey: "settings.search.promptFont.description",
    sectionKey: "settings.search.typography.section",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabelKey: "settings.section.appearance",
    targetId: "prompt-font",
    keywords: ["typography", "font", "family", "size", "composer", "input", "prompt"],
  }),
  defineExtraNavSearchItem({
    id: "code-font",
    titleKey: "settings.search.codeFont.title",
    descriptionKey: "settings.search.codeFont.description",
    sectionKey: "settings.search.typography.section",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabelKey: "settings.section.appearance",
    targetId: "code-font",
    keywords: ["typography", "font", "family", "size", "monospace", "code blocks", "diffs", "file previews"],
  }),
  defineExtraNavSearchItem({
    id: "terminal-font",
    titleKey: "settings.search.terminalFont.title",
    descriptionKey: "settings.search.terminalFont.description",
    sectionKey: "settings.search.typography.section",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabelKey: "settings.section.appearance",
    targetId: "terminal-font",
    keywords: ["typography", "font", "family", "size", "monospace", "terminal", "output"],
  }),
  defineExtraNavSearchItem({
    id: "font-smoothing",
    titleKey: "settings.search.fontSmoothing.title",
    descriptionKey: "settings.search.fontSmoothing.description",
    sectionKey: "settings.search.typography.section",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabelKey: "settings.section.appearance",
    targetId: "font-smoothing",
    keywords: ["typography", "font", "text", "grayscale", "anti aliasing", "antialiasing", "macos", "thin"],
  }),
  defineExtraNavSearchItem({
    id: "word-wrap",
    titleKey: "settings.search.wordWrap.title",
    descriptionKey: "settings.search.wordWrap.description",
    sectionKey: "settings.search.typography.section",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabelKey: "settings.section.appearance",
    targetId: "word-wrap",
    keywords: ["typography", "wrap", "soft wrap", "long lines", "code blocks", "diffs"],
  }),
  defineExtraNavSearchItem({
    id: "provider-health-interval",
    titleKey: "settings.search.providerHealthChecks.title",
    descriptionKey: "settings.search.providerHealthChecks.description",
    sectionKey: "settings.section.providers",
    path: SETTINGS_PROVIDERS_PATH,
    pageLabelKey: "settings.section.providers",
    targetId: "provider-health-interval",
    keywords: ["refresh", "availability", "versions", "auth", "models", "background", "probes", "interval"],
  }),
  defineExtraNavSearchItem({
    id: "thread-notifications",
    titleKey: "settings.search.threadNotifications.title",
    descriptionKey: "settings.search.threadNotifications.description",
    sectionKey: "settings.section.notifications",
    path: "/settings/notifications",
    pageLabelKey: "settings.section.notifications",
    targetId: "thread-notifications",
    keywords: ["notifications", "alerts", "sound", "dock badge", "completed", "needs you"],
  }),
  defineExtraNavSearchItem({
    id: "voice-dictation",
    titleKey: "settings.search.voiceDictation.title",
    descriptionKey: "settings.search.voiceDictation.description",
    sectionKey: "settings.section.voice",
    path: SETTINGS_VOICE_PATH,
    pageLabelKey: "settings.section.voice",
    keywords: ["voice", "dictation", "speech", "microphone", "mic", "transcribe", "push to talk", "models"],
  }),
  defineExtraNavSearchItem({
    id: "storage-worktrees",
    titleKey: "settings.search.worktreeCleanup.title",
    descriptionKey: "settings.search.worktreeCleanup.description",
    sectionKey: "settings.section.storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabelKey: "settings.section.storage",
    targetId: "storage-worktrees",
    keywords: ["worktree", "worktrees", "cleanup", "retention", "disk", "storage", "snapshots"],
  }),
  defineExtraNavSearchItem({
    id: "storage-worktrees-location",
    titleKey: "settings.search.worktreeLocation.title",
    descriptionKey: "settings.search.worktreeLocation.description",
    sectionKey: "settings.section.storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabelKey: "settings.section.storage",
    targetId: "storage-worktrees-location",
    keywords: ["worktree", "location", "folder", "directory", "path", "drive", "disk"],
  }),
  defineExtraNavSearchItem({
    id: "storage-worktree-keep-when",
    titleKey: "settings.search.worktreeKeepLocal.title",
    descriptionKey: "settings.search.worktreeKeepLocal.description",
    sectionKey: "settings.section.storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabelKey: "settings.section.storage",
    targetId: "storage-worktree-keep-when",
    keywords: ["worktree", "local changes", "uncommitted", "keep", "cleanup"],
  }),
  defineExtraNavSearchItem({
    id: "storage-artifacts",
    titleKey: "settings.search.artifactsLogs.title",
    descriptionKey: "settings.search.artifactsLogs.description",
    sectionKey: "settings.section.storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabelKey: "settings.section.storage",
    targetId: "storage-artifacts",
    keywords: ["artifacts", "logs", "screenshots", "captures", "cleanup", "retention", "disk"],
  }),
  defineExtraNavSearchItem({
    id: "storage-delete-now",
    titleKey: "settings.search.deleteNow.title",
    descriptionKey: "settings.search.deleteNow.description",
    sectionKey: "settings.section.storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabelKey: "settings.section.storage",
    targetId: "storage-delete-now",
    keywords: ["cleanup", "delete now", "run now", "storage", "disk"],
  }),
  defineExtraNavSearchItem({
    id: "machines-home",
    titleKey: "settings.search.homeVoters.title",
    descriptionKey: "settings.search.homeVoters.description",
    sectionKey: "settings.group.machines",
    path: "/settings/machines",
    pageLabelKey: "settings.group.machines",
    targetId: "machines-home",
    keywords: ["machines", "home", "voters", "quorum", "fleet", "sync"],
  }),
  defineExtraNavSearchItem({
    id: "machines-relay",
    titleKey: "settings.search.relayTransfer.title",
    descriptionKey: "settings.search.relayTransfer.description",
    sectionKey: "settings.group.machines",
    path: "/settings/machines",
    pageLabelKey: "settings.group.machines",
    targetId: "machines-relay",
    keywords: ["machines", "relay", "transfer", "bandwidth", "quota", "fleet"],
  }),
  defineExtraNavSearchItem({
    id: "source-control-forge",
    titleKey: "settings.search.forgeProviders.title",
    descriptionKey: "settings.search.forgeProviders.description",
    sectionKey: "settings.section.sourceControl",
    path: SETTINGS_SOURCE_CONTROL_PATH,
    pageLabelKey: "settings.section.sourceControl",
    keywords: ["source control", "forge", "github", "gitlab", "bitbucket", "git", "pr", "pull requests"],
  }),
  defineExtraNavSearchItem({
    id: "channels-messaging",
    titleKey: "settings.search.messagingChannels.title",
    descriptionKey: "settings.search.messagingChannels.description",
    sectionKey: "settings.section.channels",
    path: SETTINGS_CHANNELS_PATH,
    pageLabelKey: "settings.section.channels",
    keywords: ["channels", "slack", "telegram", "discord", "messaging", "bots", "routing"],
  }),
  defineExtraNavSearchItem({
    id: "page-memory",
    titleKey: "nav.memory",
    descriptionKey: "settings.search.memoryPage.description",
    sectionKey: "settings.group.data",
    path: SETTINGS_MEMORY_PATH,
    pageLabelKey: "nav.memory",
    keywords: ["memory", "notes", "user.md", "memory.md", "sync", "forget", "storage"],
  }),
  defineExtraNavSearchItem({
    id: "page-snap-shot",
    titleKey: "settings.snapshots.title",
    descriptionKey: "settings.search.snapShotPage.description",
    sectionKey: "settings.group.data",
    path: SETTINGS_SNAP_SHOT_PATH,
    pageLabelKey: "settings.section.snapshots",
    keywords: ["snapshot", "snapshots", "screenshot", "screen capture", "shortcut", "accessibility"],
  }),
  defineExtraNavSearchItem({
    id: "snap-shot-shortcut",
    titleKey: "settings.search.snapShotShortcut.title",
    descriptionKey: "settings.search.snapShotShortcut.description",
    sectionKey: "settings.section.snapshots",
    path: SETTINGS_SNAP_SHOT_PATH,
    pageLabelKey: "settings.section.snapshots",
    keywords: ["snapshot", "snapshots", "screenshot", "screen capture", "shortcut", "accessibility", "hotkey"],
  }),
  defineExtraNavSearchItem({
    id: "app-version",
    titleKey: "settings.machines.detailsVersion",
    descriptionKey: "settings.search.appVersion.description",
    sectionKey: "settings.section.about",
    path: SETTINGS_ABOUT_PATH,
    pageLabelKey: "settings.section.about",
    targetId: "app-version",
    keywords: ["about", "version", "build", "commit", "branch"],
  }),
  defineExtraNavSearchItem({
    id: "app-updates",
    titleKey: "settings.about.updatesTitle",
    descriptionKey: "settings.search.appUpdates.description",
    sectionKey: "settings.section.about",
    path: SETTINGS_ABOUT_PATH,
    pageLabelKey: "settings.section.about",
    targetId: "app-updates",
    keywords: ["about", "updates", "automatic updates", "release", "dev build"],
  }),
  defineExtraNavSearchItem({
    id: "open-source-licenses",
    titleKey: "settings.about.openSourceTitle",
    descriptionKey: "settings.about.openSourceDescription",
    sectionKey: "settings.section.about",
    path: SETTINGS_ABOUT_PATH,
    pageLabelKey: "settings.section.about",
    targetId: "open-source-licenses",
    keywords: ["about", "licenses", "open source", "notices", "credits", "dependencies"],
  }),
];

const NAV_SEARCH_ITEMS: ReadonlyArray<NavSearchItem> = [
  ...SETTINGS_SEARCH_ENTRIES,
  ...EXTRA_NAV_SEARCH_ITEMS,
];

const TYPOGRAPHY_ADVANCED_KEY = "goat:typography-advanced";
const RESULTS_LISTBOX_ID = "settings-nav-search-results";

function isAdvancedTypographyTargetId(targetId: string): boolean {
  if (targetId === "prompt-font" || targetId === "terminal-font") return true;
  if (targetId === "font-smoothing" && typeof navigator !== "undefined") {
    return /mac/i.test(navigator.platform ?? "");
  }
  return false;
}

function revealTargetBeforeScroll(targetId: string): void {
  if (!isAdvancedTypographyTargetId(targetId) || typeof window === "undefined") return;
  try {
    window.localStorage.setItem(TYPOGRAPHY_ADVANCED_KEY, "true");
  } catch {
    // Ignore storage failures when expanding advanced typography.
  }
}

function rankNavSearchItem(
  item: NavSearchItem,
  normalizedQuery: string,
  tokens: ReadonlyArray<string>,
): number {
  const title = normalizeSettingsQuery(item.title);
  const section = normalizeSettingsQuery(item.section);
  const pageLabel = normalizeSettingsQuery(item.pageLabel);
  const description = normalizeSettingsQuery(item.description);
  const keywords = item.keywords.map(normalizeSettingsQuery);
  const searchable = [title, section, pageLabel, description, ...keywords];

  if (!tokens.every((token) => searchable.some((field) => field.includes(token)))) {
    return -1;
  }

  if (title === normalizedQuery) return 100;
  if (title.startsWith(normalizedQuery)) return 85;
  if (title.includes(normalizedQuery)) return 70;
  if (tokens.every((token) => title.includes(token))) return 60;
  if (keywords.some((kw) => kw === normalizedQuery)) return 55;
  if (keywords.some((kw) => kw.startsWith(normalizedQuery))) return 45;
  if (section.includes(normalizedQuery) || pageLabel.includes(normalizedQuery)) return 35;
  if (keywords.some((kw) => kw.includes(normalizedQuery))) return 25;
  if (description.includes(normalizedQuery)) return 15;
  return 10;
}

export function searchSettingsNav(query: string): ReadonlyArray<NavSearchItem> {
  const normalized = normalizeSettingsQuery(query);
  if (normalized.length === 0) return [];
  const tokens = normalized.split(" ");
  const macPermissionsOk = permissionsAvailable();
  const ranked: Array<{ readonly item: NavSearchItem; readonly score: number; readonly index: number }> = [];

  for (let index = 0; index < NAV_SEARCH_ITEMS.length; index += 1) {
    const item = NAV_SEARCH_ITEMS[index];
    if (!item) continue;
    if (item.macOnly && !macPermissionsOk) continue;
    const score = rankNavSearchItem(item, normalized, tokens);
    if (score >= 0) ranked.push({ item, score, index });
  }

  ranked.sort((left, right) => right.score - left.score || left.index - right.index);
  return ranked.map((entry) => entry.item);
}

let pendingScrollFrame: number | null = null;

function scheduleTargetScroll(targetId: string, samePage: boolean): void {
  if (typeof window === "undefined") return;
  if (pendingScrollFrame !== null) {
    window.cancelAnimationFrame(pendingScrollFrame);
    pendingScrollFrame = null;
  }
  if (samePage && scrollToSettingsTarget(targetId, { highlight: true })) return;
  let attemptsLeft = 60;
  const tick = () => {
    pendingScrollFrame = null;
    if (scrollToSettingsTarget(targetId, { highlight: true })) return;
    attemptsLeft -= 1;
    if (attemptsLeft > 0) {
      pendingScrollFrame = window.requestAnimationFrame(tick);
    }
  };
  pendingScrollFrame = window.requestAnimationFrame(tick);
}

function sectionIconForPath(targetPath: string): ComponentType<{ size?: number }> {
  return settingsSection(targetPath)?.icon ?? Settings2Icon;
}

export function SettingsNav({ path, onOpen, memoryReviewPending = false }: { path: string; onOpen: (path: string) => void; memoryReviewPending?: boolean }) {
  const locale = useWebLocale();
  const webT = useWebT();
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  // "/" focuses the search, as the board's key hint says (not while typing elsewhere).
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (isImeComposingEvent(e)) return;
      const t = e.target as HTMLElement | null;
      if (e.key !== "/" || e.metaKey || e.ctrlKey || e.altKey || t?.closest("input, textarea, [contenteditable=true]")) return;
      e.preventDefault();
      input.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const isSearching = query.trim().length > 0;
  const results = isSearching ? searchSettingsNav(query) : [];
  const clampedActiveIndex =
    results.length === 0 ? -1 : Math.min(Math.max(activeIndex, 0), results.length - 1);
  const activeResult = clampedActiveIndex >= 0 ? results[clampedActiveIndex] : undefined;

  const groups = SETTINGS_GROUPS.map((g) => ({
    ...g,
    displayLabel: settingsSectionDisplayLabel(g, locale, webT),
    sections: g.sections
      .filter((s) => s.path !== SETTINGS_PERMISSIONS_PATH || permissionsAvailable())
      .map((s) => ({ ...s, displayLabel: settingsSectionDisplayLabel(s, locale, webT) })),
  })).filter((g) => g.sections.length > 0);

  const clearSearch = () => {
    setQuery("");
    setActiveIndex(0);
  };

  const openSearchResult = (item: NavSearchItem) => {
    clearSearch();
    const samePage = item.path === path;
    if (item.targetId) {
      revealTargetBeforeScroll(item.targetId);
    }
    onOpen(item.path);
    if (item.targetId) {
      setV1Location({ pathname: item.path, hash: `#${item.targetId}`, search: {} });
      scheduleTargetScroll(item.targetId, samePage);
    }
  };

  const handleSearchKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (isImeComposingEvent(e)) return;
    if (e.key === "Escape") {
      e.preventDefault();
      clearSearch();
      input.current?.blur();
      return;
    }
    if (!isSearching || results.length === 0) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      const base = clampedActiveIndex >= 0 ? clampedActiveIndex : 0;
      setActiveIndex((base + 1) % results.length);
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      const base = clampedActiveIndex >= 0 ? clampedActiveIndex : 0;
      setActiveIndex((base - 1 + results.length) % results.length);
      return;
    }
    if (e.key === "Enter") {
      const target = activeResult ?? results[0];
      if (!target) return;
      e.preventDefault();
      openSearchResult(target);
    }
  };

  return (
    <nav aria-label={webT("settings.nav.ariaLabel")} data-settings-nav="" style={{ alignSelf: "stretch", backgroundColor: "var(--goat2-sidebar, #F7F7F7)", borderRight: "1px solid var(--goat2-border, #ECECEC)", boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, paddingBottom: 8, paddingInline: 8, paddingTop: 10, width: 256, minHeight: 0, overflow: "auto" }}>
      <label style={{ alignItems: "center", backgroundColor: "var(--goat2-input-bg, #EDEDED)", borderRadius: 8, display: "flex", flexShrink: 0, gap: 8, height: 32, paddingInline: 10 }}>
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="2" /><path d="m20 20-3.5-3.5" stroke={FAINT} strokeWidth="2" strokeLinecap="round" /></svg>
        <input
          ref={input}
          role="combobox"
          aria-label={webT("settings.nav.searchPlaceholder")}
          aria-autocomplete="list"
          aria-expanded={isSearching && results.length > 0}
          aria-controls={isSearching && results.length > 0 ? RESULTS_LISTBOX_ID : undefined}
          aria-activedescendant={activeResult ? `settings-nav-search-result-${activeResult.id}` : undefined}
          placeholder={webT("settings.nav.searchPlaceholder")}
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setActiveIndex(0);
          }}
          onKeyDown={handleSearchKeyDown}
          style={{ all: "unset", flex: 1, minWidth: 0, fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13, lineHeight: "16px", color: INK }}
        />
        {isSearching ? (
          <button
            type="button"
            aria-label={webT("settings.nav.clearSearchAria")}
            onClick={() => {
              clearSearch();
              input.current?.focus();
            }}
            style={{ all: "unset", alignItems: "center", borderRadius: 4, color: FAINT, cursor: "pointer", display: "inline-flex", height: 18, justifyContent: "center", width: 18 }}
          >
            <XIcon size={12} />
          </button>
        ) : (
          <span aria-hidden="true" style={{ border: "1px solid var(--goat2-border-strong, #DADADA)", borderRadius: 4, paddingBlock: 1, paddingInline: 5, ...text(12, FAINT), lineHeight: "14px" }}>/</span>
        )}
      </label>

      {isSearching ? (
        results.length === 0 ? (
          <div role="status" style={{ ...text(12, FAINT), padding: "12px 8px" }}>{webT("settings.nav.noMatches")}</div>
        ) : (
          <div
            id={RESULTS_LISTBOX_ID}
            role="listbox"
            aria-label={webT("settings.nav.resultsAria")}
            style={{ display: "flex", flexDirection: "column", gap: 2, paddingTop: 8 }}
          >
            {results.map((item, index) => {
              const active = index === clampedActiveIndex;
              const Icon = sectionIconForPath(item.path);
              const subtitle =
                item.section !== item.pageLabel && item.title !== item.pageLabel
                  ? `${item.pageLabel} · ${item.section}`
                  : item.pageLabel;
              return (
                <button
                  key={item.id}
                  id={`settings-nav-search-result-${item.id}`}
                  type="button"
                  role="option"
                  aria-selected={active}
                  data-settings-search-result={item.id}
                  tabIndex={-1}
                  onMouseMove={() => setActiveIndex(index)}
                  onClick={() => openSearchResult(item)}
                  style={{
                    all: "unset",
                    boxSizing: "border-box",
                    alignItems: "flex-start",
                    borderRadius: 8,
                    cursor: "pointer",
                    display: "flex",
                    flexShrink: 0,
                    gap: 10,
                    minHeight: 38,
                    padding: "6px 8px",
                    color: active ? INK : "var(--goat2-muted, #5D5D5D)",
                    ...(active ? { backgroundColor: "var(--goat2-row-selected, #EAEAEA)" } : {}),
                  }}
                >
                  <span style={{ alignItems: "center", display: "inline-flex", flexShrink: 0, paddingTop: 1 }}>
                    <Icon size={16} />
                  </span>
                  <span style={{ display: "flex", flex: 1, flexDirection: "column", minWidth: 0, textAlign: "left" }}>
                    <span style={{ fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13, fontWeight: 500, lineHeight: "16px", color: INK, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {item.title}
                    </span>
                    <span style={{ ...text(12, FAINT), lineHeight: "14px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {subtitle}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>
        )
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 1 }}>
          {groups.map((g) => (
            <div key={g.label} role="group" aria-label={g.displayLabel} style={{ display: "flex", flexDirection: "column", gap: 1 }}>
              <div style={{ paddingBottom: 4, paddingInline: 8, paddingTop: 12, ...text(12, FAINT), lineHeight: "16px" }}>{g.displayLabel}</div>
              {g.sections.map((s) => {
                const on = s.path === path;
                const Icon = s.icon;
                return (
                  <button
                    key={s.path}
                    type="button"
                    aria-current={on ? "page" : undefined}
                    data-settings-section={s.path}
                    data-settings-live={s.live ? "true" : "false"}
                    onClick={() => onOpen(s.path)}
                    style={{
                      all: "unset",
                      boxSizing: "border-box",
                      alignItems: "center",
                      borderRadius: 8,
                      display: "flex",
                      flexShrink: 0,
                      gap: 10,
                      height: 30,
                      paddingInline: 8,
                      cursor: "pointer",
                      color: on ? INK : s.live ? "var(--goat2-muted, #5D5D5D)" : FAINT,
                      ...(on ? { backgroundColor: "var(--goat2-row-selected, #EAEAEA)" } : {}),
                    }}
                  >
                    <Icon size={16} />
                    <span
                      style={{
                        flex: 1,
                        minWidth: 0,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                        fontFamily: '"SF Pro", system-ui, sans-serif',
                        fontSize: 13,
                        lineHeight: "16px",
                        color: on ? INK : s.live ? "var(--goat2-ink-secondary, #3C3C3C)" : FAINT,
                        ...(on ? { fontWeight: 500 } : {}),
                      }}
                    >
                      {s.displayLabel}
                    </span>
                    {s.path === SETTINGS_MEMORY_PATH && memoryReviewPending ? (
                      <span
                        data-settings-memory-review=""
                        style={{
                          ...text(12, MUTED, 600),
                          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                          border: "1px solid var(--goat2-border-strong, #DADADA)",
                          borderRadius: 999,
                          flexShrink: 0,
                          padding: "1px 6px",
                        }}
                      >
                        {webT("settings.memory.dreamReview.pendingBadge")}
                      </span>
                    ) : null}
                    {!s.live ? (
                      <span
                        data-settings-planned=""
                        style={{
                          ...text(12, FAINT),
                          border: "1px solid var(--goat2-border-strong, #DADADA)",
                          borderRadius: 4,
                          flexShrink: 0,
                          lineHeight: "14px",
                          paddingInline: 4,
                        }}
                      >
                        {webT("settings.account.plannedBadge")}
                      </span>
                    ) : null}
                  </button>
                );
              })}
            </div>
          ))}
        </div>
      )}
    </nav>
  );
}

