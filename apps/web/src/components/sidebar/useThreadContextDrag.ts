// Seam (W5-S3 / thread context chip drag parity): adapted from GOAT v1
// apps/web/src/components/sidebar/useThreadContextDrag.ts (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
// Enables dragging sidebar thread rows (and search result rows) into any V1ThreadComposer drop target
// via v1's SidebarPointerSensor + threadContextDrag protocol (moveThreadContextDrag / dropThreadContext / endThreadContextDrag).
import { useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { useLatestRef } from "../../lib/useLatest.ts";
import type { ScopedThreadRef, ThreadId } from "@goat2/contracts";
import { parseScopedThreadKey } from "../../scopedThreadKey.ts";
import { SIDEBAR_DRAG_DISTANCE, SidebarPointerSensor } from "../Sidebar.pointer";
import {
  dropThreadContext,
  endThreadContextDrag,
  moveThreadContextDrag,
} from "../chat/threadContextDrag";
import type { ThreadContextDropRef } from "../chat/threadContextDrop.logic";
import { GOAT2_ENVIRONMENT_ID } from "../../environment";

const INTERACTIVE_ROW_CHILD_SELECTOR =
  'button, a, input, select, textarea, [role="menuitem"], [role="option"]';

function resolveDropRefs(input: {
  readonly threadKey: string;
  readonly title: string;
  readonly refs?: ReadonlyArray<ScopedThreadRef> | undefined;
}): ReadonlyArray<ThreadContextDropRef> {
  if (input.refs && input.refs.length > 0) {
    if (input.refs.length === 1) {
      const single = input.refs[0];
      if (single) return [{ ...single, title: input.title }];
    }
    return input.refs.map((ref) => ({ ...ref }));
  }
  const parsed = parseScopedThreadKey(input.threadKey);
  if (parsed) {
    return [{ ...parsed, title: input.title }];
  }
  const trimmed = input.threadKey.trim();
  if (trimmed.length === 0) return [];
  return [
    {
      environmentId: GOAT2_ENVIRONMENT_ID,
      threadId: trimmed as ThreadId,
      title: input.title,
    },
  ];
}

/** A sortable row's drag as the context half sees it (v1 ThreadContextDragSubject). */
export interface ThreadContextDragSubject {
  readonly key: string;
  readonly title: string;
  /** The element whose left and right edges count as "inside the list". */
  readonly list: Element | null;
  /** The dragged row, to find the list's scroller (a virtualized list scrolls inside its list element). */
  readonly origin?: Element | null | undefined;
  readonly refs?: ReadonlyArray<ScopedThreadRef> | undefined;
}

function isOutsideList(list: Element | null, point: { x: number; y: number }): boolean {
  if (list === null || !list.isConnected) return false;
  const bounds = list.getBoundingClientRect();
  return point.x < bounds.left || point.x > bounds.right;
}

const SIDEBAR_SCROLLER_SELECTOR = '[data-thread-sidebar-scroll], [data-slot="scroll-area-viewport"]';

/** The nearest element that scrolls the dragged row: a marked sidebar scroller, else the first scrolling ancestor. */
function scrollViewportOf(subject: ThreadContextDragSubject): Element | null {
  const start = subject.origin ?? subject.list;
  for (let node = start?.parentElement ?? null; node !== null && node !== node.ownerDocument.body; node = node.parentElement) {
    if (node.matches(SIDEBAR_SCROLLER_SELECTOR)) return node;
    const overflowY = getComputedStyle(node).overflowY;
    if ((overflowY === "auto" || overflowY === "scroll") && node.scrollHeight > node.clientHeight) return node;
  }
  return null;
}

export interface ThreadContextDrag {
  /** Names the dragged row once its drag starts (DndContext onDragStart). */
  readonly begin: (subject: ThreadContextDragSubject) => void;
  /** A SidebarPointerSensor onMove: true (the move is claimed from sorting) while the pointer is past the list's edge. */
  readonly move: (point: { x: number; y: number }) => boolean;
  /** A SidebarPointerSensor onDrop: past the list's edge it hands the thread over and claims the release from sorting. */
  readonly drop: (point: { x: number; y: number }) => boolean;
  /** Clears the drag (the sensor's onFinish). */
  readonly end: () => void;
}

/**
 * The context half of a sortable sidebar row drag (v1 useThreadContextDrag, Sidebar.tsx:1461-1492): past the list's
 * left or right edge the drag carries the thread to a composer or the Mux stage, and inside it the row sorts as usual.
 * The returned object and its functions keep their identity for the component's lifetime, so a sensor options object
 * built from them stays the same object (PERF-P0-05); onContextDragChange is read when it fires.
 */
export function useThreadContextDrag(options: { readonly onContextDragChange?: (contextDrag: boolean) => void } = {}): ThreadContextDrag {
  const optionsRef = useLatestRef(options);
  const [drag] = useState<ThreadContextDrag>(() => {
    let subject: ThreadContextDragSubject | null = null;
    let dropRefs: ReadonlyArray<ThreadContextDropRef> = [];
    let contextDrag = false;
    let scroll: { readonly viewport: Element; readonly top: number } | null = null;
    const setContextDrag = (next: boolean) => {
      if (contextDrag === next) return;
      contextDrag = next;
      optionsRef.current.onContextDragChange?.(next);
    };
    // A sort drag that reached the list's edge may have auto-scrolled it; the hand-over puts the list back.
    const restoreScroll = () => {
      if (scroll !== null && scroll.viewport.scrollTop !== scroll.top) scroll.viewport.scrollTop = scroll.top;
    };
    return {
      begin: (next) => {
        subject = next;
        dropRefs = resolveDropRefs({ threadKey: next.key, title: next.title, refs: next.refs });
        const viewport = scrollViewportOf(next);
        scroll = viewport === null ? null : { viewport, top: viewport.scrollTop };
        setContextDrag(false);
      },
      move: (point) => {
        const outside = subject !== null && dropRefs.length > 0 && isOutsideList(subject.list, point);
        setContextDrag(outside);
        if (subject === null || !outside) {
          endThreadContextDrag();
          return false;
        }
        restoreScroll();
        moveThreadContextDrag(point, { title: subject.title, count: dropRefs.length });
        return true;
      },
      drop: (point) => {
        if (subject === null || dropRefs.length === 0 || !isOutsideList(subject.list, point)) return false;
        restoreScroll();
        dropThreadContext(point, dropRefs);
        // A release past the list's edge never sorts, whether or not a composer or the stage took the drop.
        return true;
      },
      end: () => {
        subject = null;
        dropRefs = [];
        scroll = null;
        setContextDrag(false);
        endThreadContextDrag();
      },
    };
  });
  return drag;
}

export function useThreadContextDragHandle(input: {
  readonly threadKey: string;
  readonly title: string;
  readonly disabled: boolean;
  readonly refs?: ReadonlyArray<ScopedThreadRef>;
  readonly unrestricted?: boolean;
  readonly onThreadParentDrag?: ((source: string, parent: string | null, drop: boolean) => boolean) | undefined;
}): { onPointerDown: (event: ReactPointerEvent<Element>) => void } | undefined {
  const latestRef = useLatestRef(input);
  const activeSensorRef = useRef<SidebarPointerSensor | null>(null);
  const [stableHandle] = useState<{ onPointerDown: (event: ReactPointerEvent<Element>) => void }>(() => ({
      onPointerDown: (event: ReactPointerEvent<Element>) => {
        const cur = latestRef.current;
        if (cur.disabled) return;
        const nativeEvent = event.nativeEvent;
        if (!nativeEvent.isPrimary || nativeEvent.button !== 0 || nativeEvent.pointerType === "touch") {
          return;
        }
        if (!cur.unrestricted && event.target instanceof Element && event.target !== event.currentTarget) {
          const interactiveChild = event.target.closest(INTERACTIVE_ROW_CHILD_SELECTOR);
          if (interactiveChild && interactiveChild !== event.currentTarget) {
            return;
          }
        }
        const dropRefs = resolveDropRefs(cur);
        if (dropRefs.length === 0) return;

        activeSensorRef.current?.cancel();
        let sensor: SidebarPointerSensor | null = null;
        const list = cur.onThreadParentDrag && event.currentTarget.closest("[data-goat2-thread-list]");
        const project = list && event.currentTarget.closest("[data-project-group]");
        let listRight: number | undefined;
        let dock: HTMLElement | null = null;
        let marked: HTMLElement | null = null;
        let action: "nest" | "top" | undefined;
        const mark = (element: HTMLElement | null, next?: "nest" | "top") => {
          if (marked === element && action === next) return;
          marked?.removeAttribute("data-thread-parent-over");
          marked?.removeAttribute("data-thread-unparent-over");
          dock?.removeAttribute("data-thread-unparent-over");
          if (next === "top") {
            dock?.setAttribute("data-thread-unparent-over", "true");
            element?.setAttribute("data-thread-unparent-over", "true");
          } else if (next === "nest") {
            element?.setAttribute("data-thread-parent-over", "true");
          }
          marked = element;
          action = next;
        };
        const overParent = (point: { x: number; y: number }, drop: boolean) => {
          if (!list?.isConnected) return false;
          const hit = document.elementFromPoint(point.x, point.y);
          if (!hit || hit.closest("[data-thread-context-drop]")) return false;
          const onDock = dock?.contains(hit);
          if (!onDock && hit.closest("[data-goat2-thread-list]") !== list) return false;

          // Shelf toggles also have navigation row keys. A rejected thread row (including
          // the source) must never fall through to the empty-space target.
          const header = hit.closest<HTMLElement>("[data-sidebar-unparent-target]");
          if (header?.hasAttribute("data-project-group-toggle") && header.closest("[data-project-group]") !== project) return false;
          const row = hit.closest<HTMLElement>("[data-sidebar-row]");
          if (row && !header) {
            const key = row.dataset.sidebarRow;
            if (!key || !cur.onThreadParentDrag?.(cur.threadKey, key, drop)) return false;
            mark(row, "nest");
            return true;
          }
          const control = hit.closest(INTERACTIVE_ROW_CHILD_SELECTOR);
          if (control && control !== header) return false;
          if (!cur.onThreadParentDrag?.(cur.threadKey, null, drop)) return false;
          mark(header, "top");
          return true;
        };
        // Document-owned sensor survives row virtualization/unmount during drag (v1 CommandPalette.drag.ts:17)
        // and cleans itself up on pointerup, pointercancel, Escape, blur, pagehide, resize, or visibilitychange.
        sensor = new SidebarPointerSensor({
          event: nativeEvent,
          active: cur.threadKey,
          options: {
            distance: SIDEBAR_DRAG_DISTANCE,
            onAttach: (attached) => {
              activeSensorRef.current = attached;
            },
            onFinish: () => {
              mark(null);
              dock?.removeAttribute("data-thread-unparent-dropzone");
              if (activeSensorRef.current === sensor) {
                activeSensorRef.current = null;
              }
              endThreadContextDrag();
            },
            onDrop: (point) => overParent(point, true) || dropThreadContext(point, dropRefs),
          },
          onStart: () => {
            if (!list?.isConnected) return;
            listRight = list.getBoundingClientRect().right;
            if (!cur.onThreadParentDrag?.(cur.threadKey, null, false)) return;
            dock = list.closest("[data-sidebar-col]")?.querySelector("[data-thread-unparent-dock]") ?? null;
            dock?.setAttribute("data-thread-unparent-dropzone", "");
          },
          onMove: (point) => {
            if (!overParent(point, false)) mark(null);
            // Keep the label beside the list so it never covers the highlighted row or header.
            moveThreadContextDrag(point, { title: cur.title, count: dropRefs.length, action, labelX: action && listRight });
          },
          onPending: () => {},
          onAbort: () => {},
          onCancel: () => {},
          onEnd: () => {},
        });
      },
    }));

  return input.disabled ? undefined : stableHandle;
}
