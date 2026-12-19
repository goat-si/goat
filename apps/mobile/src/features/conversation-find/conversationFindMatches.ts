import { findThreadSearchOccurrences } from "@goat2/client/thread-search";

import { BoundedLruCache } from "../../lib/boundedLruCache";
import type { ThreadFeedEntry } from "../../lib/threadActivityTypes";
import { stripConversationLinkTargets } from "./conversationFindLinks";

/** One searchable message: its id (the jump target) and the text the reader sees. */
export interface FindEntry {
  readonly id: string;
  readonly text: string;
}

/** The n-th occurrence of the query in a message, in conversation order. */
export interface FindMatch {
  readonly entryId: string;
  readonly occurrence: number;
  /** Where it starts in the message's plain text, for the excerpt. */
  readonly offset: number;
  readonly length: number;
  readonly plain: string;
}

// The plain text of a message is computed once per distinct text, not per keystroke: a long
// conversation is folded only when it changes. Kept bounded so old threads do not pile up.
const PLAIN_CACHE_LIMIT = 2000;
// Preserve the existing 2,000-message working set while limiting retained text to 8 MiB.
export const plainCache = new BoundedLruCache<string, string>(
  PLAIN_CACHE_LIMIT, 8 * 1024 * 1024, (key, value) => 2 * (key.length + value.length),
);

/**
 * What a reader sees of a markdown message, closely enough for find: link and image targets,
 * code fence lines' markers, emphasis, inline code ticks, heading and quote markers go. GOAT 1's
 * find walks the rendered markdown tree (`@goat2/shared/threadFindText`); that pipeline is too
 * heavy to run over a whole conversation on a phone.
 */
export function plainFindText(markdown: string): string {
  const cached = plainCache.get(markdown);
  if (cached !== undefined) return cached;
  const withoutTargets = stripConversationLinkTargets(
    markdown.replace(/^[ \t]*(?:```|~~~)[^\n]*(?:\n|$)/gm, ""),
  );
  const plain = withoutTargets
    .replace(/^[ \t]{0,3}(?:#{1,6}[ \t]+|>[ \t]?)/gm, "")
    .replace(/\*\*|__|~~|`/g, "");
  plainCache.set(markdown, plain);
  return plain;
}

/** Every occurrence of `query` in `entries`, in order (GOAT 1's case and apostrophe folding). */
export function findConversationMatches(
  entries: ReadonlyArray<FindEntry>,
  query: string,
): ReadonlyArray<FindMatch> {
  if (query.trim().length === 0) return [];
  const matches: FindMatch[] = [];
  for (const entry of entries) {
    const plain = plainFindText(entry.text);
    const offsets = findThreadSearchOccurrences(plain, query);
    for (let occurrence = 0; occurrence < offsets.length; occurrence += 1) {
      matches.push({
        entryId: entry.id,
        occurrence,
        offset: offsets[occurrence] ?? 0,
        length: query.length,
        plain,
      });
    }
  }
  return matches;
}

/** The next (+1) or previous (-1) match, wrapping at either end. */
export function stepFindIndex(index: number, count: number, delta: number): number {
  if (count <= 0) return 0;
  return (((index + delta) % count) + count) % count;
}

const EXCERPT_RADIUS = 32;

/** A line around the match for the bar, so the reader sees what matched even inside a long reply. */
export function findExcerpt(match: FindMatch): {
  readonly before: string;
  readonly match: string;
  readonly after: string;
} {
  const { plain, offset, length } = match;
  const start = Math.max(0, offset - EXCERPT_RADIUS);
  const end = Math.min(plain.length, offset + length + EXCERPT_RADIUS);
  const flat = (text: string) => text.replace(/\s+/g, " ");
  return {
    before: (start > 0 ? "…" : "") + flat(plain.slice(start, offset)),
    match: flat(plain.slice(offset, offset + length)),
    after: flat(plain.slice(offset + length, end)) + (end < plain.length ? "…" : ""),
  };
}

/** A thread's messages; the id is the message id the feed scrolls to. */
export function threadFindEntries(feed: ReadonlyArray<ThreadFeedEntry>): ReadonlyArray<FindEntry> {
  const entries: FindEntry[] = [];
  for (const entry of feed) {
    if (entry.type === "message" && entry.message.text.length > 0) {
      entries.push({ id: entry.id, text: entry.message.text });
    }
  }
  return entries;
}

/** A bot chat's messages: the person's and the bot's rows that carry text. */
export function botFindEntries(
  items: ReadonlyArray<{ readonly kind: string; readonly id: string; readonly text?: unknown }>,
): ReadonlyArray<FindEntry> {
  const entries: FindEntry[] = [];
  for (const item of items) {
    if ((item.kind === "user" || item.kind === "bot") && typeof item.text === "string" && item.text.length > 0) {
      entries.push({ id: item.id, text: item.text });
    }
  }
  return entries;
}
