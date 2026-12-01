// Seam (W5-S3 / thread context chip drag parity): adapted from GOAT v1
// apps/web/src/components/sidebar/useThreadContextDrag.ts (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
// Enables dragging sidebar thread rows (and search result rows) into any V1ThreadComposer drop target
// via v1's SidebarPointerSensor + threadContextDrag protocol (moveThreadContextDrag / dropThreadContext / endThreadContextDrag).
import { useRef, type PointerEvent as ReactPointerEvent } from "react";
import type { ScopedThreadRef, ThreadId } from "@goat/contracts";
import { parseScopedThreadKey } from "@goat/client-runtime/environment";
import { SIDEBAR_DRAG_DISTANCE, SidebarPointerSensor } from "../../../components/Sidebar.pointer";
import {
  dropThreadContext,
  endThreadContextDrag,
  moveThreadContextDrag,
} from "../../../components/chat/threadContextDrag";
import type { ThreadContextDropRef } from "../../../components/chat/threadContextDrop.logic";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment";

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

export function useThreadContextDragHandle(input: {
  readonly threadKey: string;
  readonly title: string;
  readonly disabled: boolean;
  readonly refs?: ReadonlyArray<ScopedThreadRef>;
  readonly unrestricted?: boolean;
}): { onPointerDown: (event: ReactPointerEvent<Element>) => void } | undefined {
  const latestRef = useRef(input);
  latestRef.current = input;
  const activeSensorRef = useRef<SidebarPointerSensor | null>(null);
  const stableHandleRef = useRef<{ onPointerDown: (event: ReactPointerEvent<Element>) => void } | null>(null);

  if (stableHandleRef.current === null) {
    stableHandleRef.current = {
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
              if (activeSensorRef.current === sensor) {
                activeSensorRef.current = null;
              }
              endThreadContextDrag();
            },
            onDrop: (point) => dropThreadContext(point, dropRefs),
          },
          onStart: () => {},
          onMove: (point) => moveThreadContextDrag(point, { title: cur.title, count: dropRefs.length }),
          onPending: () => {},
          onAbort: () => {},
          onCancel: () => {},
          onEnd: () => {},
        });
      },
    };
  }

  return input.disabled ? undefined : stableHandleRef.current;
}
