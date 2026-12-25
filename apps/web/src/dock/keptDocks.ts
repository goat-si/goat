// GOAT 2 seam (P1-04.1, GOAT 1 #3474): what was typed into a thread's open questions outlives the chat showing them.
// Opening a task from the bot chat unmounts it; coming back finds the answers, the question index and the message set
// aside for them (v1 keeps them in one draft scope above the route, GoatBotRouteDrafts.tsx:46-110). Kept per thread
// (and machine) for the page's life, never carried to another thread or computer.
// While a question is open the composer's draft IS its answer and the person's message waits here, so where that draft
// outlives the page (a verified desktop owner's) this goes with it: one more entry of the composer draft store, with
// its bounds, its writes and its rules between windows. Secret, sign-in and handoff cards never enter it.
import type { PendingUserInputDraftAnswer } from "@goat2/client/user-input-draft";
import { getComposerDraft, setComposerDraftText } from "../composer/composerDraftStore.ts";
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
/** What the draft store held or got from this page, by draft key. */
const storedHere = new Map<string, string>();

/** This page's kept dock, else the one the draft store holds under `draftKey` (null: nothing outlives the page). */
export function keptDock(key: string, draftKey: string | null): KeptDock | undefined {
  const here = keptDocks.get(key);
  if (here || draftKey === null) return here;
  const text = getComposerDraft(draftKey).text;
  storedHere.set(draftKey, text);
  try {
    const { drafts, indexes, message, shownMode } = JSON.parse(text) as KeptDock;
    return { drafts, indexes, message, shownMode };
  } catch {
    return undefined;
  }
}

/**
 * `open`: the requests still open, null while the host has not said. An answer to a closed one is not stored. Only what
 * this page changed is written, so a window that merely shows the thread never replaces what another one typed.
 */
export function keepDock(key: string, dock: KeptDock, draftKey: string | null, open: ReadonlySet<string> | null): void {
  keptDocks.set(key, dock);
  if (draftKey === null) return;
  const text = stored(dock, open);
  if (text === (storedHere.get(draftKey) ?? "")) return;
  storedHere.set(draftKey, text);
  setComposerDraftText(draftKey, text);
}

function stored({ drafts, indexes, message, shownMode }: KeptDock, open: ReadonlySet<string> | null): string {
  const kept = Object.fromEntries(Object.entries(drafts).filter(([id]) => open === null || open.has(id)));
  if (message === null && shownMode === null && Object.keys(kept).length === 0) return "";
  return JSON.stringify({ drafts: kept, indexes, message, shownMode });
}

/** Tests: forget every kept dock (a fresh page). */
export function resetKeptRequestDocksForTests() {
  keptDocks.clear();
  storedHere.clear();
}
