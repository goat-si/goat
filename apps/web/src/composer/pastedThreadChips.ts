// Pasted thread links become thread chips in the composer (owner 2026-12-10): "Copy thread" writes a link, and pasting
// it (or an agent's `goat-thread://` link) stacks a removable chip naming the thread and, for another machine, its
// machine. The chip sends as the composer's thread reference, so the agent gets the thread's context record.
import type { MachineRef } from "@goat2/contracts-rs";
import { shortThreadIdLabel } from "@goat2/client/remote-reports";
import type { PastedThreadLink } from "@goat2/client/thread-link-paste";
import { codexThreadLinkKey, resolveThreadLinkKey, threadKey } from "../host/threadIdentity.ts";
import { createThreadChipAttrs, type ThreadChipAttrs } from "./composerChipNodes.tsx";

export interface PastedThreadCard {
  readonly id: string;
  readonly title: string;
  readonly machine?: MachineRef | null | undefined;
  readonly engineRef?: { readonly driver: string; readonly id: string } | null | undefined;
}

/**
 * The chip a pasted link makes. A machine-scoped link names its machine and stays there; GOAT's link resolves like a
 * chat link (this machine's thread, else the one other machine holding the id, none when two do). The title is the
 * held card's, else the link's, else a short id. Two other machines holding the id: null, the link stays text (GOAT 1
 * threadLinks.ts resolveThreadLinkRef; chat links fail closed the same way). A Codex app link makes a chip only for a
 * thread that is here (#7315); otherwise it stays the text the person pasted.
 */
export function pastedThreadChipAttrs(
  link: PastedThreadLink,
  cards: Readonly<Record<string, PastedThreadCard | undefined>>,
): ThreadChipAttrs | null {
  if (link.codexSession !== undefined) {
    const card = cards[codexThreadLinkKey(cards, link.codexSession, null) ?? ""];
    return card ? createThreadChipAttrs(card.id, card.title.trim() || link.title || shortThreadIdLabel(card.id), card.machine ?? null) : null;
  }
  const fallbackTitle = link.title ?? shortThreadIdLabel(link.threadId);
  if (link.host !== null) {
    const card = cards[threadKey(link.threadId, { nodeId: link.host })];
    return createThreadChipAttrs(link.threadId, card?.title.trim() || fallbackTitle, card?.machine ?? link.host);
  }
  const resolved = resolveThreadLinkKey(cards, [link.threadId], null);
  if (resolved.ambiguous) return null;
  const card = resolved.held ? cards[resolved.key] : undefined;
  return createThreadChipAttrs(card?.id ?? link.threadId, card?.title.trim() || fallbackTitle, card?.machine ?? null);
}
