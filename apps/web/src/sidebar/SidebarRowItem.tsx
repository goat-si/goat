// GOAT 2 seam (PERF-P0-05, lane goat2_perf_renderer): one thread sidebar row, v1's SortableThreadRow inside the GOAT 2
// hover preview, as ThreadSidebarList draws it.
import { memo, useRef, useState, type ComponentProps, type ReactNode } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { persistenceEnabled } from "@goat2/client/persistence";
import { SortableThreadRow } from "../components/sidebar/SidebarThreadRow.tsx";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { SidebarThreadHoverPreview } from "../preview/SidebarThreadHoverPreview.tsx";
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
      isActive={row.isActive} dragging={hoverDragging} onPrewarm={client ? () => prewarmRowThread(client, hoverKey) : undefined} onOpenThread={(id) => onOpenHoverThread(threadKey(id, hoverCard.machine))}>
      <SortableThreadRow {...row} wokeAt={wokeAt}
        persistence={hoverCard.kind !== "bot" && !hoverCard.fenced && persistenceEnabled(hoverCard.engine.modelSelection)
          ? hoverCard.persistencePausedRunId ? "paused" : "on" : null} />
    </SidebarThreadHoverPreview>
  );
});

/**
 * A closed launch group draws only its summary and dots, from each child's fold state (Goat2SidebarLaunchGroup.tsx).
 * While those states stay the same its element is reused (PERF-P0-05), so a folded thread's card frame that changes
 * nothing the group draws leaves the launcher's memoized row alone. An open group is drawn fresh: it lists the rows.
 * The toggle and show-all handlers are made once and call the latest groups, so a reused element never acts on an old
 * route.
 */
export function useClosedLaunchGroups(
  groups: { readonly toggle: (parentKey: string) => void; readonly showAll: (parentKey: string) => void },
  childState: (childKey: string) => string,
) {
  const groupsRef = useLatestRef(groups);
  const [actions] = useState(() => ({
    toggleGroup: (parentKey: string) => groupsRef.current.toggle(parentKey),
    showAllGroup: (parentKey: string) => groupsRef.current.showAll(parentKey),
  }));
  const closed = useRef(new Map<string, { readonly summary: string; readonly element: ReactNode }>());
  const launchGroupOf = (parentKey: string, childKeys: readonly string[], expanded: boolean, draw: () => ReactNode): ReactNode => {
    if (expanded) {
      closed.current.delete(parentKey);
      return draw();
    }
    const summary = childKeys.map((childKey) => childKey + "=" + childState(childKey)).join(",");
    const cached = closed.current.get(parentKey);
    if (cached?.summary === summary) return cached.element;
    const element = draw();
    closed.current.set(parentKey, { summary, element });
    return element;
  };
  return { ...actions, launchGroupOf };
}
