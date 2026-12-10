// Moved to @goat2/client/fleet-interest. This re-export keeps the one importer left on the old path
// (apps/mobile/src/connection/platform.ts, held by an open PR) on the same module instance; delete it once that
// file imports @goat2/client/fleet-interest.
export * from "@goat2/client/fleet-interest";
