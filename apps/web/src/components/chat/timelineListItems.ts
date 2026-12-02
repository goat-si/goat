import { readTimelinePosition, type RememberedTimelinePosition } from "./timelineScrollAnchoring";
import type { WorkGroupViewState } from "./timelineRowContext";
import type { MessagesTimelineRow } from "./MessagesTimeline.logic";

export function keyExtractor(item: MessagesTimelineRow) {
  return item.id;
}

// LegendList averages by type; finer buckets prevent inflated estimates and nested-update loops.
export function getItemType(item: MessagesTimelineRow) {
  if (item.kind === "message") {
    const len = item.message.text.length;
    const lengthBucket =
      len < 250 ? "short" : len < 2000 ? "0" : String(Math.floor(Math.log2(len / 1000)));
    const attachmentSuffix = (item.message.attachments?.length ?? 0) > 0 ? ":att" : "";
    return `message:${item.message.role}:${lengthBucket}${attachmentSuffix}`;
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
