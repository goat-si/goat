// What the person decides about a job the host runs or proposes (Live v2). The host holds the job: this page only names
// it, and an approval names the exact payload that was on the card.
import type { LiveV2Channel } from "./liveVoiceV2.ts";
import { getLiveActivity } from "./liveVoiceTimeline.ts";

export interface LiveHostJobs {
  /** True when the card belongs to a host job, whether or not a decision went out. */
  readonly approve: (id: string, revision: number) => boolean;
  readonly decline: (id: string, revision: number | undefined) => void;
  readonly cancel: (id: string) => void;
  /** Decisions on the way when a socket was lost may never have arrived: they can be made again. */
  readonly reset: () => void;
}

export function createLiveHostJobs(channel: () => LiveV2Channel | null): LiveHostJobs {
  // The card shows the request until the host answers. A second press in between must not become a second decision.
  const decided = new Set<string>();
  const decide = (id: string, revision: number | undefined, approve: boolean) => {
    const item = getLiveActivity(id);
    if (item?.state !== "needs_approval" || !item.requestId || decided.has(item.requestId)) return;
    if (revision !== undefined && item.revision !== revision) return;
    if (!item.actions?.includes(approve ? "approve" : "decline")) return;
    const digest = item.approval?.digest;
    if (approve && !digest) return;
    const sent = channel()?.control("decide", { requestId: item.requestId, approve, ...(approve && digest ? { approvalDigest: digest } : {}) });
    if (sent) decided.add(item.requestId);
  };
  return {
    approve(id, revision) {
      if (!getLiveActivity(id)?.approval?.digest) return false;
      decide(id, revision, true);
      return true;
    },
    decline: (id, revision) => decide(id, revision, false),
    cancel(id) {
      if (getLiveActivity(id)?.actions?.includes("cancel")) channel()?.control("cancel_job", { jobId: id });
    },
    reset: () => decided.clear(),
  };
}
