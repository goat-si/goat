// Interactive live browser stage extracted from RemoteBrowserLiveView.tsx:
// handles rAF-coalesced wheel & non-drag pointer-move forwarding, drag-stuck recovery on
// pointercancel / window blur / buttons === 0, and object-contain coordinate mapping.
import type { LiveViewInputEvent, LiveViewControlState } from "@goat2/contracts-rs";
import {
  type ClipboardEvent as ReactClipboardEvent,
  type CompositionEvent as ReactCompositionEvent,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
  useRef,
  useState,
} from "react";

import { useWebT } from "../i18n/index";
import { useLatestRef } from "../lib/useLatest";
import { BrowserLiveMirrorCursor } from "../preview-sessions/BrowserLiveMirrorCursor";
import type { PresentedFrame } from "./browserFramePainter";
import { RemoteBrowserImeSink } from "./RemoteBrowserImeSink";
import {
  buildLiveKeyInputEvent,
  clampLiveWheelDelta,
  endLiveImeComposition,
  LIVE_POINTER_MOVE_INTERVAL_MS,
  liveModifiersBitmask,
  MAX_LIVE_CLICK_COUNT,
  mouseButtonFromPointer,
  sanitizeLiveInputText,
  shouldSendLivePointerMove,
  suppressLiveImeKey,
  type LiveImeGuard,
  type LiveViewportPoint,
} from "./remoteBrowserInput";
import type { ActiveLiveDrag, LiveViewInputCoalescer } from "./remoteBrowserInputCoalescer";
import {
  canDispatchLiveKeyDown,
  dispatchLiveStageKey,
  handleUncontrolledPointerDown,
  tryDispatchImplicitWheel,
  tryDispatchPendingPointerUp,
} from "./turnlessLiveInput";

interface RemoteBrowserStageProps {
  readonly frame: PresentedFrame;
  readonly control: LiveViewControlState | null;
  readonly inControl: boolean;
  readonly machineName: string;
  readonly controlStoreThreadId: string;
  readonly tabId: string | null;
  readonly imeGuard: LiveImeGuard;
  readonly inputCoalescer: LiveViewInputCoalescer;
  readonly stageRef: RefObject<HTMLDivElement | null>;
  readonly imeInputRef: RefObject<HTMLTextAreaElement | null>;
  readonly takeControlBtnRef: RefObject<HTMLButtonElement | null>;
  readonly draggingRef: RefObject<boolean>;
  readonly activeDragRef: RefObject<ActiveLiveDrag | null>;
  readonly onFocusInteractiveSink: () => void;
  readonly onDispatchRawInput: (inputEvent: LiveViewInputEvent) => void;
  readonly onSendImmediateInput: (inputEvent: LiveViewInputEvent) => void;
  readonly onImplicitInput?: ((inputEvent: LiveViewInputEvent) => void) | undefined;
  readonly onClearOrRecoverDrag: (
    targetNode: HTMLElement | null,
    canSendCleanup: boolean,
    point?: LiveViewportPoint | null,
    modifiers?: number,
  ) => void;
  readonly onSafeReleasePointerCapture: (node: HTMLElement | null, pointerId: number | null) => void;
}

export function RemoteBrowserStage({
  frame,
  control,
  inControl,
  machineName,
  controlStoreThreadId,
  tabId,
  imeGuard,
  inputCoalescer,
  stageRef,
  imeInputRef,
  takeControlBtnRef,
  draggingRef,
  activeDragRef,
  onFocusInteractiveSink,
  onDispatchRawInput,
  onSendImmediateInput,
  onImplicitInput,
  onClearOrRecoverDrag,
  onSafeReleasePointerCapture,
}: RemoteBrowserStageProps) {
  const t = useWebT();
  const alt = t("browser.remote.frameAlt", { machine: machineName });
  const lastMoveAtRef = useRef(0);

  const handlePointerDown = (ev: ReactPointerEvent<HTMLDivElement>) => {
    const point = frame.point(ev.clientX, ev.clientY, false);
    if (!inControl) {
      handleUncontrolledPointerDown(onImplicitInput, point, ev, takeControlBtnRef);
      return;
    }
    if (draggingRef.current && (ev.buttons & 7) === 0) {
      const recoveryPoint = frame.point(ev.clientX, ev.clientY, true);
      onClearOrRecoverDrag(ev.currentTarget, true, recoveryPoint, liveModifiersBitmask(ev));
    }
    if (!point) return;
    ev.preventDefault();
    onFocusInteractiveSink();
    if (typeof ev.currentTarget.setPointerCapture === "function") {
      try {
        ev.currentTarget.setPointerCapture(ev.pointerId);
      } catch {
        // Ignore capture failures in jsdom / synthetic events.
      }
    }
    const button = mouseButtonFromPointer(ev.button);
    const modifiers = liveModifiersBitmask(ev);
    draggingRef.current = true;
    activeDragRef.current = {
      pointerId: typeof ev.pointerId === "number" ? ev.pointerId : null,
      button,
      x: point.x,
      y: point.y,
      modifiers,
    };
    lastMoveAtRef.current = ev.timeStamp;
    onSendImmediateInput({
      type: "mouse",
      action: "down",
      x: point.x,
      y: point.y,
      button,
      buttons: ev.buttons & 7,
      clickCount: Math.min(MAX_LIVE_CLICK_COUNT, Math.max(1, ev.detail || 1)),
      modifiers,
    });
  };

  const handlePointerEnter = (ev: ReactPointerEvent<HTMLDivElement>) => {
    if (draggingRef.current && (ev.buttons & 7) === 0) {
      const point = frame.point(ev.clientX, ev.clientY, true);
      onClearOrRecoverDrag(ev.currentTarget, inControl, point, liveModifiersBitmask(ev));
    }
  };

  const handlePointerMove = (ev: ReactPointerEvent<HTMLDivElement>) => {
    const buttons = ev.buttons & 7;
    if (draggingRef.current && buttons === 0) {
      const recoveryPoint = frame.point(ev.clientX, ev.clientY, true);
      onClearOrRecoverDrag(ev.currentTarget, inControl, recoveryPoint, liveModifiersBitmask(ev));
    }
    if (!inControl) return;
    const isDragging = draggingRef.current;
    const point = frame.point(ev.clientX, ev.clientY, isDragging);
    if (!point) return;
    const modifiers = liveModifiersBitmask(ev);
    const moveEvent = {
      type: "mouse" as const,
      action: "move" as const,
      x: point.x,
      y: point.y,
      button: "none" as const,
      buttons,
      clickCount: 0,
      modifiers,
    };
    if (!isDragging) {
      inputCoalescer.enqueueMove(moveEvent, onDispatchRawInput);
      return;
    }
    if (activeDragRef.current) {
      activeDragRef.current.x = point.x;
      activeDragRef.current.y = point.y;
      activeDragRef.current.modifiers = modifiers;
    }
    if (!shouldSendLivePointerMove(lastMoveAtRef.current, ev.timeStamp, LIVE_POINTER_MOVE_INTERVAL_MS)) {
      return;
    }
    lastMoveAtRef.current = ev.timeStamp;
    onSendImmediateInput(moveEvent);
  };

  const handlePointerUp = (ev: ReactPointerEvent<HTMLDivElement>) => {
    const wasDragging = draggingRef.current;
    if (wasDragging && !frame.ready()) {
      onClearOrRecoverDrag(ev.currentTarget, inControl);
      return;
    }
    const prevPointerId = activeDragRef.current?.pointerId ?? (typeof ev.pointerId === "number" ? ev.pointerId : null);
    draggingRef.current = false;
    activeDragRef.current = null;
    onSafeReleasePointerCapture(ev.currentTarget, prevPointerId);
    if (!inControl) { tryDispatchPendingPointerUp(onImplicitInput, frame, frame.point(ev.clientX, ev.clientY, true), ev); return; }
    const point = frame.point(ev.clientX, ev.clientY, wasDragging);
    if (!point) return;
    onSendImmediateInput({
      type: "mouse",
      action: "up",
      x: point.x,
      y: point.y,
      button: mouseButtonFromPointer(ev.button),
      buttons: ev.buttons & 7,
      clickCount: Math.min(MAX_LIVE_CLICK_COUNT, Math.max(1, ev.detail || 1)),
      modifiers: liveModifiersBitmask(ev),
    });
  };

  const handlePointerCancel = (ev: ReactPointerEvent<HTMLDivElement>) => {
    const point = frame.point(ev.clientX, ev.clientY, true);
    onClearOrRecoverDrag(ev.currentTarget, inControl, point, liveModifiersBitmask(ev));
  };

  const handleKeyDown = (ev: ReactKeyboardEvent<HTMLDivElement>) => {
    if (ev.target !== ev.currentTarget || !canDispatchLiveKeyDown(inControl, onImplicitInput, ev.key)) return;
    if (suppressLiveImeKey(imeGuard, "down", ev, ev.timeStamp)) return;
    const input = buildLiveKeyInputEvent("down", ev);
    if (!input) return;
    ev.preventDefault();
    ev.stopPropagation();
    dispatchLiveStageKey(inControl, onSendImmediateInput, onImplicitInput, input);
  };

  const handleKeyUp = (ev: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!inControl || ev.target !== ev.currentTarget) return;
    if (suppressLiveImeKey(imeGuard, "up", ev, ev.timeStamp)) return;
    const input = buildLiveKeyInputEvent("up", ev);
    if (!input) return;
    ev.preventDefault();
    ev.stopPropagation();
    onSendImmediateInput(input);
  };

  const handleCompositionEnd = (ev: ReactCompositionEvent<HTMLDivElement>) => {
    if (!inControl || ev.target !== ev.currentTarget) return;
    const text = endLiveImeComposition(imeGuard, ev.data, ev.timeStamp);
    if (!text) return;
    onSendImmediateInput({ type: "text", text });
  };

  const handlePaste = (ev: ReactClipboardEvent<HTMLDivElement>) => {
    if (!inControl || ev.target !== ev.currentTarget) return;
    const raw = ev.clipboardData?.getData("text/plain") ?? "";
    const text = sanitizeLiveInputText(raw);
    if (!text) return;
    ev.preventDefault();
    ev.stopPropagation();
    onSendImmediateInput({ type: "text", text });
  };

  const handleContextMenu = (ev: ReactMouseEvent<HTMLDivElement>) => {
    if (inControl) ev.preventDefault();
  };

  // Stable React 19 ref callback initialized once via useState (0 useEffect, 0 useCallback, React Compiler safe).
  const stageDepsRef = useLatestRef({ frame, inControl, inputCoalescer, onDispatchRawInput, onImplicitInput, onClearOrRecoverDrag });
  const [stageRefCallback] = useState(() => (node: HTMLDivElement | null) => {
    stageRef.current = node;
    if (!node) return;
    const onWheel = (wheelEvent: WheelEvent) => {
      const deps = stageDepsRef.current;
      const point = deps.frame.point(wheelEvent.clientX, wheelEvent.clientY, false);
      if (!point) return;
      if (!deps.inControl) { tryDispatchImplicitWheel(deps.onImplicitInput, point, wheelEvent); return; }
      wheelEvent.preventDefault();
      wheelEvent.stopPropagation();
      deps.inputCoalescer.enqueueWheel(
        {
          type: "wheel",
          x: point.x,
          y: point.y,
          deltaX: clampLiveWheelDelta(wheelEvent.deltaX),
          deltaY: clampLiveWheelDelta(wheelEvent.deltaY),
          modifiers: liveModifiersBitmask(wheelEvent),
        },
        deps.onDispatchRawInput,
      );
    };
    const onWindowBlur = () => {
      const deps = stageDepsRef.current;
      deps.onClearOrRecoverDrag(node, deps.inControl);
    };
    node.addEventListener("wheel", onWheel, { passive: false });
    window.addEventListener("blur", onWindowBlur);
    return () => {
      node.removeEventListener("wheel", onWheel);
      window.removeEventListener("blur", onWindowBlur);
      const deps = stageDepsRef.current;
      deps.onClearOrRecoverDrag(node, deps.inControl);
      if (deps.inControl) {
        deps.inputCoalescer.flush(deps.onDispatchRawInput);
      } else {
        deps.inputCoalescer.clear();
      }
      if (stageRef.current === node) stageRef.current = null;
    };
  });

  return (
    <div
      ref={stageRefCallback}
      tabIndex={inControl ? 0 : -1}
      data-remote-browser-stage=""
      data-live-view-interactive={inControl ? "true" : undefined}
      onPointerDown={handlePointerDown}
      onPointerEnter={handlePointerEnter}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerCancel}
      onKeyDown={handleKeyDown}
      onKeyUp={handleKeyUp}
      onCompositionEnd={handleCompositionEnd}
      onPaste={handlePaste}
      onContextMenu={handleContextMenu}
      className={`relative flex size-full items-center justify-center outline-none ${
        inControl ? "cursor-default" : "cursor-pointer"
      }`}
    >
      <RemoteBrowserImeSink
        inputRef={imeInputRef}
        imeGuard={imeGuard}
        inControl={inControl}
        ariaLabel={alt}
        onInput={onSendImmediateInput}
      />
      <div className="contents" ref={(node) => frame.mount(node, alt, control)} />
      <BrowserLiveMirrorCursor
        threadId={controlStoreThreadId}
        tabId={tabId}
        humanInput={inControl}
        fit="contain"
        frameWidth={frame.width}
        frameHeight={frame.height}
      />
    </div>
  );
}
