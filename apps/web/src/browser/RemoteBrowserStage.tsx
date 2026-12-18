// Interactive live browser stage extracted from RemoteBrowserLiveView.tsx:
// handles rAF-coalesced wheel & non-drag pointer-move forwarding, drag-stuck recovery on
// pointercancel / window blur / buttons === 0, and object-contain coordinate mapping.
import type { LiveViewInputEvent, PreviewFrameEvent } from "@goat2/contracts-rs";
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
import { RemoteBrowserImeSink } from "./RemoteBrowserImeSink";
import {
  buildLiveKeyInputEvent,
  clampLiveWheelDelta,
  endLiveImeComposition,
  LIVE_POINTER_MOVE_INTERVAL_MS,
  liveModifiersBitmask,
  mapClientPointToLiveViewport,
  MAX_LIVE_CLICK_COUNT,
  mouseButtonFromPointer,
  sanitizeLiveInputText,
  shouldSendLivePointerMove,
  suppressLiveImeKey,
  type LiveImeGuard,
  type LiveViewportPoint,
} from "./remoteBrowserInput";
import type { ActiveLiveDrag, LiveViewInputCoalescer } from "./remoteBrowserInputCoalescer";

type LiveFrame = Extract<PreviewFrameEvent, { type: "frame" }>;

interface RemoteBrowserStageProps {
  readonly frame: LiveFrame;
  readonly inControl: boolean;
  readonly machineName: string;
  readonly controlStoreThreadId: string;
  readonly tabId: string | null;
  readonly frameWidth: number;
  readonly frameHeight: number;
  readonly viewportWidth: number;
  readonly viewportHeight: number;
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
  inControl,
  machineName,
  controlStoreThreadId,
  tabId,
  frameWidth,
  frameHeight,
  viewportWidth,
  viewportHeight,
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
  onClearOrRecoverDrag,
  onSafeReleasePointerCapture,
}: RemoteBrowserStageProps) {
  const t = useWebT();
  const imgRef = useRef<HTMLImageElement | null>(null);
  const lastMoveAtRef = useRef(0);

  const mapPointer = (clientX: number, clientY: number, clampToImage: boolean) => {
    const boxEl = imgRef.current ?? stageRef.current;
    if (!boxEl) return null;
    return mapClientPointToLiveViewport(
      boxEl.getBoundingClientRect(),
      clientX,
      clientY,
      frameWidth,
      frameHeight,
      viewportWidth,
      viewportHeight,
      { clampToImage },
    );
  };

  const handlePointerDown = (ev: ReactPointerEvent<HTMLDivElement>) => {
    if (!inControl) {
      takeControlBtnRef.current?.focus();
      return;
    }
    if (draggingRef.current && (ev.buttons & 7) === 0) {
      const recoveryPoint = mapPointer(ev.clientX, ev.clientY, true);
      onClearOrRecoverDrag(ev.currentTarget, true, recoveryPoint, liveModifiersBitmask(ev));
    }
    const point = mapPointer(ev.clientX, ev.clientY, false);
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
      const point = mapPointer(ev.clientX, ev.clientY, true);
      onClearOrRecoverDrag(ev.currentTarget, inControl, point, liveModifiersBitmask(ev));
    }
  };

  const handlePointerMove = (ev: ReactPointerEvent<HTMLDivElement>) => {
    const buttons = ev.buttons & 7;
    if (draggingRef.current && buttons === 0) {
      const recoveryPoint = mapPointer(ev.clientX, ev.clientY, true);
      onClearOrRecoverDrag(ev.currentTarget, inControl, recoveryPoint, liveModifiersBitmask(ev));
    }
    if (!inControl) return;
    const isDragging = draggingRef.current;
    const point = mapPointer(ev.clientX, ev.clientY, isDragging);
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
    const prevPointerId = activeDragRef.current?.pointerId ?? (typeof ev.pointerId === "number" ? ev.pointerId : null);
    draggingRef.current = false;
    activeDragRef.current = null;
    onSafeReleasePointerCapture(ev.currentTarget, prevPointerId);
    if (!inControl) return;
    const point = mapPointer(ev.clientX, ev.clientY, wasDragging);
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
    const point = mapPointer(ev.clientX, ev.clientY, true);
    onClearOrRecoverDrag(ev.currentTarget, inControl, point, liveModifiersBitmask(ev));
  };

  const handleKeyDown = (ev: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!inControl || ev.target !== ev.currentTarget) return;
    if (suppressLiveImeKey(imeGuard, "down", ev, ev.timeStamp)) return;
    const input = buildLiveKeyInputEvent("down", ev);
    if (!input) return;
    ev.preventDefault();
    ev.stopPropagation();
    onSendImmediateInput(input);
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
  const stageDepsRef = useLatestRef({
    inControl,
    frameWidth,
    frameHeight,
    viewportWidth,
    viewportHeight,
    inputCoalescer,
    onDispatchRawInput,
    onClearOrRecoverDrag,
  });
  const [stageRefCallback] = useState(() => (node: HTMLDivElement | null) => {
    stageRef.current = node;
    if (!node) return;
    const onWheel = (wheelEvent: WheelEvent) => {
      const deps = stageDepsRef.current;
      if (!deps.inControl) return;
      const boxEl = imgRef.current ?? node;
      const point = mapClientPointToLiveViewport(
        boxEl.getBoundingClientRect(),
        wheelEvent.clientX,
        wheelEvent.clientY,
        deps.frameWidth,
        deps.frameHeight,
        deps.viewportWidth,
        deps.viewportHeight,
        { clampToImage: false },
      );
      if (!point) return;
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
        ariaLabel={t("browser.remote.frameAlt", { machine: machineName })}
        onInput={onSendImmediateInput}
      />
      <img
        ref={imgRef}
        data-remote-browser-frame=""
        src={"data:" + frame.mime + ";base64," + frame.data}
        width={frame.width}
        height={frame.height}
        alt={t("browser.remote.frameAlt", { machine: machineName })}
        draggable={false}
        className="h-full w-full select-none object-contain"
      />
      <BrowserLiveMirrorCursor
        threadId={controlStoreThreadId}
        tabId={tabId}
        humanInput={inControl}
        fit="contain"
        frameWidth={frameWidth}
        frameHeight={frameHeight}
      />
    </div>
  );
}
