// Seam (G25-5): replaces @goat2/shared/threadLinks (lifted verbatim at
// packages/shared/src/threadLinks.ts, used in place, @916b5ccc1b2). Re-exports all v1 thread-link helpers
// unchanged, and extends parseThreadLinkHref to recognize Antigravity `conversation://<uuid>` links
// (case-insensitive UUID normalized to lowercase) so verbatim-lifted ChatMarkdown preserves and routes them
// through GOAT 2's MarkdownThreadLink seam without stripping them or handing them to the OS browser.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { ThreadId } from "@goat2/contracts";
import * as v1 from "@goat2/shared/threadLinks";
import { codexSessionOfHref } from "@goat2/client/thread-link-paste";
import { parseThreadAppLinkHref } from "./threadAppLinks.ts";

export * from "@goat2/shared/threadLinks";

export const CONVERSATION_LINK_PROTOCOL = "conversation";
export const CONVERSATION_LINK_HREF_PREFIX = `${CONVERSATION_LINK_PROTOCOL}://`;
export const COMPOSER_THREAD_LINK_PREFIX = "thread:";
/** The Codex app's own thread link (#7315): `codex://threads/<session uuid>`. MarkdownThreadLink finds the thread. */
export const CODEX_THREAD_LINK_PREFIX = "codex://threads/";

/** Antigravity conversation URI: `conversation://<uuid>` (case-insensitive, normalized to lowercase). */
export const CONVERSATION_LINK_HREF_RE =
  /^conversation:\/\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/i;

function safeDecode(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

/** Parses a composer thread link (`thread:<id>` or `thread:<host>:<id>`) into `{ host?, threadId }`. */
export function parseComposerThreadLinkHref(
  href: string,
): { readonly host: string | null; readonly threadId: string } | null {
  if (!href.startsWith(COMPOSER_THREAD_LINK_PREFIX)) return null;
  const rest = href.slice(COMPOSER_THREAD_LINK_PREFIX.length);
  if (!rest || /\s/.test(rest)) return null;
  const colonIdx = rest.indexOf(":");
  if (colonIdx === 0) return null;
  if (colonIdx > 0) {
    const rawHost = safeDecode(rest.slice(0, colonIdx)).trim();
    const rawId = safeDecode(rest.slice(colonIdx + 1)).trim();
    if (!rawHost || !rawId) return null;
    return { host: rawHost === "goat2-local" ? null : rawHost, threadId: rawId };
  }
  const threadId = safeDecode(rest).trim();
  return threadId ? { host: null, threadId } : null;
}

/** Parses a scoped token returned by `parseThreadLinkHref` for remote composer thread chips (`thread:<host>:<id>`). */
export function parseScopedThreadLinkToken(
  token: string,
): { readonly host: string; readonly threadId: string } | null {
  const parsed = parseComposerThreadLinkHref(token);
  return parsed && parsed.host ? { host: parsed.host, threadId: parsed.threadId } : null;
}

/** Parses a `conversation://<uuid>` href and returns the lowercase UUID, or null if invalid. */
export function parseConversationLinkHref(href: string): string | null {
  const match = CONVERSATION_LINK_HREF_RE.exec(href);
  const conversationId = match?.[1];
  return conversationId === undefined ? null : conversationId.toLowerCase();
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
 * Parses v1 `goat-thread://v1/<id>` / `t3-thread://v1/<id>` links, composer `thread:<id>` / `thread:<host>:<id>`
 * chips, and Antigravity `conversation://<uuid>` links. Remote composer chips keep a canonical
 * `thread:<encodedHost>:<encodedId>` token so MarkdownThreadLink routes to the remote machine instead of local. A Codex app
 * link stays itself, in lower case: which thread it names depends on the threads this app holds.
 */
export function parseThreadLinkHref(href: string): ThreadId | null {
  const threadId = v1.parseThreadLinkHref(href);
  if (threadId !== null) return threadId;
  const composerThread = parseComposerThreadLinkHref(href);
  if (composerThread !== null) {
    if (composerThread.host) {
      return ThreadId.make(
        `${COMPOSER_THREAD_LINK_PREFIX}${encodeURIComponent(composerThread.host)}:${encodeURIComponent(composerThread.threadId)}`,
      );
    }
    return ThreadId.make(composerThread.threadId);
  }
  const conversationId = parseConversationLinkHref(href);
  if (conversationId !== null) {
    return ThreadId.make(`${CONVERSATION_LINK_HREF_PREFIX}${conversationId}`);
  }
  const codexSession = codexSessionOfHref(href);
  if (codexSession !== null) return ThreadId.make(CODEX_THREAD_LINK_PREFIX + codexSession);
  // #5665: the link Copy > Thread link writes (this desktop channel's scheme, or this page's origin), as text in a message.
  const appLink = parseThreadAppLinkHref(href);
  if (appLink !== null) {
    return ThreadId.make(
      appLink.machineId === null
        ? appLink.threadId
        : `${COMPOSER_THREAD_LINK_PREFIX}${encodeURIComponent(appLink.machineId)}:${encodeURIComponent(appLink.threadId)}`,
    );
  }
  return null;
}
