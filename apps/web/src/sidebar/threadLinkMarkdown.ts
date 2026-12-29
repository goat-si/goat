// Keep the copy shortcut independent of threadMenu and markdown/threadLinks
// so neither enters the initial bundle. threadLinkMarkdown.test.ts checks local link parity.
import { GOAT_THREAD_LINK_PROTOCOL } from "@goat2/contracts/legacyT3Names";
import { threadAppLinkUrl, threadLinkBase, type ThreadLinkBase } from "../lib/threadAppLinks.ts";
import type { Goat2SidebarCard as ThreadCard } from "./cardShell.ts";

/** A title as a link label: brackets, backslashes and line breaks would break the link (and the chip a paste makes of it). */
function linkLabel(title: string): string {
  return title.replace(/[[\]\\\r\n]/g, " ").replace(/\s+/g, " ").trim();
}

/** Use links that open from outside GOAT and paste as thread chips.
 * Without a page, use the local protocol or thread:<node>:<id> with both parts URI-encoded. */
export function threadLinkMarkdown(
  card: Pick<ThreadCard, "id" | "title"> & { readonly machine?: { readonly nodeId: string } | null | undefined },
  base: ThreadLinkBase | null = threadLinkBase(),
): string {
  const label = linkLabel(card.title) || card.id;
  if (base === null && card.machine) return `[Thread: ${label}](thread:${encodeURIComponent(card.machine.nodeId)}:${encodeURIComponent(card.id)})`;
  const href = base === null ? GOAT_THREAD_LINK_PROTOCOL + "://v1/" + card.id : threadAppLinkUrl(base, card.id, card.machine?.nodeId ?? null);
  return `[${label}](${/[()]/.test(href) ? "<" + href + ">" : href})`;
}
