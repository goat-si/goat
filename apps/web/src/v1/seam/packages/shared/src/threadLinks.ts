// Seam (G25-5): replaces @goat/shared/threadLinks (lifted verbatim at
// apps/web/src/v1/packages/shared/src/threadLinks.ts @916b5ccc1b2). Re-exports all v1 thread-link helpers
// unchanged, and extends parseThreadLinkHref to recognize Antigravity `conversation://<uuid>` links
// (case-insensitive UUID normalized to lowercase) so verbatim-lifted ChatMarkdown preserves and routes them
// through GOAT 2's MarkdownThreadLink seam without stripping them or handing them to the OS browser.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { ThreadId } from "@goat/contracts";
import * as v1 from "../../../../packages/shared/src/threadLinks.ts";

export * from "../../../../packages/shared/src/threadLinks.ts";

export const CONVERSATION_LINK_PROTOCOL = "conversation";
export const CONVERSATION_LINK_HREF_PREFIX = `${CONVERSATION_LINK_PROTOCOL}://`;

/** Antigravity conversation URI: `conversation://<uuid>` (case-insensitive, normalized to lowercase). */
export const CONVERSATION_LINK_HREF_RE =
  /^conversation:\/\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/i;

/** Parses a `conversation://<uuid>` href and returns the lowercase UUID, or null if invalid. */
export function parseConversationLinkHref(href: string): string | null {
  const match = CONVERSATION_LINK_HREF_RE.exec(href);
  return match ? match[1]!.toLowerCase() : null;
}

/** Formats a Markdown link back to a normalized `conversation://<uuid>` URI (for clipboard copy metadata). */
export function formatConversationLink(conversationId: string, label: string): string {
  const normalized = conversationId.trim().toLowerCase();
  const cleaned = label
    .replace(/[[\]\\\r\n]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  return `[${cleaned || normalized}](${CONVERSATION_LINK_HREF_PREFIX}${normalized})`;
}

/**
 * Parses both v1 `goat-thread://v1/<id>` / `t3-thread://v1/<id>` links and Antigravity `conversation://<uuid>`
 * links. Conversation links keep their canonical lowercase `conversation://<uuid>` token so MarkdownThreadLink
 * can distinguish them cleanly from standard thread links without re-parsing the message markdown.
 */
export function parseThreadLinkHref(href: string): ThreadId | null {
  const threadId = v1.parseThreadLinkHref(href);
  if (threadId !== null) return threadId;
  const conversationId = parseConversationLinkHref(href);
  if (conversationId !== null) {
    return ThreadId.make(`${CONVERSATION_LINK_HREF_PREFIX}${conversationId}`);
  }
  return null;
}
