import { readTimelinePosition, type RememberedTimelinePosition } from "./timelineScrollAnchoring";
import type { WorkGroupViewState } from "./timelineRowContext";
import type { MessagesTimelineRow } from "./MessagesTimeline.logic";

export function keyExtractor(item: MessagesTimelineRow) {
  return item.id;
}

// LegendList averages and pools containers by type; log2 message buckets preserve container recycling (including media unpinning) while splitting expanded work groups and plan lengths.
export function getItemType(item: MessagesTimelineRow) {
  if (item.kind === "message") {
    const bucket = Math.max(0, Math.floor(Math.log2(item.message.text.length / 1000)));
    return `message:${item.message.role}:${bucket}`;
  }
  if (item.kind === "work") {
    return item.isExpandedToolGroup ? "work:expanded" : "work:compact";
  }
  if (item.kind === "proposed-plan") {
    const len = item.proposedPlan.planMarkdown.length;
    const sizeBucket = len < 800 ? "s" : len < 3000 ? "m" : "l";
    return `proposed-plan:${sizeBucket}`;
  }
  return item.kind;
}

export function timelineListStateFor(identity: string): {
  readonly identity: string;
  readonly rememberedPosition: RememberedTimelinePosition | undefined;
  readonly workGroupViewState: WorkGroupViewState;
} {
  const rememberedPosition = readTimelinePosition(identity);
  return {
    identity,
    rememberedPosition,
    workGroupViewState: rememberedPosition?.disclosures?.workGroupState ?? {
      scrollPositions: new Map(),
      expandedEntries: new Set(),
    },
  };
}
