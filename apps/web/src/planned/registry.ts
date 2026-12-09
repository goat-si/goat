// Planned surfaces. One registry so a shell is found and removed in one place:
// when a surface becomes live, delete its entry here and the shell that uses it.
export type PlannedState = "planned" | "undecided";
export const PLANNED = {
  activity: { state: "planned" as PlannedState, what: "What every bot did, as a feed" },
  // File viewers not yet wired (office documents; archives and SQLite need jszip and sql.js).
  "files-office": { state: "planned", what: "Preview Word, Excel and PowerPoint files" },
  "files-archive": { state: "planned", what: "List what is inside zip archives and SQLite files" },
} as const satisfies Record<string, { state: PlannedState; what: string }>;
export type PlannedId = keyof typeof PLANNED;
export const plannedTooltip = (id: PlannedId) => `${PLANNED[id].what} · not built yet`;
