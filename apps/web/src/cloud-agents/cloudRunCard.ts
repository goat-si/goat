// The timeline's cloud-run row for a thread whose work went to a cloud session. The timeline places the row (rowPlacement.ts
// placeCloudRunCard). Its phase never says "running": that would take the place of the thread's own working row.
import type { CloudRunCard } from "@goat2/client/runtime/state/cloudTask";
import type { CloudThreadLink } from "./cloudThreadLinks.ts";

export interface LinkedCloudCard extends CloudRunCard { readonly link: CloudThreadLink }

const NOTHING_HIDDEN: ReadonlySet<string> = new Set();
const cards = new WeakMap<CloudThreadLink, LinkedCloudCard>();

/** One card per link, with the provider's id: CloudRunRow has the name, and the timeline loads without the names. One card, so the row stays the same row while the thread streams. */
export function linkedCloudCard(link: CloudThreadLink | null): LinkedCloudCard | null {
  if (!link) return null;
  const known = cards.get(link);
  if (known) return known;
  const card: LinkedCloudCard = {
    link, runId: null, provider: link.provider, phase: "unknown", title: link.provider, message: null, stages: [], startedAt: link.at, endedAt: null, taskUrl: null, prUrl: null,
    branch: null, source: null, localChangesNotice: null, hiddenItemIds: NOTHING_HIDDEN, hiddenMessageIds: NOTHING_HIDDEN, resultMessageId: null, retry: null,
  };
  cards.set(link, card);
  return card;
}

export const cloudLinkOf = (card: CloudRunCard): CloudThreadLink | null => (card as Partial<LinkedCloudCard>).link ?? null;
