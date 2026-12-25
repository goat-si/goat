// GOAT 2 seam (P1-04.1, GOAT 1 #3474): what was typed into a thread's open questions outlives the chat showing them.
// Opening a task from the bot chat unmounts it; coming back finds the answers, the question index and the message set
// aside for them (v1 keeps them in one draft scope above the route, GoatBotRouteDrafts.tsx:46-110). Kept per thread
// (and machine) for the page's life, never carried to another thread or computer.
import type { PendingUserInputDraftAnswer } from "@goat2/client/user-input-draft";
import type { PendingArrivals } from "./pendingArrivals.ts";

export type DockDrafts = Record<string, Record<string, PendingUserInputDraftAnswer>>;

/** One thread's typed answers, question index and set-aside message, as its last mounted dock left them. */
export interface KeptDock {
  readonly drafts: DockDrafts;
  readonly indexes: Record<string, number>;
  readonly message: string | null;
  readonly shownMode: string | null;
  /** A dock that lists its requests: the open one and what is new, so coming back finds the same question open. */
  readonly arrivals?: PendingArrivals | undefined;
}

export const keptDocks = new Map<string, KeptDock>();

/** Tests: forget every kept dock (a fresh page). */
export function resetKeptRequestDocksForTests() {
  keptDocks.clear();
}
