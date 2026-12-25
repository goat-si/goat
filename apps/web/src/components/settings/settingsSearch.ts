// Seam for v1 apps/web/src/components/settings/settingsSearch.ts (goat 916b5ccc1b2): v1's settings search registry
// (1,397 lines across every settings page) is not carried; the provider page's rows keep v1's anchor ids and titles.
import type { KeybindingCommand } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { msg } from "gt-react";
import { webT, type WebTranslationKey } from "../../i18n/index.ts";
import { TYPOGRAPHY_ADVANCED_STORAGE_KEY } from "../../appearanceFonts";
import { writeLocalStorageValue } from "../../hooks/useLocalStorage";
import { normalizeSearchText } from "../../lib/utils";
import {
  certTrustSettingsAvailable,
  isMacSettingsPlatform,
  osPermissionsSettingsAvailable,
} from "../../settings/SettingsMode.tsx";
import { validateSettingsScopeSearch, type SettingsScopeSearch } from "./settingsScope";

// Copied from v1 settingsSearch.ts lines 34–120.
export type SettingsPath =
  | "/settings/memory"
  | "/settings/memory-storage"
  | "/settings/projects"
  | "/settings/projects-git"
  | "/settings/general"
  | "/settings/diagnostics"
  | "/settings/developer"
  | "/settings/appearance"
  | "/settings/computer-use"
  | "/settings/permissions"
  | "/settings/notifications"
  | "/settings/fleet"
  | "/settings/machines"
  | "/settings/devices"
  | "/settings/keybindings"
  | "/settings/snap-shot"
  | "/settings/providers"
  | "/settings/integrations"
  | "/settings/skills-mcp"
  | "/settings/goat-bot"
  | "/settings/bots-channels"
  | "/settings/decision-inbox"
  | "/settings/hub"
  | "/settings/scheduled-tasks"
  | "/settings/source-control"
  | "/settings/storage"
  | "/settings/connections"
  | "/settings/beta"
  | "/settings/archived"
  | "/settings/about"
  | "/settings/security-system";

export type SettingsSearchScope =
  | "environment"
  | "environment-defaults"
  | "project-defaults"
  | "project"
  | "checkout"
  | "connections";

export interface SettingsSearchItem {
  readonly id: string;
  readonly title: string;
  readonly to: SettingsPath;
  readonly targetId?: string;
  readonly searchTerms?: ReadonlyArray<string>;
  readonly scope?: SettingsSearchScope;
  readonly isVisible?: () => boolean;
  readonly desktopOnly?: boolean;
  readonly macOnly?: boolean;
  readonly permissionsOnly?: boolean;
  readonly certTrustOnly?: boolean;
  readonly windowsOnly?: boolean;
  readonly releaseChannelOnly?: boolean;
  readonly cloudOnly?: boolean;
  readonly environmentOnly?: boolean;
  readonly providerSettingsOnly?: boolean;
  readonly macProviderSettingsOnly?: boolean;
  readonly localBackendManagementOnly?: boolean;
  readonly localEnvironmentOnly?: boolean;
  readonly wslAvailableOnly?: boolean;
  readonly managedTunnelOnly?: boolean;
  readonly secondary?: boolean;
  readonly requiresMemory?: boolean;
  readonly requiresThreadAutoSettlement?: boolean;
  readonly requiresDesktopWindowMaterial?: boolean;
}

export interface SettingsSearchAvailability {
  readonly localEnvironmentDisabled?: boolean;
  readonly hasCloudPublicConfig: boolean;
  readonly hasEnvironment: boolean;
  readonly hasProviderSettingsEnvironment: boolean;
  readonly hasMacProviderSettingsEnvironment: boolean;
  readonly canManageLocalBackend: boolean;
  readonly isWslSettingsRowVisible: boolean;
  readonly hasThreadAutoSettlement: boolean;
  readonly hasMemory?: boolean;
  readonly managedTunnelActive?: boolean;
}

// English section names; search matches them in every language.
const SETTINGS_SECTION_LABELS_EN: Readonly<Record<SettingsPath, string>> = {
  "/settings/diagnostics": msg("Diagnostics"),
  "/settings/developer": "Developer",
  "/settings/projects": msg("Project"),
  "/settings/projects-git": "Projects & Git",
  "/settings/general": msg("General"),
  "/settings/appearance": msg("Appearance"),
  "/settings/computer-use": msg("Computer use"),
  "/settings/permissions": msg("Permissions"),
  "/settings/notifications": msg("Notifications"),
  "/settings/fleet": "Fleet",
  "/settings/machines": msg("Machines"),
  "/settings/devices": "Devices",
  "/settings/keybindings": msg("Keybindings"),
  "/settings/snap-shot": msg("SnapShots"),
  "/settings/providers": msg("Providers"),
  "/settings/memory": msg("Memory"),
  "/settings/memory-storage": "Memory & Storage",
  "/settings/integrations": msg("Integrations"),
  "/settings/skills-mcp": "Skills & MCP",
  "/settings/goat-bot": msg("Bots"),
  "/settings/bots-channels": "Bots & Channels",
  "/settings/decision-inbox": msg("Decision Inbox"),
  "/settings/hub": msg("Hub"),
  "/settings/scheduled-tasks": msg("Scheduled tasks"),
  "/settings/source-control": msg("Source control"),
  "/settings/storage": msg("Storage"),
  "/settings/connections": msg("Connections"),
  "/settings/beta": msg("Beta"),
  "/settings/archived": msg("Archived Threads"),
  "/settings/about": msg("About"),
  "/settings/security-system": "Security & System",
};

// Section names as gt-react's m() shows them. GOAT 1's catalog lacks these, so they come from GOAT 2's catalog, read on
// each access so a language switch shows it (m() passes a plain string through unchanged).
const CATALOG_SECTION_KEYS: Readonly<Partial<Record<SettingsPath, WebTranslationKey>>> = {
  "/settings/developer": "settings.section.developer",
  "/settings/projects-git": "settings.section.projectsGit",
  "/settings/memory-storage": "settings.section.memoryStorage",
  "/settings/skills-mcp": "settings.section.skillsMcp",
  "/settings/bots-channels": "settings.section.botsChannels",
  "/settings/security-system": "settings.section.securitySystem",
};
export const SETTINGS_SECTION_LABELS: Readonly<Record<SettingsPath, string>> = Object.defineProperties(
  { ...SETTINGS_SECTION_LABELS_EN },
  Object.fromEntries(
    Object.entries(CATALOG_SECTION_KEYS).map(([path, key]) => [path, { enumerable: true, get: () => webT(key) }]),
  ),
);

// Plain registry titles GOAT 1's catalog lacks, by their English text. They show from GOAT 2's catalog, read on each
// access (m() passes the shown text through), and search keeps matching the English.
const CATALOG_TITLE_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  "Math rendering": "settings.general.reading.mathTitle",
  "Privacy mask": "settings.general.reading.privacyMaskTitle",
  "Panel animation speed": "settings.general.reading.animationTitle",
  "Collapse diff files by default": "settings.general.diff.collapsedTitle",
  "Ignore whitespace in diffs": "settings.general.diff.whitespaceTitle",
  "Hide test files in diffs": "settings.general.diff.hideTestsTitle",
  "Project sort order": "settings.general.sidebar.projectSortTitle",
  "Thread sort order": "settings.general.sidebar.threadSortTitle",
  "Address bar search engine": "settings.general.browser.searchEngineTitle",
  "Browser recording": "settings.search.browserRecording.title",
  "Source Control": "settings.section.sourceControl",
  "Skills & MCP": "settings.section.skillsMcp",
  Shortcuts: "settings.section.shortcuts",
  Developer: "settings.section.developer",
  Fleet: "settings.section.fleet",
  Devices: "settings.section.devices",
  Updates: "settings.about.updatesTitle",
  "Trusted local HTTPS certificates": "settings.certTrust.title",
};

const ENGLISH_TITLES = new WeakMap<object, string>();

/** The English title search matches, also while the entry shows another language. */
function englishTitle(item: { readonly title: string }): string {
  return ENGLISH_TITLES.get(item) ?? item.title;
}

/** An entry whose title (and, outside English, its English title as a search term) is read from GOAT 2's catalog. */
function withCatalogTitle<Item extends { readonly title: string; readonly searchTerms?: ReadonlyArray<string> }>(
  item: Item,
): Item {
  if (ENGLISH_TITLES.has(item)) return item;
  const key = CATALOG_TITLE_KEYS[item.title];
  if (key === undefined) return item;
  const english = item.title;
  const terms = item.searchTerms;
  const shown = Object.defineProperties({ ...item }, {
    title: { enumerable: true, get: () => webT(key) },
    searchTerms: {
      enumerable: true,
      get: () => (webT(key) === english ? terms : [english, ...(terms ?? [])]),
    },
  });
  ENGLISH_TITLES.set(shown, english);
  return shown;
}

const PROVIDER_ROWS = {
  providers: { id: "providers", title: "Providers" },
} as const;

// P5-N: the Thread notifications row (v1 settingsSearch.ts:531-536), routed to live /settings/notifications.
const NOTIFICATION_ROWS = {
  "thread-notifications": { id: "thread-notifications", title: "Thread notifications" },
} as const;

// v1 settingsSearchBetaItems.ts:18-25: the tool-call visibility row's anchor id and title (P3-R).
const TIMELINE_ROWS = {
  "tool-call-visibility": { id: "tool-call-visibility", title: msg("Tool calls in chat") },
} as const;

// #6C: v1 settingsSearch.ts:339-374 typography row anchor ids and titles.
const TYPOGRAPHY_ROWS = {
  "interface-font": { id: "interface-font", title: msg("Interface font") },
  "prompt-font": { id: "prompt-font", title: msg("Prompt font") },
  "code-font": { id: "code-font", title: msg("Code font") },
  "terminal-font": { id: "terminal-font", title: msg("Terminal font") },
  "font-smoothing": { id: "font-smoothing", title: msg("Font smoothing") },
  "word-wrap": { id: "word-wrap", title: msg("Word wrap") },
} as const;

// W6-W4: Settings › Shortcuts (KeybindingsSettingsPanel) anchor & title.
const KEYBINDINGS_ROWS = {
  keybindings: { id: "keybindings", title: msg("Keybindings") },
} as const;

// W8: Settings › Storage (StorageSettingsScreen) row anchor ids & titles (v1 settingsSearch.ts:210-250).
const STORAGE_ROWS = {
  "storage-worktrees": { id: "storage-worktrees", title: msg("Worktree cleanup") },
  "storage-worktrees-location": { id: "storage-worktrees-location", title: msg("Worktree location") },
  "storage-artifacts": { id: "storage-artifacts", title: msg("Artifacts and logs") },
  "storage-delete-now": { id: "storage-delete-now", title: msg("Delete now") },
} as const;

export function keybindingSearchAnchorId<Command extends KeybindingCommand>(command: Command) {
  return `keybinding-${command}` as const;
}

export type SettingsSearchItemId =
  | keyof typeof PROVIDER_ROWS
  | keyof typeof NOTIFICATION_ROWS
  | keyof typeof TIMELINE_ROWS
  | keyof typeof TYPOGRAPHY_ROWS
  | keyof typeof KEYBINDINGS_ROWS
  | keyof typeof STORAGE_ROWS
  | (string & {});

export function searchableSetting(id: SettingsSearchItemId): { readonly id: string; readonly title: string } {
  const row = ({
    ...PROVIDER_ROWS,
    ...NOTIFICATION_ROWS,
    ...TIMELINE_ROWS,
    ...TYPOGRAPHY_ROWS,
    ...KEYBINDINGS_ROWS,
    ...STORAGE_ROWS,
  } as Record<string, { id: string; title: string }>)[id];
  return row === undefined ? { id, title: id } : withCatalogTitle(row);
}

// The seam indexes the row exposed to the provider settings page.
export const PROVIDER_SEARCH_ITEMS: ReadonlyArray<SettingsSearchItem> = Object.values(PROVIDER_ROWS).map(
  (row) => withCatalogTitle({
    ...row,
    to: "/settings/providers" as const,
    searchTerms: ["agents cli codex claude cursor grok fx opencode antigravity google sign in sign out install subscription instances authentication api key models configuration binary path config directory codex_home shadow home endpoint arguments environment variables display name accent color custom favorite hidden auto compact native sessions import resume", "opencodex home model route connect to home"],
  }),
);

// Live GOAT 2 settings pages indexed for CommandPalette settings search (G20).
export const LIVE_SETTINGS_SEARCH_ITEMS: ReadonlyArray<SettingsSearchItem> = ([
  ...PROVIDER_SEARCH_ITEMS,
  // v1 settingsSearchUpdatesItems.ts:29 @ 916b5ccc1b2.
  { id: "keep-awake-while-agents-work", title: "Keep awake while agents work", to: "/settings/general", targetId: "keep-awake-while-agents-work", searchTerms: ["sleep", "inhibit", "caffeinate", "idle"] },
  { id: "general-tool-call-visibility", title: "Tool calls in chat", to: "/settings/general", targetId: "tool-call-visibility", searchTerms: ["tools", "timeline", "zen", "hide successful", "chat"] },
  { id: "general-language", title: "Language", to: "/settings/general", targetId: "language", searchTerms: ["locale", "i18n", "translation"] },
  { id: "general-time-format", title: "Time format", to: "/settings/general", targetId: "time-format", searchTerms: ["clock", "12-hour", "24-hour", "timestamp"] },
  { id: "general-math-rendering", title: "Math rendering", to: "/settings/general", targetId: "math-rendering", searchTerms: ["latex", "katex", "equations", "formulas", "markdown"] },
  { id: "general-privacy-mask", title: "Privacy mask", to: "/settings/general", targetId: "privacy-mask", searchTerms: ["privacy", "mask", "screen share", "redact", "hide", "blur", "sensitive", "presentation", "화면 공유"] },
  { id: "general-screen-reader-announcements", title: "Screen reader announcements", to: "/settings/general", targetId: "screen-reader-announcements", searchTerms: ["accessibility", "a11y", "aria", "voiceover"] },
  { id: "general-panel-animation-speed", title: "Panel animation speed", to: "/settings/general", targetId: "panel-animation-speed", searchTerms: ["drawer", "slide", "motion", "transition", "duration"] },
  { id: "general-diff-layout", title: "Diff layout", to: "/settings/general", targetId: "diff-layout", searchTerms: ["diff", "stacked", "unified", "split", "side by side", "code review"] },
  { id: "general-diff-files-collapsed", title: "Collapse diff files by default", to: "/settings/general", targetId: "diff-files-collapsed", searchTerms: ["diff", "collapse", "expand", "files"] },
  { id: "general-diff-ignore-whitespace", title: "Ignore whitespace in diffs", to: "/settings/general", targetId: "diff-ignore-whitespace", searchTerms: ["diff", "whitespace", "indentation"] },
  { id: "general-diff-hide-test-files", title: "Hide test files in diffs", to: "/settings/general", targetId: "diff-hide-test-files", searchTerms: ["diff", "tests", "spec", "filter"] },
  { id: "general-sidebar-project-grouping", title: "Project grouping", to: "/settings/general", targetId: "sidebar-project-grouping", searchTerms: ["sidebar", "command palette", "repository", "grouping"] },
  { id: "general-sidebar-project-sort", title: "Project sort order", to: "/settings/general", targetId: "sidebar-project-sort", searchTerms: ["sidebar", "command palette", "sort", "projects"] },
  { id: "general-sidebar-thread-sort", title: "Thread sort order", to: "/settings/general", targetId: "sidebar-thread-sort", searchTerms: ["sidebar", "command palette", "sort", "threads"] },
  { id: "general-browser-link-target", title: "Open links in", to: "/settings/general", targetId: "browser-link-target", searchTerms: ["browser", "links", "system", "built-in", "url"] },
  { id: "general-browser-search-engine", title: "Address bar search engine", to: "/settings/general", targetId: "browser-search-engine", searchTerms: ["browser", "search", "duckduckgo", "google", "kagi", "custom"] },
  { id: "general-browser-default-zoom", title: "Default browser zoom", to: "/settings/general", targetId: "browser-default-zoom", searchTerms: ["browser", "zoom", "scale", "webview"] },
  { id: "general-browser-default-appearance", title: "Default browser appearance", to: "/settings/general", targetId: "browser-default-appearance", searchTerms: ["browser", "theme", "light", "dark", "color scheme"] },
  { id: "general-browser-recording", title: "Browser recording", to: "/settings/general", targetId: "browser-recording-fps", searchTerms: ["recording", "fps", "frame rate", "key presses", "mouse clicks"] },
  { id: "general-start-from-origin", title: "Start new worktrees from remote by default", to: "/settings/projects-git", targetId: "source-control", searchTerms: ["worktree", "git", "origin", "remote", "branch"] },
  { id: "general-snooze-options", title: "Snooze options", to: "/settings/general", targetId: "snooze-options", searchTerms: ["snooze", "presets", "remind", "later", "schedule"] },
  { id: "general-text-generation-model", title: "Text generation model", to: "/settings/general", targetId: "text-generation-model", searchTerms: ["title", "model", "thread title", "background"] },
  { id: "general-thread-title-instructions", title: "Thread title instructions", to: "/settings/general", targetId: "thread-title-instructions", searchTerms: ["title", "prompt", "instructions"] },
  { id: "general-confirmations", title: "Confirmations", to: "/settings/general", targetId: "confirmations", searchTerms: ["confirm", "unpin", "archive", "delete", "side chat", "quit"] },
  {
    id: "general",
    title: "General",
    to: "/settings/general",
    searchTerms: ["general", "defaults", "composer", "snooze", "display", "diff", "sidebar", "browser", "links", "model", "text generation", "confirmations"],
  },
  // v1 settingsSearch.ts:911-917 @ 916b5ccc1b2; the GOAT 2 sidebar calls this Source Control.
  { id: "source-control", title: "Source Control", to: "/settings/source-control", searchTerms: ["git", "forge", "pull requests"] },
  {
    id: "appearance",
    title: "Appearance",
    to: "/settings/appearance",
    searchTerms: ["appearance", "theme", "dark", "light", "system", "contrast", "diff colors", "typography", "font", "motion"],
  },
  {
    ...TYPOGRAPHY_ROWS["interface-font"],
    to: "/settings/appearance",
    targetId: "interface-font",
    searchTerms: ["typography", "font", "family", "size", "system", "sans", "ui"],
  },
  {
    ...TYPOGRAPHY_ROWS["prompt-font"],
    to: "/settings/appearance",
    targetId: "prompt-font",
    searchTerms: ["typography", "font", "family", "size", "composer", "input", "prompt"],
  },
  {
    ...TYPOGRAPHY_ROWS["code-font"],
    to: "/settings/appearance",
    targetId: "code-font",
    searchTerms: ["typography", "font", "family", "size", "monospace", "code blocks", "diffs", "file previews"],
  },
  {
    ...TYPOGRAPHY_ROWS["terminal-font"],
    to: "/settings/appearance",
    targetId: "terminal-font",
    searchTerms: ["typography", "font", "family", "size", "monospace", "terminal", "output"],
  },
  {
    ...TYPOGRAPHY_ROWS["font-smoothing"],
    to: "/settings/appearance",
    targetId: "font-smoothing",
    macOnly: true,
    searchTerms: ["typography", "font", "text", "grayscale", "anti aliasing", "antialiasing", "macos", "thin"],
  },
  {
    ...TYPOGRAPHY_ROWS["word-wrap"],
    to: "/settings/appearance",
    targetId: "word-wrap",
    searchTerms: ["typography", "long lines", "code blocks", "diffs", "file previews", "soft wrap"],
  },
  {
    id: "computer-use",
    title: "Computer use",
    to: "/settings/computer-use",
    searchTerms: ["computer use", "cua", "desktop", "helper", "allowed apps", "screen", "automation"],
  },
  {
    id: "permissions",
    title: "Permissions",
    to: "/settings/permissions",
    permissionsOnly: true,
    searchTerms: ["permissions", "macos", "windows", "linux", "권한", "accessibility", "screen recording", "notifications", "automation", "input monitoring", "full disk access", "microphone", "system settings", "tcc"],
  },
  {
    id: "cert-trust",
    title: "Trusted local HTTPS certificates",
    to: "/settings/security-system",
    targetId: "certificates",
    certTrustOnly: true,
    searchTerms: ["certificate", "certificates", "https", "ssl", "tls", "self-signed", "localhost", "인증서"],
  },
  {
    id: "goat-bot",
    title: "Bots",
    to: "/settings/goat-bot",
    searchTerms: ["goat bot", "bot", "bots", "assistant", "model", "purpose"],
  },
  {
    id: "projects",
    title: "Projects",
    to: "/settings/projects",
    searchTerms: ["projects", "workspace", "scripts", "default model"],
  },
  {
    id: "storage",
    title: "Storage",
    to: "/settings/storage",
    searchTerms: [
      "storage",
      "open storage settings",
      "disk",
      "disk usage",
      "worktrees",
      "worktree cleanup",
      "snapshots",
      "cleanup",
      "retention",
      "delete now",
    ],
  },
  {
    ...STORAGE_ROWS["storage-worktrees"],
    to: "/settings/storage",
    targetId: "storage-worktrees",
    searchTerms: [
      "disk storage automatic delete deleted archived threads old inactive merged settled unchanged worktrees retention days snapshots preview",
    ],
  },
  {
    ...STORAGE_ROWS["storage-worktrees-location"],
    to: "/settings/storage",
    targetId: "storage-worktrees-location",
    searchTerms: ["worktree location folder directory path drive external disk"],
  },
  {
    ...STORAGE_ROWS["storage-artifacts"],
    to: "/settings/storage",
    targetId: "storage-artifacts",
    searchTerms: [
      "disk storage delete old browser artifacts screenshots captures rotated logs cleanup retention",
    ],
  },
  {
    ...STORAGE_ROWS["storage-delete-now"],
    to: "/settings/storage",
    searchTerms: ["storage cleanup run now results report removed kept failed"],
  },
  {
    id: "integrations",
    title: "Skills & MCP",
    to: "/settings/integrations",
    searchTerms: ["integrations", "skills", "mcp", "servers", "tools"],
  },
  {
    id: "notifications",
    title: "Notifications",
    to: "/settings/notifications",
    searchTerms: ["notifications", "alerts", "sound", "dock badge"],
  },
  {
    id: "keybindings",
    title: "Shortcuts",
    to: "/settings/keybindings",
    searchTerms: ["shortcuts", "keybindings", "keyboard", "hotkeys", "commands", "bindings"],
  },
  {
    ...NOTIFICATION_ROWS["thread-notifications"],
    to: "/settings/notifications",
    targetId: "thread-notifications",
    searchTerms: ["thread notifications", "notifications", "alerts", "sound", "dock badge", "completed", "needs you"],
  },
  {
    id: "fleet",
    title: "Fleet",
    to: "/settings/fleet",
    searchTerms: ["fleet", "cluster", "topology", "network", "routing", "tailscale", "analysis", "control center"],
  },
  {
    id: "machines",
    title: "Machines",
    to: "/settings/machines",
    searchTerms: ["machines", "connections", "fleet", "remote", "home", "relay"],
  },
  {
    id: "devices",
    title: "Devices",
    to: "/settings/devices",
    searchTerms: ["devices", "simulator", "iphone", "ios", "android", "pairing", "phone", "qr", "agent device access", "폰", "휴대폰"],
  },
  {
    id: "memory",
    title: "Memory",
    to: "/settings/memory",
    searchTerms: ["memory", "notes", "user.md", "memory.md", "sync", "forget", "storage"],
  },
  {
    id: "archived",
    title: "Archived Threads",
    to: "/settings/archived",
    searchTerms: ["archived", "threads", "restore", "unarchive"],
  },
  {
    id: "snap-shot",
    title: "SnapShots",
    to: "/settings/snap-shot",
    searchTerms: ["snapshot", "snapshots", "screenshot", "screen capture", "shortcut", "screen recording", "accessibility"],
  },
  {
    id: "developer",
    title: "Developer",
    to: "/settings/developer",
    searchTerms: [
      "developer",
      "diagnostics",
      "connection",
      "host",
      "runtime",
      "build",
      "commit",
      "outbox",
      "providers",
      "health",
      "telemetry",
      "json",
      "snapshot",
      "debug",
    ],
  },
  {
    id: "about",
    title: "About",
    to: "/settings/about",
    targetId: "about",
    searchTerms: ["about", "version", "updates", "build", "licenses", "open source", "icons", "credits"],
  },
  {
    id: "app-version",
    title: "Version",
    to: "/settings/about",
    targetId: "app-version",
    searchTerms: ["about", "version", "build", "commit", "branch"],
  },
  {
    id: "app-updates",
    title: "Updates",
    to: "/settings/about",
    targetId: "app-updates",
    searchTerms: ["about", "updates", "automatic updates", "release", "dev build"],
  },
  {
    id: "open-source-licenses",
    title: "Open source licenses",
    to: "/settings/about",
    targetId: "open-source-licenses",
    searchTerms: ["about", "licenses", "open source", "notices", "credits", "dependencies"],
  },
] satisfies ReadonlyArray<SettingsSearchItem>).map((item) => withCatalogTitle(item));

// Each restriction is the condition its row renders under, so no result opens a row that is not there.
export function settingsForThisPlatform(items: ReadonlyArray<SettingsSearchItem>): ReadonlyArray<SettingsSearchItem> {
  return items.filter(
    (item) =>
      (!item.macOnly || isMacSettingsPlatform()) &&
      (!item.permissionsOnly || osPermissionsSettingsAvailable()) &&
      (!item.certTrustOnly || certTrustSettingsAvailable()) &&
      (item.isVisible?.() ?? true),
  );
}

function titleMatchRank(title: string, query: string, queryTokens: ReadonlyArray<string>): number {
  if (title === query) return 5;
  if (title.startsWith(query)) return 4;
  if (title.includes(query)) return 3;
  return queryTokens.every((token) => title.includes(token)) ? 2 : 0;
}

export function searchSettings(
  query: string,
  items: ReadonlyArray<SettingsSearchItem> = PROVIDER_SEARCH_ITEMS,
  translate: (message: string) => string = (message) => message,
): ReadonlyArray<SettingsSearchItem> {
  const normalizedQuery = normalizeSearchText(query);
  if (normalizedQuery.length === 0) return [];
  const queryTokens = normalizedQuery.split(" ");
  return settingsForThisPlatform(items)
    .flatMap((item, index) => {
      const title = normalizeSearchText(englishTitle(item));
      const displayedTitle = normalizeSearchText(translate(item.title));
      const fields = [
        title,
        normalizeSearchText(SETTINGS_SECTION_LABELS_EN[item.to]),
        displayedTitle,
        normalizeSearchText(translate(SETTINGS_SECTION_LABELS[item.to])),
        ...(item.searchTerms ?? []).map(normalizeSearchText),
        ...(item.searchTerms ?? []).map((term) => normalizeSearchText(translate(term))),
      ];
      if (!queryTokens.every((token) => fields.some((field) => field.includes(token)))) return [];
      const rank = Math.max(
        titleMatchRank(title, normalizedQuery, queryTokens),
        titleMatchRank(displayedTitle, normalizedQuery, queryTokens),
        fields.some((field) => field.includes(normalizedQuery)) ? 1 : 0,
      );
      return [{ item, index, rank }];
    })
    .toSorted(
      (left, right) =>
        Number(left.item.secondary ?? false) - Number(right.item.secondary ?? false) ||
        right.rank - left.rank ||
        left.index - right.index,
    )
    .map(({ item }) => item);
}

// Font smoothing only renders on macOS, so a search jump to it elsewhere
// must not flip the section - the target would never mount to be scrolled to.
const ADVANCED_TYPOGRAPHY_TARGET_IDS: ReadonlySet<string> = new Set([
  "prompt-font",
  "terminal-font",
  ...(isMacSettingsPlatform() ? ["font-smoothing"] : []),
]);

export function isAdvancedTypographyTarget(targetId: string): boolean {
  return ADVANCED_TYPOGRAPHY_TARGET_IDS.has(targetId);
}

/**
 * Opens the persisted section a search result lives in before jumping to it, so
 * its row is mounted to scroll to. The terminal reads the same flag, so it must
 * stay on after the jump.
 */
export function revealSettingsSearchTarget(targetId: string): void {
  if (isAdvancedTypographyTarget(targetId)) {
    writeLocalStorageValue(TYPOGRAPHY_ADVANCED_STORAGE_KEY, true, false, Schema.Boolean);
  }
}
