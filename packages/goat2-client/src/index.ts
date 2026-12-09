// Public surface of @goat2/client. Each domain lists its named exports in a
// sub-barrel under ./exports/; the modules below are re-exported whole.
// A name must come from exactly one of these lines: a duplicate between two
// `export *` sources is ambiguous and TypeScript rejects it (TS2308).
export * from "./exports/cards.ts";
export * from "./exports/commands.ts";
export * from "./exports/computerUse.ts";
export * from "./exports/connection.ts";
export * from "./exports/fleet.ts";
export * from "./exports/memory.ts";
export * from "./exports/settings.ts";
export * from "./exports/subagents.ts";
export * from "./exports/threads.ts";
export * from "./hostClientCore.ts";
export * from "./hostClient/index.ts";
export * from "./hubPolicy.ts";
export * from "./onboarding/index.ts";
export * from "./videoInput.ts";
export * from "./prWatchWake.ts";
