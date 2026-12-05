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
import { useWebLocale, useWebT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";

export interface SettingsSection {
  path: string;
  label: string;
  labelKey?: WebTranslationKey;
  labelKo?: string;
  icon: ComponentType<{ size?: number }>;
  live: boolean;
}
export interface SettingsGroup {
  label: string;
  labelKey?: WebTranslationKey;
  labelKo?: string;
  sections: ReadonlyArray<SettingsSection>;
}

export function settingsSectionDisplayLabel(
  item: { readonly label: string; readonly labelKey?: WebTranslationKey; readonly labelKo?: string },
  locale: WebLocale,
  translate: (key: WebTranslationKey) => string,
): string {
  if (item.labelKey) return translate(item.labelKey);
  if (locale === "ko" && item.labelKo) return item.labelKo;
  return item.label;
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

// Individual settings rows beyond GENERAL_SETTINGS_SEARCH_ENTRIES so sidebar search finds Typography, Storage, About,
// Notifications, Providers, and Memory directly (mirroring v1 settingsSearch.ts).
const EXTRA_NAV_SEARCH_ITEMS: ReadonlyArray<NavSearchItem> = [
  {
    id: "account-profile",
    title: "Account",
    description: "View your GOAT account status, sign in or out, and check linked machines.",
    section: "General",
    path: SETTINGS_ACCOUNT_PATH,
    pageLabel: "Account",
    keywords: ["account", "sign in", "sign out", "login", "logout", "local", "profile", "plan", "devices"],
  },
  {
    id: "interface-font",
    title: "Interface font",
    description: "Font family and size for menus, chat prose, and panels.",
    section: "Typography",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabel: "Appearance",
    targetId: "interface-font",
    keywords: ["typography", "font", "family", "size", "system", "sans", "ui"],
  },
  {
    id: "prompt-font",
    title: "Prompt font",
    description: "Font family and size for the message composer.",
    section: "Typography",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabel: "Appearance",
    targetId: "prompt-font",
    keywords: ["typography", "font", "family", "size", "composer", "input", "prompt"],
  },
  {
    id: "code-font",
    title: "Code font",
    description: "Monospace font family and size for code blocks, diffs, and file previews.",
    section: "Typography",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabel: "Appearance",
    targetId: "code-font",
    keywords: ["typography", "font", "family", "size", "monospace", "code blocks", "diffs", "file previews"],
  },
  {
    id: "terminal-font",
    title: "Terminal font",
    description: "Monospace font family and size for embedded terminal output.",
    section: "Typography",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabel: "Appearance",
    targetId: "terminal-font",
    keywords: ["typography", "font", "family", "size", "monospace", "terminal", "output"],
  },
  {
    id: "font-smoothing",
    title: "Font smoothing",
    description: "Text grayscale antialiasing preference on macOS.",
    section: "Typography",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabel: "Appearance",
    targetId: "font-smoothing",
    keywords: ["typography", "font", "text", "grayscale", "anti aliasing", "antialiasing", "macos", "thin"],
  },
  {
    id: "word-wrap",
    title: "Word wrap",
    description: "Wrap long lines in code blocks, diffs, and file previews.",
    section: "Typography",
    path: SETTINGS_APPEARANCE_PATH,
    pageLabel: "Appearance",
    targetId: "word-wrap",
    keywords: ["typography", "wrap", "soft wrap", "long lines", "code blocks", "diffs"],
  },
  {
    id: "provider-health-interval",
    title: "Provider health checks",
    description: "Background refresh interval for provider availability, auth state, and models.",
    section: "Providers",
    path: SETTINGS_PROVIDERS_PATH,
    pageLabel: "Providers",
    targetId: "provider-health-interval",
    keywords: ["refresh", "availability", "versions", "auth", "models", "background", "probes", "interval"],
  },
  {
    id: "thread-notifications",
    title: "Thread notifications",
    description: "Desktop alerts, sounds, and dock badges when threads complete or need input.",
    section: "Notifications",
    path: "/settings/notifications",
    pageLabel: "Notifications",
    targetId: "thread-notifications",
    keywords: ["notifications", "alerts", "sound", "dock badge", "completed", "needs you"],
  },
  {
    id: "voice-dictation",
    title: "Voice & dictation",
    description: "Local speech engine status, installed speech models, input language, and push-to-talk shortcut.",
    section: "Voice",
    path: SETTINGS_VOICE_PATH,
    pageLabel: "Voice",
    keywords: ["voice", "dictation", "speech", "microphone", "mic", "transcribe", "push to talk", "models"],
  },
  {
    id: "storage-worktrees",
    title: "Worktree cleanup",
    description: "Automatic retention and cleanup for inactive or archived thread worktrees.",
    section: "Storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabel: "Storage",
    targetId: "storage-worktrees",
    keywords: ["worktree", "worktrees", "cleanup", "retention", "disk", "storage", "snapshots"],
  },
  {
    id: "storage-worktrees-location",
    title: "Worktree location",
    description: "Folder path where thread worktrees are stored.",
    section: "Storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabel: "Storage",
    targetId: "storage-worktrees-location",
    keywords: ["worktree", "location", "folder", "directory", "path", "drive", "disk"],
  },
  {
    id: "storage-worktree-keep-when",
    title: "Keep worktrees with local changes",
    description: "Protect worktrees with uncommitted changes from automatic cleanup.",
    section: "Storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabel: "Storage",
    targetId: "storage-worktree-keep-when",
    keywords: ["worktree", "local changes", "uncommitted", "keep", "cleanup"],
  },
  {
    id: "storage-artifacts",
    title: "Artifacts and logs",
    description: "Retention for browser captures, screenshots, and rotated logs.",
    section: "Storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabel: "Storage",
    targetId: "storage-artifacts",
    keywords: ["artifacts", "logs", "screenshots", "captures", "cleanup", "retention", "disk"],
  },
  {
    id: "storage-delete-now",
    title: "Delete now",
    description: "Run storage cleanup immediately and inspect the report.",
    section: "Storage",
    path: SETTINGS_STORAGE_PATH,
    pageLabel: "Storage",
    targetId: "storage-delete-now",
    keywords: ["cleanup", "delete now", "run now", "storage", "disk"],
  },
  {
    id: "machines-home",
    title: "Home & fleet voters",
    description: "Inspect host-reported Home machine and fleet quorum status.",
    section: "Machines",
    path: "/settings/machines",
    pageLabel: "Machines",
    targetId: "machines-home",
    keywords: ["machines", "home", "voters", "quorum", "fleet", "sync"],
  },
  {
    id: "machines-relay",
    title: "Relay transfer",
    description: "Inspect host-reported metered relay traffic and per-machine transfer breakdown.",
    section: "Machines",
    path: "/settings/machines",
    pageLabel: "Machines",
    targetId: "machines-relay",
    keywords: ["machines", "relay", "transfer", "bandwidth", "quota", "fleet"],
  },
  {
    id: "source-control-forge",
    title: "Forge providers",
    description: "Inspect GitHub, GitLab, and Git CLI discovery and authentication status.",
    section: "Source Control",
    path: SETTINGS_SOURCE_CONTROL_PATH,
    pageLabel: "Source Control",
    keywords: ["source control", "forge", "github", "gitlab", "bitbucket", "git", "pr", "pull requests"],
  },
  {
    id: "channels-messaging",
    title: "Slack, Telegram & Discord",
    description: "View messaging channel availability and connection status.",
    section: "Channels",
    path: SETTINGS_CHANNELS_PATH,
    pageLabel: "Channels",
    keywords: ["channels", "slack", "telegram", "discord", "messaging", "bots", "routing"],
  },
  {
    id: "page-memory",
    title: "Memory",
    description: "Browse and edit memory files, storage budget, and multi-device sync status.",
    section: "Data",
    path: SETTINGS_MEMORY_PATH,
    pageLabel: "Memory",
    keywords: ["memory", "notes", "user.md", "memory.md", "sync", "forget", "storage"],
  },
  {
    id: "page-snap-shot",
    title: "SnapShots",
    description: "Configure screen capture shortcut, Screen Recording permissions, and active-window context.",
    section: "Data",
    path: SETTINGS_SNAP_SHOT_PATH,
    pageLabel: "Snapshots",
    keywords: ["snapshot", "snapshots", "screenshot", "screen capture", "shortcut", "accessibility"],
  },
  {
    id: "snap-shot-shortcut",
    title: "SnapShot global shortcut",
    description: "Customize the macOS global shortcut and capture mode for taking screen snapshots.",
    section: "Snapshots",
    path: SETTINGS_SNAP_SHOT_PATH,
    pageLabel: "Snapshots",
    keywords: ["snapshot", "snapshots", "screenshot", "screen capture", "shortcut", "accessibility", "hotkey"],
  },
  {
    id: "app-version",
    title: "Version",
    description: "Current build commit, branch, and build timestamp.",
    section: "About",
    path: SETTINGS_ABOUT_PATH,
    pageLabel: "About",
    targetId: "app-version",
    keywords: ["about", "version", "build", "commit", "branch"],
  },
  {
    id: "app-updates",
    title: "Updates",
    description: "Automatic update availability for this build.",
    section: "About",
    path: SETTINGS_ABOUT_PATH,
    pageLabel: "About",
    targetId: "app-updates",
    keywords: ["about", "updates", "automatic updates", "release", "dev build"],
  },
  {
    id: "open-source-licenses",
    title: "Open source licenses",
    description: "Notices for dependencies, assets, and optional tools used by GOAT.",
    section: "About",
    path: SETTINGS_ABOUT_PATH,
    pageLabel: "About",
    targetId: "open-source-licenses",
    keywords: ["about", "licenses", "open source", "notices", "credits", "dependencies"],
  },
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
                        Planned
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

