// GOAT 2 seam (P1-04.1, GOAT 1 #3474): what was typed into a thread's open questions outlives the chat showing them.
// Opening a task from the bot chat unmounts it; coming back finds the answers, the question index and the message set
// aside for them (v1 keeps them in one draft scope above the route, GoatBotRouteDrafts.tsx:46-110). Kept per thread
// (and machine) for the page's life, never carried to another thread or computer.
// While a question is open the composer's draft IS its answer and the person's message waits here, so where that draft
// outlives the page (a verified desktop owner's) this goes with it: one more entry of the composer draft store, with
// its bounds, its writes and its rules between windows. Secret, sign-in and handoff cards never enter it.
import { useSyncExternalStore } from "react";
import type { QuotedMessage } from "@goat2/contracts-rs";
import type { PendingUserInputDraftAnswer } from "@goat2/client/user-input-draft";
import { composerDraftLoading, composerDraftUnread, getComposerDraft, setComposerDraftText, whenComposerDraftLoaded } from "../composer/composerDraftStore.ts";
import type { HostClient } from "../host/client.ts";
import { hostDraftScope, hostOwnerScopes } from "../host/hostIdentity.ts";
import { joinTyped, registerTypedCarrier } from "../host/ownerHandover.ts";
import { wordsBeside } from "../quote/quotedMessage.ts";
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
  /** The person's own message in this chat now: the one set aside, else the composer's text. This page only. */
  readonly own?: string | undefined;
  /** The composer draft store key of that message, whose quote stays with it. This page only. */
  readonly messageDraftKey?: string | null | undefined;
  /**
   * Puts the set-aside message back where a composer without a draft store key keeps its text. It holds the chat that made it,
   * unmounted or not, so it is here only while a question has that composer (its message may be empty).
   */
  readonly restore?: ((message: string) => void) | undefined;
}

/** Where a client's dock is kept in this page, and in the draft store for a verified desktop owner. */
export function dockKeys(client: HostClient, thread: ReadonlyArray<unknown>): { readonly key: string; readonly draftKey: string | null } {
  const owner = hostOwnerScopes.get(client);
  const key = JSON.stringify([owner ?? client.rendererSession, ...thread]);
  return { key, draftKey: owner ? `${owner}:dock:${key}` : null };
}

export const keptDocks = new Map<string, KeptDock>();
/** What the draft store held or got from this page, by draft key. */
const storedHere = new Map<string, string>();
/** Stored docks the disk did not give back: this page leaves them as they are, so a later one can still read them. */
const unread = new Set<string>();

/**
 * The stored dock is still being read back (a long message set aside for a question). Until it is here nobody knows
 * whether the composer's draft is an answer or a message: the dock takes, gives back and writes nothing.
 */
export function useDockLoading(draftKey: string | null | undefined): boolean {
  return useSyncExternalStore(
    (changed) => (draftKey && composerDraftLoading(draftKey) ? whenComposerDraftLoaded(draftKey, changed) : () => {}),
    () => (draftKey ? composerDraftLoading(draftKey) : false),
    () => false,
  );
}

/** This page's kept dock, else the one the draft store holds under `draftKey` (none: nothing outlives the page). */
export function keptDock(key: string, draftKey?: string | null): KeptDock | undefined {
  const here = keptDocks.get(key);
  if (here || !draftKey) return here;
  if (composerDraftUnread(draftKey)) unread.add(draftKey);
  const text = getComposerDraft(draftKey).text;
  storedHere.set(draftKey, text);
  try {
    const { drafts, indexes, message, shownMode } = JSON.parse(text) as KeptDock;
    return { drafts, indexes, message, shownMode };
  } catch {
    return undefined;
  }
}

/** The kept dock's values for a chat that mounts. Holding the dock itself would keep the chat before it alive, and that one the chat before. */
export function keptDockValues(key: string, draftKey?: string | null): Pick<KeptDock, "drafts" | "indexes" | "message" | "shownMode"> | undefined {
  const dock = keptDock(key, draftKey);
  return dock && { drafts: dock.drafts, indexes: dock.indexes, message: dock.message, shownMode: dock.shownMode };
}

/**
 * `open`: the requests still open, null while the host has not said. An answer to a closed one is not stored. Only what
 * this page changed is written, so a window that merely shows the thread never replaces what another one typed.
 */
export function keepDock(key: string, dock: KeptDock, draftKey: string | null | undefined, open: ReadonlyArray<{ readonly requestId: string }> | null): void {
  keptDocks.set(key, dock);
  if (!draftKey || unread.has(draftKey)) return;
  const text = stored(dock, open && new Set(open.map((request) => request.requestId)));
  if (text === (storedHere.get(draftKey) ?? "")) return;
  storedHere.set(draftKey, text);
  setComposerDraftText(draftKey, text);
}

function stored({ drafts, indexes, message, shownMode }: KeptDock, open: ReadonlySet<string> | null): string {
  const kept = Object.fromEntries(Object.entries(drafts).filter(([id]) => open === null || open.has(id)));
  if (message === null && shownMode === null && Object.keys(kept).length === 0) return "";
  return JSON.stringify({ drafts: kept, indexes, message, shownMode });
}

/**
 * The client goes while a question may be open: the message set aside goes back into its draft, so the draft is a message
 * again before anything else reads or moves it, and the typed answers wait here for the question to open again. Answers
 * typed under a client nobody was confirmed for then go to the window's next client, after an earlier one if it has any.
 */
registerTypedCarrier((from) => {
  const left: Array<{ readonly thread: ReadonlyArray<unknown>; readonly dock: KeptDock; readonly quote: QuotedMessage | undefined; readonly quoteKey: string | null }> = [];
  for (const [key, dock] of [...keptDocks]) {
    const thread = threadOf(key);
    if (thread === null) continue;
    const own = dockKeys(from, thread);
    if (own.key !== key) continue;
    if (dock.message !== null) {
      if (dock.messageDraftKey) setComposerDraftText(dock.messageDraftKey, dock.message);
      else dock.restore?.(dock.message);
    }
    const settled: KeptDock = { drafts: dock.drafts, indexes: dock.indexes, message: null, shownMode: null };
    keepDock(key, settled, own.draftKey, null);
    left.push({ thread, dock: { ...settled, own: dock.own }, ...quoteOf(from, dock.messageDraftKey) });
  }
  return (to) => {
    for (const { thread, dock, quote, quoteKey } of left) {
      const { key, draftKey } = dockKeys(to, thread);
      const join = () => {
        const earlier = keptDock(key, draftKey);
        // The app quit while a question held the composer: the draft there is its answer, the message still waits here.
        // "suspended" owns nothing, so the next commit puts either the open question's answer or the message in place.
        const scope = hostDraftScope(to);
        const kept = quoteKey !== null && scope !== null ? getComposerDraft(scope + quoteKey).quotedMessage : undefined;
        const own = wordsBeside(kept, quote, dock.own ?? "");
        const message = earlier?.message == null ? null : joinTyped(earlier.message, own);
        const drafts = joinAnswers(earlier?.drafts ?? {}, dock.drafts);
        keepDock(key, { drafts, indexes: { ...earlier?.indexes, ...dock.indexes }, message, shownMode: message === null ? null : "suspended" }, draftKey, null);
      };
      if (draftKey) whenComposerDraftLoaded(draftKey, join);
      else join();
    }
  };
});

/** The quote of the message in the composer draft key, and that key without the client's scope. */
function quoteOf(client: HostClient, key: string | null | undefined): { readonly quote: QuotedMessage | undefined; readonly quoteKey: string | null } {
  const scope = hostDraftScope(client);
  if (!key || scope === null || !key.startsWith(scope + ":")) return { quote: undefined, quoteKey: null };
  return { quote: getComposerDraft(key).quotedMessage, quoteKey: key.slice(scope.length) };
}

function threadOf(key: string): ReadonlyArray<unknown> | null {
  try {
    const parsed: unknown = JSON.parse(key);
    return Array.isArray(parsed) ? parsed.slice(1) : null;
  } catch {
    return null;
  }
}

function joinAnswers(earlier: DockDrafts, typed: DockDrafts): DockDrafts {
  const joined: DockDrafts = { ...earlier };
  for (const [request, answers] of Object.entries(typed)) {
    const before = joined[request] ?? {};
    joined[request] = { ...before };
    for (const [question, answer] of Object.entries(answers)) {
      const text = joinTyped(before[question]?.customAnswer ?? "", answer.customAnswer ?? "");
      joined[request][question] = { ...before[question], ...answer, ...(text ? { customAnswer: text } : {}) };
    }
  }
  return joined;
}

/** Tests: forget every kept dock (a fresh page). */
export function resetKeptRequestDocksForTests() {
  keptDocks.clear();
  storedHere.clear();
  unread.clear();
}
