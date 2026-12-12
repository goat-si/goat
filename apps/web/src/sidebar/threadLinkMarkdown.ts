// The Markdown a thread's Copy > Thread and the copy-thread shortcut put on the clipboard. Its own module (P14-5, devlog
// 2026-12-13-p14-5-web-entry-bundle-diet) so the shell seam's copy shortcut does not load sidebar/threadMenu.ts and, through
// it, packages/shared/src/threadLinks.ts, whose module builds its remark parsers when it loads. A thread on this machine
// gets the link packages/shared formatThreadLink writes (threadLinkMarkdown.test.ts keeps the two equal).
import { GOAT_THREAD_LINK_PROTOCOL } from "@goat2/contracts/legacyT3Names";
import type { Goat2SidebarCard as ThreadCard } from "./cardShell.ts";

/** A title as a link label: brackets, backslashes and line breaks would break the link (and the chip a paste makes of it). */
function linkLabel(title: string): string {
  return title.replace(/[[\]\\\r\n]/g, " ").replace(/\s+/g, " ").trim();
}

/**
 * Markdown for "Copy > Thread". A thread on this machine: GOAT's thread link form. A thread on another machine: the
 * machine-scoped link the composer writes for a remote thread chip (`thread:<node>:<id>`, both parts URI-encoded;
 * client-runtime commandMethod.ts renderMappedReadableReference), which MarkdownThreadLink opens on that machine
 * wherever it is pasted, so a bare id never resolves on the wrong machine.
 */
export function threadLinkMarkdown(card: Pick<ThreadCard, "id" | "title"> & { readonly machine?: { readonly nodeId: string } | null | undefined }): string {
  const label = linkLabel(card.title) || card.id;
  if (card.machine) return `[Thread: ${label}](thread:${encodeURIComponent(card.machine.nodeId)}:${encodeURIComponent(card.id)})`;
  const href = GOAT_THREAD_LINK_PROTOCOL + "://v1/" + card.id;
  return `[${label}](${/[()]/.test(href) ? "<" + href + ">" : href})`;
}
