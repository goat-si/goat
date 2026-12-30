// Side Chat needs the visible main composer's blocking reason and send order,
// with dock actions first and the thread's follow-up rule second.
import { useSyncExternalStore } from "react";
import type { ComposerContextRecord, QuotedMessage } from "@goat2/contracts-rs";

export interface MainComposerSend {
  /** Why the main composer could not send a follow-up now, or null when it could. */
  readonly blocked: string | null;
  /** Sends text as the main composer would; resolves false when it did not go out (the text stays where it is). */
  readonly send: (
    text: string,
    options?: { readonly contextRecords?: ReadonlyArray<ComposerContextRecord>; readonly quotedMessage?: QuotedMessage },
  ) => Promise<boolean>;
  /** Appends text to the composer's draft (after a space when the draft has text) and focuses the composer. */
  readonly insert: (text: string) => void;
  /** Replaces the composer's draft with text and focuses at end (used by "Edit from here" checkpoint rollback). */
  readonly replaceDraft?: (text: string) => void;
  /** Puts a quoted message above the draft and focuses the composer; false while its text answers a question. */
  readonly quote?: (quote: QuotedMessage) => boolean;
  readonly focusAtEnd?: () => void;
}

export function draftWithInsert(draft: string, text: string): string {
  if (draft === "") return text;
  return /\s$/.test(draft) ? draft + text : draft + " " + text;
}

export function askText(page: { readonly url: string; readonly title: string }): string {
  const title = page.title.trim();
  return title === "" || title === page.url ? page.url : title + " " + page.url;
}

/** The key the new-thread page's composer publishes under (it has no thread id yet). */
export const NEW_THREAD_COMPOSER = "goat2-new-thread";

const byThread = new Map<string, MainComposerSend>();
const listeners = new Set<() => void>();

export function publishMainComposer(threadId: string, composer: MainComposerSend): () => void {
  byThread.set(threadId, composer);
  for (const l of listeners) l();
  return () => {
    if (byThread.get(threadId) !== composer) return;
    byThread.delete(threadId);
    for (const l of listeners) l();
  };
}

export function useMainComposer(threadId: string | null): MainComposerSend | null {
  return useSyncExternalStore((l) => { listeners.add(l); return () => { listeners.delete(l); }; },
    () => (threadId === null ? null : byThread.get(threadId) ?? null), () => null);
}

/** The composer threadId published now, read outside render (a terminal dropped on a pane's composer, MUX-2). */
export function getMainComposer(threadId: string): MainComposerSend | null {
  return byThread.get(threadId) ?? null;
}
