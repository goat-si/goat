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
  // Thread header buttons (P3-W, PRD part3/sidebar.md R0) until their slices land.
  "thread-notes": { state: "planned", what: "Notes for this thread" },
  "thread-details": { state: "planned", what: "This thread's workspace, git and agents" },
  "bot-settings": { state: "planned", what: "Change a bot's name, face, job and runtime" },
  // Right panel tabs (P3-W frame): each lane replaces its surface's shell with the real page.
  "panel-files": { state: "planned", what: "Read and edit the picked file in this tab (P3-F)" },
  // File viewers that come with later P3-F slices (office documents; archives and SQLite need jszip and sql.js).
  "files-office": { state: "planned", what: "Preview Word, Excel and PowerPoint files (P3-F)" },
  "files-archive": { state: "planned", what: "List what is inside zip archives and SQLite files (P3-F)" },
  "panel-diff": { state: "planned", what: "Review the thread's changes (P3-D)" },
  "panel-pull-requests": { state: "planned", what: "The thread's pull requests (P3-G)" },
  "panel-device": { state: "planned", what: "Watch an iOS Simulator or Android Emulator" },
  // Settings › Machines (Paper M1, owner 2026-11-30): drawn as the board shows them; the owning lanes wire them.
  "machines-run-agents": { state: "planned", what: "Choose whether this Mac runs agents (R-L)" },
  "machines-connect": { state: "planned", what: "Let phones and computers pair with this Mac (R-D)" },
  "machines-phone-notifications": { state: "planned", what: "Send bot activity to your phone (R-A)" },
  "machines-pairing": { state: "planned", what: "Pair and revoke devices (R-A)" },
  "machines-add": { state: "planned", what: "Add a machine over SSH or a pairing link (R-D)" },
  "machines-details": { state: "planned", what: "Port, routes, webhooks and the MCP URL of this machine (R-L)" },
} as const satisfies Record<string, { state: PlannedState; what: string }>;
export type PlannedId = keyof typeof PLANNED;
export const plannedTooltip = (id: PlannedId) => `${PLANNED[id].what} · not built yet`;
