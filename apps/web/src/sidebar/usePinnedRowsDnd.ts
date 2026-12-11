// PERF-P0-05: the pinned rows' dnd-kit inputs, each the same object while its inputs stay the same. dnd-kit's
// SortableContext and DndContext hand every row a new context value when the sortable ids, the collision function or
// the sensors change, which re-rendered every row on each card frame (threadsScreenRenders.browser.test.tsx). Computed
// inline in ThreadSidebarListShown the ids reached plain calls in its drag handlers after later hooks, so React Compiler
// cached neither them nor the collision function; in this hook it caches both on the keys string.
import { closestCenter, useSensor, useSensors, type CollisionDetection } from "@dnd-kit/core";
import { useEffect, useState } from "react";
import { SIDEBAR_DRAG_DISTANCE, SidebarPointerSensor } from "../components/Sidebar.pointer.ts";
import { useThreadContextDrag } from "../components/sidebar/useThreadContextDrag.ts";

/**
 * pinnedSortableKeys: the shown pinned rows' keys joined with "\n" ("" when none). onFinishDrag: called when a press on
 * a row ends, with whether it became a drag. The sensor keeps the first render's function for the list's lifetime, so
 * it must stay valid that long (ThreadSidebarList's finishPinDrag reads its motion through a ref). onContextDragChange:
 * called when a pinned row's drag crosses the list's left or right edge (true outside), read when it fires.
 */
export function usePinnedRowsDnd(
  pinnedSortableKeys: string,
  onFinishDrag: (started: boolean) => void,
  onContextDragChange: (contextDrag: boolean) => void,
) {
  // v1 Sidebar.tsx:1461-1492: past the list's left or right edge a pinned row's drag hands its thread to a composer or
  // the Mux stage (threadContextDrag) and a release there never sorts. Its functions keep their identity.
  const threadContextDrag = useThreadContextDrag({ onContextDragChange });
  // One options object: useSensor memoizes on it, and new sensors give DndContext new activators. It keeps the press
  // in flight so the list can cancel it when it goes away.
  const [{ pointerSensorOptions, pressed }] = useState(() => {
    const held: { sensor: SidebarPointerSensor | null } = { sensor: null };
    return {
      pressed: held,
      pointerSensorOptions: {
        distance: SIDEBAR_DRAG_DISTANCE,
        onAttach: (sensor: SidebarPointerSensor) => {
          held.sensor = sensor;
        },
        onFinish: (started: boolean) => {
          held.sensor = null;
          threadContextDrag.end();
          onFinishDrag(started);
        },
        onMove: threadContextDrag.move,
        onDrop: threadContextDrag.drop,
      },
    };
  });
  // v1 Sidebar.tsx:1440-1443: the sensor owns document listeners, so a drag whose list is gone (search replaced it, the
  // sidebar closed) would keep its ghost and could still drop; unmounting cancels it.
  // ratchet-allow react-effect-hooks -- cancels the document-owned pointer sensor of a pinned drag when the list unmounts
  useEffect(() => () => pressed.sensor?.cancel(), [pressed]);
  const dndSensors = useSensors(useSensor(SidebarPointerSensor, pointerSensorOptions));
  const pinnedSortable = pinnedSortableKeys === "" ? [] : pinnedSortableKeys.split("\n");
  // Only another shown pinned row is a target: every other row is a sortable that never drags (GOAT 2 has no drag
  // into or out of Pinned yet).
  const pinnedCollision: CollisionDetection = (args) => {
    const pinnedSortableSet = new Set(pinnedSortable);
    return closestCenter({ ...args, droppableContainers: args.droppableContainers.filter((c) => pinnedSortableSet.has(String(c.id))) });
  };
  return { dndSensors, pinnedSortable, pinnedCollision, threadContextDrag };
}
