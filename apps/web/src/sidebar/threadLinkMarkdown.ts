// The Markdown a thread's Copy thread link action and copy-thread shortcut put on the clipboard. Its own module (P14-5, devlog
// 2026-12-13-p14-5-web-entry-bundle-diet) so the shell seam's copy shortcut does not load sidebar/threadMenu.ts and, through
// it, packages/shared/src/threadLinks.ts, whose module builds its remark parsers when it loads. A thread on this machine
// gets the link packages/shared formatThreadLink writes (threadLinkMarkdown.test.ts keeps the two equal).
import { GOAT_THREAD_LINK_PROTOCOL } from "@goat2/contracts/legacyT3Names";
import { threadAppLinkUrl, threadLinkBase, type ThreadLinkBase } from "../lib/threadAppLinks.ts";
import type { Goat2SidebarCard as ThreadCard } from "./cardShell.ts";

/** A title as a link label: brackets, backslashes and line breaks would break the link (and the chip a paste makes of it). */
function linkLabel(title: string): string {
  return title.replace(/[[\]\\\r\n]/g, " ").replace(/\s+/g, " ").trim();
}

/**
 * Markdown for "Copy > Thread". #5665: in the desktop app or a browser the link is one a person can open from outside
 * GOAT, in the app's own channel scheme or at the page's origin (lib/threadAppLinks.ts), with the machine as a parameter
 * for another machine's thread; pasted into a composer it still becomes a thread chip (threadLinkPaste.ts). With no page
 * to link from: GOAT's thread link form for this machine's thread, and for a thread on another machine the
 * machine-scoped link the composer writes for a remote thread chip (`thread:<node>:<id>`, both parts URI-encoded;
 * client-runtime commandMethod.ts renderMappedReadableReference), which MarkdownThreadLink opens on that machine.
 */
export function threadLinkMarkdown(
  card: Pick<ThreadCard, "id" | "title"> & { readonly machine?: { readonly nodeId: string } | null | undefined },
  base: ThreadLinkBase | null = threadLinkBase(),
): string {
  const label = linkLabel(card.title) || card.id;
  if (base === null && card.machine) return `[Thread: ${label}](thread:${encodeURIComponent(card.machine.nodeId)}:${encodeURIComponent(card.id)})`;
  const href = base === null ? GOAT_THREAD_LINK_PROTOCOL + "://v1/" + card.id : threadAppLinkUrl(base, card.id, card.machine?.nodeId ?? null);
  return `[${label}](${/[()]/.test(href) ? "<" + href + ">" : href})`;
}
