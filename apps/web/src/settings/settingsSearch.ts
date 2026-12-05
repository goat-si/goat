// Standalone keyword search index and ranking helpers for GOAT 2 Settings.
// Powers in-page search & quick-jump on Settings › General and is decoupled from SettingsNav.tsx
// so navigation sidebar search can adopt the same keyword index cleanly.

export type SettingsPagePath =
  | "/settings/general"
  | "/settings/account"
  | "/settings/appearance"
  | "/settings/computer-use"
  | "/settings/devices"
  | "/settings/permissions"
  | "/settings/notifications"
  | "/settings/voice"
  | "/settings/keybindings"
  | "/settings/providers"
  | "/settings/goat-bot"
  | "/settings/integrations"
  | "/settings/channels"
  | "/settings/routines"
  | "/settings/secrets"
  | "/settings/machines"
  | "/settings/projects"
  | "/settings/source-control"
  | "/settings/storage"
  | "/settings/archived"
  | "/settings/developer"
  | "/settings/about";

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

export const GENERAL_SECTION_ANCHORS: ReadonlyArray<GeneralSectionAnchor> = [
  { id: "general", label: "General" },
  { id: "reading-and-accessibility", label: "Reading" },
  { id: "diff-settings", label: "Diff" },
  { id: "sidebar-navigation", label: "Sidebar" },
  { id: "links-and-browser", label: "Links & browser" },
  { id: "composer-settings", label: "Composer" },
  { id: "snooze", label: "Snooze" },
  { id: "usage-limits", label: "Usage limits" },
  { id: "projects-and-threads", label: "Worktrees" },
  { id: "text-generation", label: "Text generation" },
  { id: "confirmations", label: "Confirmations" },
  { id: "related-settings", label: "Related" },
];

export const GENERAL_SETTINGS_SEARCH_ENTRIES: ReadonlyArray<SettingsSearchEntry> = [
  // General
  {
    id: "general-tool-call-visibility",
    title: "Tool calls in chat",
    description: "Choose how tool calls and successful steps appear in the thread timeline.",
    section: "General",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "tool-call-visibility",
    scope: "device",
    keywords: ["tools", "timeline", "zen", "hide successful", "hide all", "show all", "chat", "display"],
  },
  {
    id: "general-language",
    title: "Language",
    description: "Display language for menus, labels, and dates.",
    section: "General",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "language",
    scope: "device",
    keywords: ["locale", "i18n", "translation", "korean", "english", "japanese", "chinese", "system default"],
  },
  {
    id: "general-keep-awake",
    title: "Keep awake while agents work",
    description: "Prevent idle sleep during active runs on this machine.",
    section: "General",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "keep-awake-while-agents-work",
    scope: "host",
    keywords: ["sleep", "inhibit", "caffeinate", "idle", "power", "battery", "lid"],
  },
  {
    id: "general-time-format",
    title: "Time format",
    description: "12-hour, 24-hour, or system clock preference for timelines, diffs, and snooze menus.",
    section: "General",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "time-format",
    scope: "device",
    keywords: ["clock", "timestamp", "12-hour", "24-hour", "am", "pm", "display"],
  },
  {
    id: "general-import-from-dev",
    title: "Import settings from GOAT 2 (Dev)",
    description: "Copy provider instances, settings, projects, and approved setup scripts from GOAT 2 (Dev).",
    section: "General",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "import-from-dev",
    scope: "host",
    keywords: ["import", "dev", "nightly", "migrate", "providers", "projects", "setup scripts"],
  },

  // Reading & accessibility
  {
    id: "general-math-rendering",
    title: "Math rendering",
    description: "Render LaTeX math expressions in chat messages with KaTeX.",
    section: "Reading & accessibility",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "math-rendering",
    scope: "device",
    keywords: ["latex", "katex", "equations", "formulas", "markdown", "display", "reading"],
  },
  {
    id: "general-screen-reader-announcements",
    title: "Screen reader announcements",
    description: "Choose whether threads announce turn status, agent messages, or every step.",
    section: "Reading & accessibility",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "screen-reader-announcements",
    scope: "device",
    keywords: ["accessibility", "a11y", "aria", "voiceover", "nvda", "announcements", "status", "messages"],
  },
  {
    id: "general-panel-animation-speed",
    title: "Panel animation speed",
    description: "Transition duration for opening and closing right panels and terminal drawers.",
    section: "Reading & accessibility",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "panel-animation-speed",
    scope: "device",
    keywords: ["animation", "motion", "drawer", "panel", "slide", "instant", "duration", "ms"],
  },

  // Diff
  {
    id: "general-diff-layout",
    title: "Diff layout",
    description: "Show code diffs in a stacked unified view or side-by-side split view.",
    section: "Diff",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "diff-layout",
    scope: "device",
    keywords: ["diff", "stacked", "unified", "split", "side by side", "changes", "code review"],
  },
  {
    id: "general-diff-files-collapsed",
    title: "Collapse diff files by default",
    description: "Start file sections collapsed when opening a diff panel.",
    section: "Diff",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "diff-files-collapsed",
    scope: "device",
    keywords: ["diff", "collapse", "expand", "files", "fold", "changes"],
  },
  {
    id: "general-diff-ignore-whitespace",
    title: "Ignore whitespace in diffs",
    description: "Hide whitespace-only line changes by default in diff panels and inline file diffs.",
    section: "Diff",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "diff-ignore-whitespace",
    scope: "device",
    keywords: ["diff", "whitespace", "indentation", "spaces", "tabs", "changes"],
  },
  {
    id: "general-diff-hide-test-files",
    title: "Hide test files in diffs",
    description: "Filter out test and spec files by default in the diff panel.",
    section: "Diff",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "diff-hide-test-files",
    scope: "device",
    keywords: ["diff", "tests", "spec", "filter", "hide", "changes"],
  },

  // Sidebar & navigation
  {
    id: "general-sidebar-project-grouping",
    title: "Project grouping",
    description: "How projects are grouped in the command palette and new thread header.",
    section: "Sidebar & navigation",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "sidebar-project-grouping",
    scope: "device",
    keywords: ["sidebar", "command palette", "projects", "repository", "grouping", "path", "separate"],
  },
  {
    id: "general-sidebar-project-sort",
    title: "Project sort order",
    description: "Order projects by recent activity, creation time, or manual order in the command palette.",
    section: "Sidebar & navigation",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "sidebar-project-sort",
    scope: "device",
    keywords: ["sidebar", "command palette", "projects", "sort", "order", "recent", "manual"],
  },
  {
    id: "general-sidebar-thread-sort",
    title: "Thread sort order",
    description: "Order threads by recent activity or creation time in the command palette.",
    section: "Sidebar & navigation",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "sidebar-thread-sort",
    scope: "device",
    keywords: ["sidebar", "command palette", "threads", "sort", "order", "updated", "created"],
  },
  {
    id: "general-rail-layout",
    title: "Destination rail layout",
    description: "Reset custom left-rail destination order and visibility back to defaults.",
    section: "Sidebar & navigation",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "destination-rail-layout",
    scope: "device",
    keywords: ["sidebar", "rail", "navigation", "destinations", "reset", "order", "hidden"],
  },

  // Links & browser
  {
    id: "general-browser-link-target",
    title: "Open links in",
    description: "Open links from chat and terminal in your system browser or GOAT's built-in browser.",
    section: "Links & browser",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "browser-link-target",
    scope: "device",
    keywords: ["browser", "links", "url", "system", "built-in", "app", "webview"],
  },
  {
    id: "general-browser-search-engine",
    title: "Address bar search engine",
    description: "Default search engine for non-URL queries typed in the built-in browser address bar.",
    section: "Links & browser",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "browser-search-engine",
    scope: "device",
    keywords: ["browser", "search", "duckduckgo", "google", "bing", "brave", "kagi", "ecosia", "custom", "url"],
  },
  {
    id: "general-browser-default-zoom",
    title: "Default browser zoom",
    description: "Initial zoom level applied to new built-in browser tabs.",
    section: "Links & browser",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "browser-default-zoom",
    scope: "device",
    keywords: ["browser", "zoom", "scale", "percentage", "webview"],
  },
  {
    id: "general-browser-default-appearance",
    title: "Default browser appearance",
    description: "Preferred light or dark color scheme requested by new built-in browser tabs.",
    section: "Links & browser",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "browser-default-appearance",
    scope: "device",
    keywords: ["browser", "appearance", "theme", "light", "dark", "system", "color scheme"],
  },
  {
    id: "general-browser-recording-fps",
    title: "Browser recording frame rate",
    description: "Capture frame rate (30 or 60 fps) when recording the built-in browser.",
    section: "Links & browser",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "browser-recording-fps",
    scope: "device",
    keywords: ["browser", "recording", "video", "fps", "frame rate", "30", "60", "capture"],
  },
  {
    id: "general-browser-recording-keys",
    title: "Show key presses in recordings",
    description: "Overlay pressed keys while recording the built-in browser.",
    section: "Links & browser",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "browser-recording-keys",
    scope: "device",
    keywords: ["browser", "recording", "keyboard", "keys", "overlay"],
  },
  {
    id: "general-browser-recording-mouse",
    title: "Show mouse clicks in recordings",
    description: "Highlight pointer clicks while recording the built-in browser.",
    section: "Links & browser",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "browser-recording-mouse",
    scope: "device",
    keywords: ["browser", "recording", "mouse", "clicks", "pointer", "overlay"],
  },

  // Composer
  {
    id: "general-skills-in-slash-menu",
    title: "Show skills in slash menu",
    description: "Include skills when typing / in the composer in addition to $.",
    section: "Composer",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "skills-in-slash-menu",
    scope: "device",
    keywords: ["composer", "slash", "skills", "commands", "menu"],
  },
  {
    id: "general-composer-rich-text",
    title: "Rich text composer",
    description: "Show formatted Markdown as you type in the composer.",
    section: "Composer",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "composer-rich-text",
    scope: "device",
    keywords: ["composer", "markdown", "rich text", "editor", "formatting"],
  },
  {
    id: "general-send-shortcut",
    title: "Send shortcut",
    description: "Choose when Enter sends a prompt or inserts a new line.",
    section: "Composer",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "send-shortcut",
    scope: "device",
    keywords: ["composer", "enter", "cmd+enter", "ctrl+enter", "multiline", "send", "keyboard"],
  },
  {
    id: "general-follow-up-behavior",
    title: "Follow-up behavior",
    description: "Queue follow-up prompts while an agent runs or steer the current run.",
    section: "Composer",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "follow-up-behavior",
    scope: "device",
    keywords: ["composer", "queue", "steer", "follow-up", "thread behavior", "interrupt"],
  },

  // Snooze & Usage limits
  {
    id: "general-snooze-options",
    title: "Snooze options",
    description: "Configure quick snooze durations and times shown in every snooze menu.",
    section: "Snooze",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "snooze-options",
    scope: "host",
    keywords: ["snooze", "presets", "remind", "later", "schedule", "thread behavior"],
  },
  {
    id: "general-auto-resume-limited",
    title: "Resume after usage limits",
    description: "Automatically resume threads when provider usage limits reset.",
    section: "Usage limits",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "auto-resume-limited-threads",
    scope: "host",
    keywords: ["usage limits", "rate limit", "auto-resume", "quota", "thread behavior"],
  },
  {
    id: "general-snooze-limited",
    title: "Snooze until limits reset",
    description: "Snooze threads until their provider usage limits reset.",
    section: "Usage limits",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "snooze-limited-threads",
    scope: "host",
    keywords: ["usage limits", "rate limit", "snooze", "quota", "thread behavior"],
  },

  // Projects & worktrees
  {
    id: "general-start-from-origin",
    title: "Start new worktrees from remote by default",
    description: "Base new git worktrees on the remote tracked branch when available.",
    section: "Projects and worktrees",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "start-from-origin",
    scope: "host",
    keywords: ["worktree", "git", "remote", "origin", "branch", "projects", "thread behavior"],
  },

  // Text generation
  {
    id: "general-text-generation-model",
    title: "Text generation model",
    description: "Model used for background text generation such as new and regenerated thread titles.",
    section: "Text generation",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "text-generation-model",
    scope: "host",
    keywords: ["model", "title", "thread title", "background", "text generation"],
  },
  {
    id: "general-thread-title-instructions",
    title: "Thread title instructions",
    description: "Custom guidance appended to the prompt for new and regenerated thread titles.",
    section: "Text generation",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "thread-title-instructions",
    scope: "host",
    keywords: ["title", "prompt", "instructions", "naming", "text generation"],
  },

  // Confirmations
  {
    id: "general-unpin-confirmation",
    title: "Confirm thread unpinning",
    description: "Ask before unpinning a thread from the pinned section.",
    section: "Confirmations",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "unpin-confirmation",
    scope: "device",
    keywords: ["confirm", "unpin", "pinned", "dialog", "thread behavior"],
  },
  {
    id: "general-archive-confirmation",
    title: "Confirm thread archiving",
    description: "Require a second click on the inline archive action before archiving a thread.",
    section: "Confirmations",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "archive-confirmation",
    scope: "device",
    keywords: ["confirm", "archive", "dialog", "thread behavior"],
  },
  {
    id: "general-delete-confirmation",
    title: "Confirm thread deletion",
    description: "Ask before deleting a thread and its chat history.",
    section: "Confirmations",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "delete-confirmation",
    scope: "device",
    keywords: ["confirm", "delete", "remove", "dialog", "thread behavior"],
  },
  {
    id: "general-side-chat-confirmation",
    title: "Confirm closing side chat",
    description: "Ask before closing a side chat tab that has messages.",
    section: "Confirmations",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "side-chat-close-confirmation",
    scope: "device",
    keywords: ["confirm", "side chat", "close", "archive", "dialog", "dont ask again"],
  },
  {
    id: "general-quit-confirmation",
    title: "Quit shortcut behavior",
    description: "Choose whether the quit shortcut exits immediately, requires holding, or double-pressing.",
    section: "Confirmations",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "quit-confirmation",
    scope: "device",
    keywords: ["confirm", "quit", "exit", "cmd+q", "hold", "double-click"],
  },

  // Related settings & host status
  {
    id: "general-pr-watch-status",
    title: "Pull requests & Git integration",
    description: "Live host Forge capability status for PR chips and Pull Requests panel watching.",
    section: "Related settings",
    path: "/settings/general",
    pageLabel: "General",
    targetId: "pr-watch-status",
    scope: "host",
    keywords: ["pr", "pull request", "pr watch", "github", "gitlab", "forge", "git"],
  },
];

export const OTHER_SETTINGS_SEARCH_ENTRIES: ReadonlyArray<SettingsSearchEntry> = [
  {
    id: "page-appearance",
    title: "Appearance",
    description: "Theme mode (System, Light, Dark), high contrast, diff colors, reading width, typography, and reduced motion.",
    section: "General",
    path: "/settings/appearance",
    pageLabel: "Appearance",
    scope: "page",
    keywords: ["theme", "dark", "light", "system", "contrast", "diff colors", "chat width", "font", "typography", "word wrap", "reduced motion"],
  },
  {
    id: "page-computer-use",
    title: "Computer use",
    description: "Enable or disable desktop automation, inspect helper status, and revoke allowed apps.",
    section: "General",
    path: "/settings/computer-use",
    pageLabel: "Computer use",
    scope: "page",
    keywords: ["cua", "desktop", "helper", "allowed apps", "screen", "automation"],
  },
  // Settings › Devices (GOAT 1 settingsSearch.ts:863-882 @ 916b5ccc1b2: agent-device-access, device-hub,
  // device-platform-support; v1 pointed them at /settings/integrations#devices).
  {
    id: "page-devices",
    title: "Devices",
    description: "Simulators on this machine, and whether agents may control them.",
    section: "General",
    path: "/settings/devices",
    pageLabel: "Devices",
    scope: "page",
    keywords: ["device", "devices", "simulator", "simulators", "iphone", "ios", "emulator", "xcode"],
  },
  {
    id: "device-support",
    title: "Device support",
    description: "Open local iOS Simulators in a thread's Device panel. Installs and starts the device hub.",
    section: "Devices",
    path: "/settings/devices",
    pageLabel: "Devices",
    targetId: "device-support",
    scope: "host",
    keywords: ["device hub", "simulator", "simulators", "emulator", "iphone", "ios", "install", "start", "enable"],
  },
  {
    id: "device-platform-support",
    title: "Simulator support",
    description: "Whether Xcode and an iOS Simulator runtime are available on this machine.",
    section: "Devices",
    path: "/settings/devices",
    pageLabel: "Devices",
    targetId: "device-platform-support",
    scope: "host",
    keywords: ["xcode", "simulator", "runtime", "ios", "iphone", "android studio", "sdk", "avd"],
  },
  {
    id: "agent-device-access",
    title: "Agent device access",
    description: "Allow agents to inspect and control local iOS Simulators. Only a person can turn it on.",
    section: "Devices",
    path: "/settings/devices",
    pageLabel: "Devices",
    targetId: "agent-device-access",
    scope: "host",
    keywords: ["allow", "simulator", "emulator", "iphone", "ios", "android", "drive", "tools", "sessions", "agents"],
  },
  {
    id: "device-project-overrides",
    title: "Project device access",
    description: "Projects that allow or block agents on devices on their own; revoke them here.",
    section: "Devices",
    path: "/settings/devices",
    pageLabel: "Devices",
    targetId: "device-project-overrides",
    scope: "host",
    keywords: ["project", "override", "revoke", "grant", "agent device access", "simulator"],
  },
  {
    id: "page-permissions",
    title: "Permissions",
    description: "macOS Accessibility, Screen Recording, Notifications, Automation, and Microphone grants.",
    section: "General",
    path: "/settings/permissions",
    pageLabel: "Permissions",
    scope: "page",
    macOnly: true,
    keywords: ["macos", "tcc", "accessibility", "screen recording", "microphone", "privacy", "system settings"],
  },
  {
    id: "page-notifications",
    title: "Notifications",
    description: "Desktop alerts, notification sounds, thread alert filters, and GOAT Bot alert levels.",
    section: "General",
    path: "/settings/notifications",
    pageLabel: "Notifications",
    scope: "page",
    keywords: ["alerts", "sound", "banners", "dock", "needs you", "bot alerts", "thread alerts"],
  },
  {
    id: "page-voice",
    title: "Voice",
    description: "Local speech engine status, installed speech models, dictation language, and push-to-talk preferences.",
    section: "General",
    path: "/settings/voice",
    pageLabel: "Voice",
    scope: "page",
    keywords: ["voice", "speech", "dictation", "microphone", "mic", "transcribe", "whisper", "push to talk", "audio"],
  },
  {
    id: "page-keybindings",
    title: "Shortcuts",
    description: "View and customize keyboard shortcuts across the app.",
    section: "General",
    path: "/settings/keybindings",
    pageLabel: "Shortcuts",
    scope: "page",
    keywords: ["keybindings", "hotkeys", "keyboard", "commands", "bindings"],
  },
  {
    id: "page-providers",
    title: "Providers",
    description: "Configure coding agent providers, accounts, API keys, and available models.",
    section: "Agents",
    path: "/settings/providers",
    pageLabel: "Providers",
    scope: "page",
    keywords: ["agents", "codex", "claude", "gemini", "antigravity", "models", "auth", "api key"],
  },
  {
    id: "page-goat-bot",
    title: "GOAT Bot",
    description: "Configure GOAT Bot identity, purpose, and default model.",
    section: "Agents",
    path: "/settings/goat-bot",
    pageLabel: "Bots",
    scope: "page",
    keywords: ["bot", "assistant", "purpose", "face", "model"],
  },
  {
    id: "page-integrations",
    title: "Skills & MCP",
    description: "Manage built-in capabilities, global skills, external MCP servers, and agent tool listing.",
    section: "Agents",
    path: "/settings/integrations",
    pageLabel: "Skills & MCP",
    scope: "page",
    keywords: ["skills", "mcp", "servers", "tools", "integrations", "agent theme writes"],
  },
  {
    id: "page-channels",
    title: "Channels",
    description: "View Slack, Telegram, and Discord channel availability and host connector status.",
    section: "Agents",
    path: "/settings/channels",
    pageLabel: "Channels",
    scope: "page",
    keywords: ["channels", "slack", "telegram", "discord", "messaging", "bot routing", "chat"],
  },
  {
    id: "page-routines",
    title: "Routines",
    description: "Configure global defaults for scheduled routines and inspect host scheduler availability.",
    section: "Automation",
    path: "/settings/routines",
    pageLabel: "Routines",
    scope: "page",
    keywords: ["routines", "automation", "scheduled tasks", "schedule", "cron", "interval", "fixed time", "webhook", "defaults"],
  },
  {
    id: "page-secrets",
    title: "Secrets",
    description: "Store write-only API keys, tokens, and scoped credentials on the host.",
    section: "Security & Access",
    path: "/settings/secrets",
    pageLabel: "Secrets",
    scope: "page",
    keywords: ["secrets", "security", "access", "vault", "api key", "token", "credentials", "rotate", "revoke", "write-only"],
  },
  {
    id: "page-machines",
    title: "Machines",
    description: "Pair phones and inspect connected machines, Home status, and Relay transfer in your GOAT fleet.",
    section: "Machines",
    path: "/settings/machines",
    pageLabel: "Machines",
    scope: "page",
    keywords: ["fleet", "remote", "devices", "pairing", "phone", "qr", "connections", "home", "relay"],
  },
  {
    id: "page-projects",
    title: "Projects",
    description: "Rename projects, configure default project models, archive, or remove projects.",
    section: "Data",
    path: "/settings/projects",
    pageLabel: "Projects",
    scope: "page",
    keywords: ["workspace", "folder", "project model", "archive project", "remove project"],
  },
  {
    id: "page-source-control",
    title: "Source Control",
    description: "Inspect detected Git services and configure host-level worktree remote origin defaults.",
    section: "Data",
    path: "/settings/source-control",
    pageLabel: "Source Control",
    scope: "page",
    keywords: ["source control", "git", "github", "gitlab", "bitbucket", "forge", "pull request", "pr", "worktree", "origin", "branch"],
  },
  {
    id: "page-storage",
    title: "Storage",
    description: "Disk usage, automatic worktree cleanup retention rules, snapshots, and manual cleanup.",
    section: "Data",
    path: "/settings/storage",
    pageLabel: "Storage",
    targetId: "storage-worktrees",
    scope: "page",
    keywords: ["disk", "worktree cleanup", "retention", "snapshots", "delete now", "thread cleanup", "artifacts", "logs"],
  },
  {
    id: "page-archived",
    title: "Archived threads",
    description: "Browse and restore previously archived threads.",
    section: "Data",
    path: "/settings/archived",
    pageLabel: "Archived threads",
    scope: "page",
    keywords: ["archive", "unarchive", "restore", "threads", "history"],
  },
  {
    id: "page-developer",
    title: "Developer",
    description: "Live transport state, build metadata, store counts, provider health, and redacted diagnostic JSON.",
    section: "Advanced",
    path: "/settings/developer",
    pageLabel: "Developer",
    scope: "page",
    keywords: ["diagnostics", "telemetry", "debug", "connection", "outbox", "health", "snapshot", "json", "logs"],
  },
  {
    id: "page-about",
    title: "About",
    description: "App version, build stamp, updates status, and open-source notices.",
    section: "Advanced",
    path: "/settings/about",
    pageLabel: "About",
    scope: "page",
    keywords: ["updates", "version", "release", "build", "licenses", "open source", "changelog"],
  },
];

export const SETTINGS_SEARCH_ENTRIES: ReadonlyArray<SettingsSearchEntry> = [
  ...GENERAL_SETTINGS_SEARCH_ENTRIES,
  ...OTHER_SETTINGS_SEARCH_ENTRIES,
];

export function normalizeSettingsQuery(raw: string): string {
  return raw
    .normalize("NFKD")
    .replace(/\p{Diacritic}/gu, "")
    .toLowerCase()
    .replace(/[^\p{L}\p{N}/_-]+/gu, " ")
    .trim()
    .replace(/\s+/g, " ");
}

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
