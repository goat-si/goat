// GOAT 2 seam (PERF-P0-05, lane goat2_perf_renderer): one thread sidebar row, v1's SortableThreadRow inside the GOAT 2
// hover preview, as ThreadSidebarList draws it.
import { memo, type ComponentProps } from "react";
import { persistenceEnabled } from "@goat2/client/persistence";
import { SortableThreadRow } from "../components/sidebar/SidebarThreadRow.tsx";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { SidebarThreadHoverPreview } from "../preview/SidebarThreadHoverPreview.tsx";
import { cloudRefOfRow } from "../ui-state/rowPlace.ts";
import { useUiStateStore } from "../uiStateStore.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";

function prewarmRowThread(client: HostClient, key: string): void {
  void import("../host/threadPrewarm.ts").then((m) => m.prewarmSidebarThread(client, key));
}

/** One sidebar row with its hover preview, memoized on flat props (PERF-P0-05): a card frame for another thread hands
 * an unchanged row the same props, so neither the preview nor v1's SortableThreadRow renders again (the open-thread
 * closure is built here, not in the list's render). */
export const SidebarRowItem = memo(function SidebarRowItem({ hoverCard, hoverKey, hoverDragging, onOpenHoverThread, ...row }: ComponentProps<typeof SortableThreadRow> & {
  readonly hoverCard: Goat2SidebarCard;
  readonly hoverKey: string;
  readonly hoverDragging: boolean;
  readonly onOpenHoverThread: (threadKey: string) => void;
}) {
  const client = useOptionalHostClient();
  const localVisitedAt = useUiStateStore((state) => (row.wokeAt == null ? undefined : state.threadLastVisitedAtById[hoverKey]));
  const wokeAt =
    row.wokeAt != null &&
    localVisitedAt !== undefined &&
    Number.isFinite(Date.parse(localVisitedAt)) &&
    Date.parse(localVisitedAt) >= Date.parse(row.wokeAt)
      ? null
      : row.wokeAt;
  return (
    <SidebarThreadHoverPreview threadId={hoverCard.id} environmentId={row.thread.environmentId} threadKey={hoverKey} threadTitle={hoverCard.title} card={hoverCard}
      isActive={row.isActive} dragging={hoverDragging} onPrewarm={client && !cloudRefOfRow(hoverCard.id) ? () => prewarmRowThread(client, hoverKey) : undefined} onOpenThread={(id) => onOpenHoverThread(threadKey(id, hoverCard.machine))}>
      <SortableThreadRow {...row} wokeAt={wokeAt}
        latestRunOutcome={hoverCard.latestRunOutcome ?? null}
        persistence={hoverCard.kind !== "bot" && !hoverCard.fenced && persistenceEnabled(hoverCard.engine.modelSelection)
          ? hoverCard.persistencePausedRunId ? "paused" : "on" : null} />
    </SidebarThreadHoverPreview>
  );
});
