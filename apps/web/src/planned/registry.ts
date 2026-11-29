// Planned surfaces (structure/60_planned.md). One registry so a shell is found and removed in one place:
// when the owner flips a row to live, delete its entry here and the shell that uses it.
export type PlannedState = "planned" | "undecided";
export const PLANNED = {
  "runtime-picker-other": { state: "planned", what: "Run a bot on Claude, Antigravity, OpenCode or Pi" },
  multiplexer: { state: "planned", what: "Open threads side by side in panes" },
  "library-memory": { state: "undecided", what: "Browse and edit what bots remember" },
  machines: { state: "planned", what: "Pick and wake the machines your bots run on" },
  search: { state: "planned", what: "Search across bots and threads" },
  "settings-accounts": { state: "planned", what: "Accounts, providers and sign-in" },
  "settings-section": { state: "planned", what: "This part of Settings" },
  "terminal-lens": { state: "planned", what: "See a thread as its terminal" },
  activity: { state: "planned", what: "What every bot did, as a feed" },
  usage: { state: "planned", what: "Usage and cost per bot and provider" },
  "pull-requests": { state: "planned", what: "Pull requests your bots opened or reviewed" },
  routines: { state: "planned", what: "Schedules and triggers that start bots" },
  notifications: { state: "planned", what: "Notifications and the activity view" },
  share: { state: "planned", what: "Share a bot or thread" },
  attachments: { state: "planned", what: "Attach files and images" },
  voice: { state: "planned", what: "Talk instead of typing" },
  "thread-filters": { state: "planned", what: "Filter and group threads into folders" },
  "bot-settings": { state: "planned", what: "Change a bot's name, face, job and runtime" },
  // Right panel tabs (P3-W frame): each lane replaces its surface's shell with the real page.
  "panel-browser": { state: "planned", what: "Browse the web in this tab, with your bots (P3-B)" },
  "panel-terminal": { state: "planned", what: "A terminal in this tab; the drawer below works now (P3-T)" },
  "panel-files": { state: "planned", what: "Browse and read the thread's files (P3-F)" },
  "panel-diff": { state: "planned", what: "Review the thread's changes (P3-D)" },
  "panel-pull-requests": { state: "planned", what: "The thread's pull requests (P3-G)" },
  "panel-device": { state: "planned", what: "Watch an iOS Simulator or Android Emulator" },
  "panel-side-chat": { state: "planned", what: "Ask a side question without touching the thread (P3-T)" },
} as const satisfies Record<string, { state: PlannedState; what: string }>;
export type PlannedId = keyof typeof PLANNED;
export const plannedTooltip = (id: PlannedId) => `${PLANNED[id].what} · not built yet`;
