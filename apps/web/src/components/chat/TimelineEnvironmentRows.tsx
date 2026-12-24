// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/TimelineEnvironmentRows.tsx @916b5cc. A cloud run is a thread's work handed to a cloud session (src/cloud-agents). Worktree setup rows never come in GOAT 2.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { CloudRunCard } from "@goat2/client/runtime/state/cloudTask";
import { cloudLinkOf } from "../../cloud-agents/cloudRunCard.ts";
import type { CloudThreadLink } from "../../cloud-agents/cloudThreadLinks.ts";
import { deferredSurface } from "../../deferredSurface.ts";

const DeferredCloudRunRow = deferredSurface<{ readonly link: CloudThreadLink }>(
  () => import("../../cloud-agents/CloudRunRow.tsx").then((m) => m.CloudRunRow),
  { failed: () => null },
);

export function CloudRunTimelineRow({ row }: { readonly row: { readonly card: CloudRunCard } }) {
  const link = cloudLinkOf(row.card);
  return link ? <DeferredCloudRunRow link={link} /> : null;
}

export function WorktreeSetupTimelineRow(_props: Record<string, unknown>): null {
  return null;
}
