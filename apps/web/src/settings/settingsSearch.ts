// Standalone keyword search index and ranking helpers for GOAT 2 Settings.
// Powers in-page search & quick-jump on Settings › General and is decoupled from SettingsNav.tsx
// so navigation sidebar search can adopt the same keyword index cleanly.
// Titles, descriptions, sections and page labels come from the GOAT 2 catalog; keywords stay English extra terms.
import { t, type WebTranslationKey } from "../i18n/index.ts";
import {
  compactSearchValue,
  normalizeSettingsQuery,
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
  readonly macOnly?: boolean;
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
  readonly macOnly?: boolean;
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
  defineSettingsSearchEntry({
    id: "general-import-from-dev",
    titleKey: "devImport.rowTitle",
    descriptionKey: "settings.search.importFromDev.description",
    sectionKey: "settings.group.general",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "import-from-dev",
    scope: "host",
    keywords: ["import", "dev", "nightly", "migrate", "providers", "projects", "setup scripts"],
  }),

  // Reading & accessibility
  defineSettingsSearchEntry({
    id: "general-math-rendering",
    titleKey: "settings.general.reading.mathTitle",
    descriptionKey: "settings.search.mathRendering.description",
    sectionKey: "settings.general.reading.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "math-rendering",
    scope: "device",
    keywords: ["latex", "katex", "equations", "formulas", "markdown", "display", "reading"],
  }),
  defineSettingsSearchEntry({
    id: "general-screen-reader-announcements",
    titleKey: "settings.general.reading.announcementsTitle",
    descriptionKey: "settings.search.screenReaderAnnouncements.description",
    sectionKey: "settings.general.reading.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "screen-reader-announcements",
    scope: "device",
    keywords: ["accessibility", "a11y", "aria", "voiceover", "nvda", "announcements", "status", "messages"],
  }),
  defineSettingsSearchEntry({
    id: "general-panel-animation-speed",
    titleKey: "settings.general.reading.animationTitle",
    descriptionKey: "settings.search.panelAnimationSpeed.description",
    sectionKey: "settings.general.reading.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "panel-animation-speed",
    scope: "device",
    keywords: ["animation", "motion", "drawer", "panel", "slide", "instant", "duration", "ms"],
  }),

  // Diff
  defineSettingsSearchEntry({
    id: "general-diff-layout",
    titleKey: "settings.general.diff.layoutTitle",
    descriptionKey: "settings.search.diffLayout.description",
    sectionKey: "settings.general.diff.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "diff-layout",
    scope: "device",
    keywords: ["diff", "stacked", "unified", "split", "side by side", "changes", "code review"],
  }),
  defineSettingsSearchEntry({
    id: "general-diff-files-collapsed",
    titleKey: "settings.general.diff.collapsedTitle",
    descriptionKey: "settings.search.diffFilesCollapsed.description",
    sectionKey: "settings.general.diff.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "diff-files-collapsed",
    scope: "device",
    keywords: ["diff", "collapse", "expand", "files", "fold", "changes"],
  }),
  defineSettingsSearchEntry({
    id: "general-diff-ignore-whitespace",
    titleKey: "settings.general.diff.whitespaceTitle",
    descriptionKey: "settings.general.diff.whitespaceDescription",
    sectionKey: "settings.general.diff.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "diff-ignore-whitespace",
    scope: "device",
    keywords: ["diff", "whitespace", "indentation", "spaces", "tabs", "changes"],
  }),
  defineSettingsSearchEntry({
    id: "general-diff-hide-test-files",
    titleKey: "settings.general.diff.hideTestsTitle",
    descriptionKey: "settings.search.diffHideTestFiles.description",
    sectionKey: "settings.general.diff.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "diff-hide-test-files",
    scope: "device",
    keywords: ["diff", "tests", "spec", "filter", "hide", "changes"],
  }),

  // Sidebar & navigation
  defineSettingsSearchEntry({
    id: "general-sidebar-project-grouping",
    titleKey: "settings.general.sidebar.groupingTitle",
    descriptionKey: "settings.search.sidebarProjectGrouping.description",
    sectionKey: "settings.general.sidebar.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "sidebar-project-grouping",
    scope: "device",
    keywords: ["sidebar", "command palette", "projects", "repository", "grouping", "path", "separate"],
  }),
  defineSettingsSearchEntry({
    id: "general-sidebar-project-sort",
    titleKey: "settings.general.sidebar.projectSortTitle",
    descriptionKey: "settings.search.sidebarProjectSort.description",
    sectionKey: "settings.general.sidebar.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "sidebar-project-sort",
    scope: "device",
    keywords: ["sidebar", "command palette", "projects", "sort", "order", "recent", "manual"],
  }),
  defineSettingsSearchEntry({
    id: "general-sidebar-thread-sort",
    titleKey: "settings.general.sidebar.threadSortTitle",
    descriptionKey: "settings.search.sidebarThreadSort.description",
    sectionKey: "settings.general.sidebar.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "sidebar-thread-sort",
    scope: "device",
    keywords: ["sidebar", "command palette", "threads", "sort", "order", "updated", "created"],
  }),
  defineSettingsSearchEntry({
    id: "general-rail-layout",
    titleKey: "settings.general.sidebar.railTitle",
    descriptionKey: "settings.search.railLayout.description",
    sectionKey: "settings.general.sidebar.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "destination-rail-layout",
    scope: "device",
    keywords: ["sidebar", "rail", "navigation", "destinations", "reset", "order", "hidden"],
  }),

  // Links & browser
  defineSettingsSearchEntry({
    id: "general-browser-link-target",
    titleKey: "settings.general.browser.linkTargetTitle",
    descriptionKey: "settings.search.browserLinkTarget.description",
    sectionKey: "settings.general.browser.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "browser-link-target",
    scope: "device",
    keywords: ["browser", "links", "url", "system", "built-in", "app", "webview"],
  }),
  defineSettingsSearchEntry({
    id: "general-browser-search-engine",
    titleKey: "settings.general.browser.searchEngineTitle",
    descriptionKey: "settings.search.browserSearchEngine.description",
    sectionKey: "settings.general.browser.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "browser-search-engine",
    scope: "device",
    keywords: ["browser", "search", "duckduckgo", "google", "bing", "brave", "kagi", "ecosia", "custom", "url"],
  }),
  defineSettingsSearchEntry({
    id: "general-browser-default-zoom",
    titleKey: "settings.general.browser.zoomTitle",
    descriptionKey: "settings.search.browserDefaultZoom.description",
    sectionKey: "settings.general.browser.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "browser-default-zoom",
    scope: "device",
    keywords: ["browser", "zoom", "scale", "percentage", "webview"],
  }),
  defineSettingsSearchEntry({
    id: "general-browser-default-appearance",
    titleKey: "settings.general.browser.appearanceTitle",
    descriptionKey: "settings.search.browserDefaultAppearance.description",
    sectionKey: "settings.general.browser.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "browser-default-appearance",
    scope: "device",
    keywords: ["browser", "appearance", "theme", "light", "dark", "system", "color scheme"],
  }),
  defineSettingsSearchEntry({
    id: "general-browser-recording-fps",
    titleKey: "settings.general.browser.fpsTitle",
    descriptionKey: "settings.search.browserRecordingFps.description",
    sectionKey: "settings.general.browser.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "browser-recording-fps",
    scope: "device",
    keywords: ["browser", "recording", "video", "fps", "frame rate", "30", "60", "capture"],
  }),
  defineSettingsSearchEntry({
    id: "general-browser-recording-keys",
    titleKey: "settings.general.browser.keyPressesTitle",
    descriptionKey: "settings.search.browserRecordingKeys.description",
    sectionKey: "settings.general.browser.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "browser-recording-keys",
    scope: "device",
    keywords: ["browser", "recording", "keyboard", "keys", "overlay"],
  }),
  defineSettingsSearchEntry({
    id: "general-browser-recording-mouse",
    titleKey: "settings.general.browser.mouseClicksTitle",
    descriptionKey: "settings.general.browser.mouseClicksDescription",
    sectionKey: "settings.general.browser.sectionTitle",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "browser-recording-mouse",
    scope: "device",
    keywords: ["browser", "recording", "mouse", "clicks", "pointer", "overlay"],
  }),

  // Composer
  defineSettingsSearchEntry({
    id: "general-skills-in-slash-menu",
    titleKey: "settings.general.composer.skillsTitle",
    descriptionKey: "settings.search.skillsInSlashMenu.description",
    sectionKey: "settings.general.section.composer",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "skills-in-slash-menu",
    scope: "device",
    keywords: ["composer", "slash", "skills", "commands", "menu"],
  }),
  defineSettingsSearchEntry({
    id: "general-prompt-suggestions",
    titleKey: "settings.general.composer.promptSuggestionsTitle",
    descriptionKey: "settings.general.composer.promptSuggestionsDescription",
    sectionKey: "settings.general.section.composer",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "prompt-suggestions",
    scope: "host",
    keywords: ["composer", "suggestion", "next prompt", "autocomplete", "tab", "ghost text"],
  }),
  defineSettingsSearchEntry({
    id: "general-composer-rich-text",
    titleKey: "settings.general.composer.richTextTitle",
    descriptionKey: "settings.search.composerRichText.description",
    sectionKey: "settings.general.section.composer",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "composer-rich-text",
    scope: "device",
    keywords: ["composer", "markdown", "rich text", "editor", "formatting"],
  }),
  defineSettingsSearchEntry({
    id: "general-send-shortcut",
    titleKey: "settings.general.composer.sendShortcutTitle",
    descriptionKey: "settings.general.composer.sendShortcutDescription",
    sectionKey: "settings.general.section.composer",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "send-shortcut",
    scope: "device",
    keywords: ["composer", "enter", "cmd+enter", "ctrl+enter", "multiline", "send", "keyboard"],
  }),
  defineSettingsSearchEntry({
    id: "general-follow-up-behavior",
    titleKey: "settings.general.composer.followUpTitle",
    descriptionKey: "settings.search.followUpBehavior.description",
    sectionKey: "settings.general.section.composer",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "follow-up-behavior",
    scope: "device",
    keywords: ["composer", "queue", "steer", "follow-up", "thread behavior", "interrupt"],
  }),

  // Snooze & Usage limits
  defineSettingsSearchEntry({
    id: "general-snooze-options",
    titleKey: "settings.general.snooze.optionsTitle",
    descriptionKey: "settings.search.snoozeOptions.description",
    sectionKey: "settings.general.section.snooze",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "snooze-options",
    scope: "host",
    keywords: ["snooze", "presets", "remind", "later", "schedule", "thread behavior"],
  }),
  defineSettingsSearchEntry({
    id: "general-auto-resume-limited",
    titleKey: "settings.general.usageLimits.autoResumeTitle",
    descriptionKey: "settings.search.autoResumeLimited.description",
    sectionKey: "settings.general.section.usageLimits",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "auto-resume-limited-threads",
    scope: "host",
    keywords: ["usage limits", "rate limit", "auto-resume", "quota", "thread behavior"],
  }),
  defineSettingsSearchEntry({
    id: "general-snooze-limited",
    titleKey: "settings.general.usageLimits.snoozeTitle",
    descriptionKey: "settings.search.snoozeLimited.description",
    sectionKey: "settings.general.section.usageLimits",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "snooze-limited-threads",
    scope: "host",
    keywords: ["usage limits", "rate limit", "snooze", "quota", "thread behavior"],
  }),

  // Text generation
  defineSettingsSearchEntry({
    id: "general-text-generation-model",
    titleKey: "settings.general.textGeneration.modelTitle",
    descriptionKey: "settings.search.textGenerationModel.description",
    sectionKey: "settings.general.section.textGeneration",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "text-generation-model",
    scope: "host",
    keywords: ["model", "title", "thread title", "background", "text generation"],
  }),
  defineSettingsSearchEntry({
    id: "general-thread-title-instructions",
    titleKey: "settings.general.textGeneration.titleInstructionsTitle",
    descriptionKey: "settings.search.threadTitleInstructions.description",
    sectionKey: "settings.general.section.textGeneration",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "thread-title-instructions",
    scope: "host",
    keywords: ["title", "prompt", "instructions", "naming", "text generation"],
  }),

  // Confirmations
  defineSettingsSearchEntry({
    id: "general-unpin-confirmation",
    titleKey: "settings.general.confirmations.unpinTitle",
    descriptionKey: "settings.general.confirmations.unpinDescription",
    sectionKey: "settings.general.section.confirmations",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "unpin-confirmation",
    scope: "device",
    keywords: ["confirm", "unpin", "pinned", "dialog", "thread behavior"],
  }),
  defineSettingsSearchEntry({
    id: "general-archive-confirmation",
    titleKey: "settings.general.confirmations.archiveTitle",
    descriptionKey: "settings.search.archiveConfirmation.description",
    sectionKey: "settings.general.section.confirmations",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "archive-confirmation",
    scope: "device",
    keywords: ["confirm", "archive", "dialog", "thread behavior"],
  }),
  defineSettingsSearchEntry({
    id: "general-delete-confirmation",
    titleKey: "settings.general.confirmations.deleteTitle",
    descriptionKey: "settings.general.confirmations.deleteDescription",
    sectionKey: "settings.general.section.confirmations",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "delete-confirmation",
    scope: "device",
    keywords: ["confirm", "delete", "remove", "dialog", "thread behavior"],
  }),
  defineSettingsSearchEntry({
    id: "general-side-chat-confirmation",
    titleKey: "settings.general.sideChat.title",
    descriptionKey: "settings.general.sideChat.description",
    sectionKey: "settings.general.section.confirmations",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "side-chat-close-confirmation",
    scope: "device",
    keywords: ["confirm", "side chat", "close", "archive", "dialog", "dont ask again"],
  }),
  defineSettingsSearchEntry({
    id: "general-quit-confirmation",
    titleKey: "settings.general.confirmations.quitTitle",
    descriptionKey: "settings.search.quitConfirmation.description",
    sectionKey: "settings.general.section.confirmations",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "quit-confirmation",
    scope: "device",
    keywords: ["confirm", "quit", "exit", "cmd+q", "hold", "double-click"],
  }),

  // Related settings & host status
  defineSettingsSearchEntry({
    id: "general-pr-watch-status",
    titleKey: "settings.general.related.prTitle",
    descriptionKey: "settings.search.prWatchStatus.description",
    sectionKey: "settings.general.related.title",
    path: "/settings/general",
    pageLabelKey: "settings.section.general",
    targetId: "pr-watch-status",
    scope: "host",
    keywords: ["pr", "pull request", "pr watch", "github", "gitlab", "forge", "git"],
  }),
];

export const OTHER_SETTINGS_SEARCH_ENTRIES: ReadonlyArray<SettingsSearchEntry> = [
  defineSettingsSearchEntry({
    id: "page-appearance",
    titleKey: "settings.section.appearance",
    descriptionKey: "settings.search.pageAppearance.description",
    sectionKey: "settings.group.app",
    path: "/settings/appearance",
    pageLabelKey: "settings.section.appearance",
    scope: "page",
    keywords: ["theme", "dark", "light", "system", "contrast", "diff colors", "chat width", "font", "typography", "word wrap", "reduced motion", "모양", "테마", "다크모드", "라이트모드", "글꼴", "폰트"],
  }),
  defineSettingsSearchEntry({
    id: "page-computer-use",
    titleKey: "settings.section.computerUse",
    descriptionKey: "settings.search.pageComputerUse.description",
    sectionKey: "settings.group.controls",
    path: "/settings/computer-use",
    pageLabelKey: "settings.section.computerUse",
    scope: "page",
    keywords: ["cua", "computer use", "desktop", "helper", "allowed apps", "screen", "automation", "컴퓨터", "컴퓨터 사용", "컴퓨터 조작", "화면", "데스크톱"],
  }),
  defineSettingsSearchEntry({
    id: "page-browser",
    titleKey: "settings.section.browser",
    descriptionKey: "settings.search.pageBrowser.description",
    sectionKey: "settings.group.controls",
    path: "/settings/browser",
    pageLabelKey: "settings.section.browser",
    targetId: "browser-overview",
    scope: "page",
    keywords: ["browser", "agent browser", "chrome", "chromium", "extension", "chrome extension", "mv3", "native messaging", "blocked hosts", "blocked sites", "tabs", "web", "브라우저", "확장", "확장 프로그램", "크롬", "크롬 확장", "브라우저 확장", "차단 사이트"],
  }),
  // Settings › Phone & Devices (GOAT 1 settingsSearch.ts:863-882 @ 916b5ccc1b2: agent-device-access, device-hub,
  // device-platform-support; v1 pointed them at /settings/integrations#devices).
  defineSettingsSearchEntry({
    id: "page-devices",
    titleKey: "settings.section.phoneDevices",
    descriptionKey: "settings.search.pageDevices.description",
    sectionKey: "settings.group.controls",
    path: "/settings/devices",
    pageLabelKey: "settings.section.phoneDevices",
    scope: "page",
    keywords: ["device", "devices", "phone", "phone use", "mobile", "simulator", "simulators", "iphone", "ipad", "ios", "android", "emulator", "xcode", "pairing", "qr", "폰", "폰 사용", "폰유즈", "휴대폰", "아이폰", "안드로이드", "시뮬레이터", "에뮬레이터", "디바이스"],
  }),
  defineSettingsSearchEntry({
    id: "device-support",
    titleKey: "settings.deviceSettings.supportTitle",
    descriptionKey: "settings.search.deviceSupport.description",
    sectionKey: "settings.section.devices",
    path: "/settings/devices",
    pageLabelKey: "settings.section.devices",
    targetId: "device-support",
    scope: "host",
    keywords: ["device hub", "simulator", "simulators", "emulator", "iphone", "ios", "install", "start", "enable"],
  }),
  defineSettingsSearchEntry({
    id: "device-platform-support",
    titleKey: "settings.deviceSettings.platformTitle",
    descriptionKey: "settings.search.devicePlatformSupport.description",
    sectionKey: "settings.section.devices",
    path: "/settings/devices",
    pageLabelKey: "settings.section.devices",
    targetId: "device-platform-support",
    scope: "host",
    keywords: ["xcode", "simulator", "runtime", "ios", "iphone", "android studio", "sdk", "avd"],
  }),
  defineSettingsSearchEntry({
    id: "agent-device-access",
    titleKey: "settings.deviceSettings.agentTitle",
    descriptionKey: "settings.search.agentDeviceAccess.description",
    sectionKey: "settings.section.devices",
    path: "/settings/devices",
    pageLabelKey: "settings.section.devices",
    targetId: "agent-device-access",
    scope: "host",
    keywords: ["allow", "simulator", "emulator", "iphone", "ios", "android", "drive", "tools", "sessions", "agents"],
  }),
  defineSettingsSearchEntry({
    id: "device-project-overrides",
    titleKey: "settings.search.deviceProjectOverrides.title",
    descriptionKey: "settings.search.deviceProjectOverrides.description",
    sectionKey: "settings.section.devices",
    path: "/settings/devices",
    pageLabelKey: "settings.section.devices",
    targetId: "device-project-overrides",
    scope: "host",
    keywords: ["project", "override", "revoke", "grant", "agent device access", "simulator"],
  }),
  defineSettingsSearchEntry({
    id: "page-permissions",
    titleKey: "settings.section.permissions",
    descriptionKey: "settings.search.pagePermissions.description",
    sectionKey: "settings.group.general",
    path: "/settings/permissions",
    pageLabelKey: "settings.section.permissions",
    scope: "page",
    macOnly: true,
    keywords: ["macos", "tcc", "accessibility", "screen recording", "microphone", "privacy", "system settings"],
  }),
  defineSettingsSearchEntry({
    id: "page-notifications",
    titleKey: "settings.section.notifications",
    descriptionKey: "settings.search.pageNotifications.description",
    sectionKey: "settings.group.general",
    path: "/settings/notifications",
    pageLabelKey: "settings.section.notifications",
    scope: "page",
    keywords: ["alerts", "sound", "banners", "dock", "needs you", "bot alerts", "thread alerts"],
  }),
  defineSettingsSearchEntry({
    id: "page-voice",
    titleKey: "settings.section.voice",
    descriptionKey: "settings.search.pageVoice.description",
    sectionKey: "settings.group.general",
    path: "/settings/voice",
    pageLabelKey: "settings.section.voice",
    scope: "page",
    keywords: ["voice", "speech", "dictation", "microphone", "mic", "transcribe", "whisper", "push to talk", "audio"],
  }),
  defineSettingsSearchEntry({
    id: "page-keybindings",
    titleKey: "settings.section.shortcuts",
    descriptionKey: "settings.search.pageKeybindings.description",
    sectionKey: "settings.group.general",
    path: "/settings/keybindings",
    pageLabelKey: "settings.section.shortcuts",
    scope: "page",
    keywords: ["keybindings", "hotkeys", "keyboard", "commands", "bindings"],
  }),
  defineSettingsSearchEntry({
    id: "page-providers",
    titleKey: "settings.section.providers",
    descriptionKey: "settings.search.pageProviders.description",
    sectionKey: "settings.group.agents",
    path: "/settings/providers",
    pageLabelKey: "settings.section.providers",
    scope: "page",
    keywords: ["agents", "codex", "claude", "gemini", "antigravity", "models", "auth", "api key"],
  }),
  defineSettingsSearchEntry({
    id: "page-goat-bot",
    titleKey: "settings.search.pageGoatBot.title",
    descriptionKey: "settings.search.pageGoatBot.description",
    sectionKey: "settings.group.agents",
    path: "/settings/goat-bot",
    pageLabelKey: "settings.section.bots",
    scope: "page",
    keywords: ["bot", "assistant", "purpose", "face", "model"],
  }),
  defineSettingsSearchEntry({
    id: "page-integrations",
    titleKey: "settings.section.skillsMcp",
    descriptionKey: "settings.search.pageIntegrations.description",
    sectionKey: "settings.group.agents",
    path: "/settings/integrations",
    pageLabelKey: "settings.section.skillsMcp",
    scope: "page",
    keywords: ["skills", "mcp", "servers", "tools", "integrations", "agent theme writes"],
  }),
  defineSettingsSearchEntry({
    id: "page-channels",
    titleKey: "settings.section.channels",
    descriptionKey: "settings.search.pageChannels.description",
    sectionKey: "settings.group.agents",
    path: "/settings/channels",
    pageLabelKey: "settings.section.channels",
    scope: "page",
    keywords: [
      "channels", "slack", "telegram", "discord", "messaging", "bot routing", "chat",
      "oauth", "byob", "botfather", "trygoat_ai_bot", "workspace", "workspaces", "server", "guild", "deep link",
      "채널", "슬랙", "디스코드", "텔레그램", "메신저", "봇 연결",
    ],
  }),
  defineSettingsSearchEntry({
    id: "page-routines",
    titleKey: "nav.routines",
    descriptionKey: "settings.search.pageRoutines.description",
    sectionKey: "settings.group.automation",
    path: "/settings/routines",
    pageLabelKey: "nav.routines",
    scope: "page",
    keywords: ["routines", "automation", "scheduled tasks", "schedule", "cron", "interval", "fixed time", "webhook", "defaults"],
  }),
  defineSettingsSearchEntry({
    id: "page-secrets",
    titleKey: "settings.section.vaultSecrets",
    descriptionKey: "settings.search.pageSecrets.description",
    sectionKey: "settings.group.controls",
    path: "/settings/secrets",
    pageLabelKey: "settings.section.vaultSecrets",
    scope: "page",
    keywords: ["secrets", "security", "access", "vault", "password", "passwords", "password manager", "passkey", "passkeys", "api key", "token", "credentials", "keychain", "rotate", "revoke", "write-only", "비밀번호", "암호", "볼트", "금고", "시크릿", "자격증명", "패스키", "토큰"],
  }),
  defineSettingsSearchEntry({
    id: "page-fleet",
    titleKey: "settings.section.fleet",
    descriptionKey: "settings.search.pageFleet.description",
    sectionKey: "settings.group.system",
    path: "/settings/fleet",
    pageLabelKey: "settings.section.fleet",
    scope: "page",
    keywords: ["fleet", "cluster", "topology", "network", "routing", "tailscale", "analysis", "control center", "cordon", "drain"],
  }),
  defineSettingsSearchEntry({
    id: "page-machines",
    titleKey: "settings.section.machines",
    descriptionKey: "settings.search.pageMachines.description",
    sectionKey: "settings.group.system",
    path: "/settings/machines",
    pageLabelKey: "settings.section.machines",
    scope: "page",
    keywords: ["fleet", "remote", "devices", "pairing", "phone", "qr", "connections", "home", "relay"],
  }),
  defineSettingsSearchEntry({
    id: "page-projects",
    titleKey: "settings.section.projects",
    descriptionKey: "settings.search.pageProjects.description",
    sectionKey: "settings.group.data",
    path: "/settings/projects",
    pageLabelKey: "settings.section.projects",
    scope: "page",
    keywords: ["workspace", "folder", "project model", "archive project", "remove project"],
  }),
  defineSettingsSearchEntry({
    id: "page-source-control",
    titleKey: "settings.section.sourceControl",
    descriptionKey: "settings.search.pageSourceControl.description",
    sectionKey: "settings.group.data",
    path: "/settings/source-control",
    pageLabelKey: "settings.section.sourceControl",
    scope: "page",
    keywords: ["source control", "git", "github", "gitlab", "bitbucket", "forge", "pull request", "pr", "worktree", "origin", "branch"],
  }),
  defineSettingsSearchEntry({
    id: "general-start-from-origin",
    titleKey: "settings.general.worktrees.startFromOriginTitle",
    descriptionKey: "settings.search.startFromOrigin.description",
    sectionKey: "settings.section.projectsGit",
    path: "/settings/projects-git",
    pageLabelKey: "settings.section.projectsGit",
    targetId: "source-control",
    scope: "host",
    keywords: ["worktree", "git", "remote", "origin", "branch", "projects", "thread behavior"],
  }),
  defineSettingsSearchEntry({
    id: "page-storage",
    titleKey: "settings.section.storage",
    descriptionKey: "settings.search.pageStorage.description",
    sectionKey: "settings.group.data",
    path: "/settings/storage",
    pageLabelKey: "settings.section.storage",
    targetId: "storage-worktrees",
    scope: "page",
    keywords: ["disk", "worktree cleanup", "retention", "snapshots", "delete now", "thread cleanup", "artifacts", "logs"],
  }),
  defineSettingsSearchEntry({
    id: "page-archived",
    titleKey: "settings.section.archivedThreads",
    descriptionKey: "settings.search.pageArchived.description",
    sectionKey: "settings.group.data",
    path: "/settings/archived",
    pageLabelKey: "settings.section.archivedThreads",
    scope: "page",
    keywords: ["archive", "unarchive", "restore", "threads", "history"],
  }),
  defineSettingsSearchEntry({
    id: "page-developer",
    titleKey: "settings.section.developer",
    descriptionKey: "settings.search.pageDeveloper.description",
    sectionKey: "settings.group.advanced",
    path: "/settings/developer",
    pageLabelKey: "settings.section.developer",
    scope: "page",
    keywords: ["diagnostics", "telemetry", "debug", "connection", "outbox", "health", "snapshot", "json", "logs"],
  }),
  defineSettingsSearchEntry({
    id: "page-about",
    titleKey: "settings.section.about",
    descriptionKey: "settings.search.pageAbout.description",
    sectionKey: "settings.group.advanced",
    path: "/settings/about",
    pageLabelKey: "settings.section.about",
    scope: "page",
    keywords: ["updates", "version", "release", "build", "licenses", "open source", "changelog"],
  }),
];

export const SETTINGS_SEARCH_ENTRIES: ReadonlyArray<SettingsSearchEntry> = [
  ...GENERAL_SETTINGS_SEARCH_ENTRIES,
  ...OTHER_SETTINGS_SEARCH_ENTRIES,
];

function defaultIsMac(): boolean {
  // Match PermissionsPage.tsx:12 — Permissions only mounts on the macOS desktop bridge, never in a web browser.
  return typeof window !== "undefined" && window.goat2Desktop?.platform === "darwin";
}

export function isSettingsSearchEntryVisible(
  entry: SettingsSearchEntry,
  options?: { readonly isMac?: boolean },
): boolean {
  if (!entry.macOnly) return true;
  return options?.isMac ?? defaultIsMac();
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

  if (!tokens.every((token) => tokenMatchesSearchFields(token, searchable, compactSearchable))) {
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
  options?: {
    readonly path?: SettingsPagePath;
    readonly isMac?: boolean;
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
  options?: { readonly isMac?: boolean },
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
  options?: { readonly isMac?: boolean },
): ReadonlySet<SettingsPagePath> {
  const matches = searchSettingsEntries(query, options);
  return new Set(matches.map((entry) => entry.path));
}
