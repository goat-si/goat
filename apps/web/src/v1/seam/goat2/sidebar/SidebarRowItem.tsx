// GOAT 2 seam (PERF-P0-05, lane goat2_perf_renderer): one thread sidebar row, v1's SortableThreadRow inside the GOAT 2
// hover preview, as ThreadSidebarList draws it.
import { memo, useRef, type ComponentProps, type ReactNode } from "react";
import { useRenderPhase } from "../../../../lib/renderPhase.ts";
import { SortableThreadRow } from "../../../components/sidebar/SidebarThreadRow.tsx";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { SidebarThreadHoverPreview } from "../preview/SidebarThreadHoverPreview.tsx";
import type { Goat2SidebarCard } from "./cardShell.ts";

/** One sidebar row with its hover preview, memoized on flat props (PERF-P0-05): a card frame for another thread hands
 * an unchanged row the same props, so neither the preview nor v1's SortableThreadRow renders again (the open-thread
 * closure is built here, not in the list's render). */
export const SidebarRowItem = memo(function SidebarRowItem({ hoverCard, hoverKey, hoverDragging, onOpenHoverThread, ...row }: ComponentProps<typeof SortableThreadRow> & {
  readonly hoverCard: Goat2SidebarCard;
  readonly hoverKey: string;
  readonly hoverDragging: boolean;
  readonly onOpenHoverThread: (threadKey: string) => void;
}) {
  return (
    <SidebarThreadHoverPreview threadId={hoverCard.id} environmentId={row.thread.environmentId} threadKey={hoverKey} threadTitle={hoverCard.title} card={hoverCard}
      isActive={row.isActive} dragging={hoverDragging} onOpenThread={(id) => onOpenHoverThread(threadKey(id, hoverCard.machine))}>
      <SortableThreadRow {...row} />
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
  const groupsRef = useRef(groups);
  // Written and read during render on purpose (latest groups, handlers made once), as before this hook compiled.
  useRenderPhase(() => {
    groupsRef.current = groups;
  });
  const actionsRef = useRef({
    toggleGroup: (parentKey: string) => groupsRef.current.toggle(parentKey),
    showAllGroup: (parentKey: string) => groupsRef.current.showAll(parentKey),
  });
  const actions = useRenderPhase(() => actionsRef.current);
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
