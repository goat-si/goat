// Workspace reads only the Live panel needs: the thread preview and the recent threads of the target menu. Loaded with
// the panel (lazy), so the session chunk does not carry them. Every thread id here is the key this page stores the
// card by (host/threadIdentity.ts threadKey): a thread another machine holds keeps its machine, so opening, following
// or picking it never lands on a same-id thread of this host.
import { stripCitationTags } from "@goat2/client/goat-bot-preview-text";
import { stripInlineMarks } from "@goat2/client/inline-mark-text";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { truncateText } from "./liveVoiceContext.ts";

/** What the thread preview shows: bounded, redacted workspace data, rendered as text only. */
export interface LiveVoiceThreadPreviewData {
  /** The key the preview was opened with, never the card's raw id. */
  readonly threadId: string;
  readonly title: string;
  readonly status: string;
  readonly machineName: string | null;
  readonly branch: string | null;
  readonly excerpt: string | null;
}

export function readLiveVoiceThreadPreview(client: HostClient, threadId: string): LiveVoiceThreadPreviewData | null {
  const card = client.getSnapshot().state.cards[threadId];
  if (!card) return null;
  return {
    threadId,
    title: truncateText(card.title || card.id, 80),
    status: card.status,
    machineName: card.machine ? truncateText(card.machine.name || card.machine.nodeId, 48) : null,
    branch: card.workspace?.branch ? truncateText(card.workspace.branch, 64) : null,
    excerpt: card.latestAnswerExcerpt
      ? truncateText(stripCitationTags(stripInlineMarks(card.latestAnswerExcerpt)), 240)
      : null,
  };
}

/** The five most recent threads for the target menu, most recent first. */
export function recentLiveVoiceTargets(client: HostClient, limit = 5): readonly { readonly threadId: string; readonly title: string }[] {
  return Object.values(client.getSnapshot().state.cards)
    .filter((card) => !card.archivedAt)
    .sort((a, b) => (b.lastActivityAt ?? "").localeCompare(a.lastActivityAt ?? ""))
    .slice(0, limit)
    .map((card) => ({ threadId: threadKey(card.id, card.machine), title: truncateText(card.title || card.id, 64) }));
}
