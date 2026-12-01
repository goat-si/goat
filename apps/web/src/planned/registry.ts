// Planned surfaces. One registry so a shell is found and removed in one place:
// when a surface becomes live, delete its entry here and the shell that uses it.
export type PlannedState = "planned" | "undecided";
export const PLANNED = {
  multiplexer: { state: "planned", what: "Open threads side by side in panes" },
  "library-memory": { state: "undecided", what: "Browse and edit what bots remember" },
  machines: { state: "planned", what: "Pick and wake the machines your bots run on" },
  "settings-section": { state: "planned", what: "This part of Settings" },
  activity: { state: "planned", what: "What every bot did, as a feed" },
  // Dynamically bypassed when host_status.forge === true; delete once forge host is always active.
  "pull-requests": { state: "planned", what: "Pull requests your bots opened or reviewed" },
  routines: { state: "planned", what: "Schedules and triggers that start bots" },
  share: { state: "planned", what: "Share a bot or thread" },
  "bot-settings": { state: "planned", what: "Change a bot's name, face, job and runtime" },
  // File viewers not yet wired (office documents; archives and SQLite need jszip and sql.js).
  "files-office": { state: "planned", what: "Preview Word, Excel and PowerPoint files" },
  "files-archive": { state: "planned", what: "List what is inside zip archives and SQLite files" },
  // Right panel tabs whose pages have not landed yet (panel-pull-requests is dynamically live when host_status.forge === true).
  "panel-pull-requests": { state: "planned", what: "The thread's pull requests" },
  "panel-device": { state: "planned", what: "Watch an iOS Simulator or Android Emulator" },
  // Settings > Machines controls that are not yet wired on the host.
  "machines-run-agents": { state: "planned", what: "Choose whether this Mac runs agents" },
  "machines-connect": { state: "planned", what: "Let phones and computers pair with this Mac" },
  "machines-phone-notifications": { state: "planned", what: "Send bot activity to your phone" },
  "machines-pairing": { state: "planned", what: "Pair and revoke devices" },
  "machines-add": { state: "planned", what: "Add a machine over SSH or a pairing link" },
  "machines-details": { state: "planned", what: "Port, routes, webhooks and the MCP URL of this machine" },
} as const satisfies Record<string, { state: PlannedState; what: string }>;
export type PlannedId = keyof typeof PLANNED;
export const plannedTooltip = (id: PlannedId) => `${PLANNED[id].what} · not built yet`;
