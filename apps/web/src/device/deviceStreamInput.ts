import type {
  ClipboardEvent as ReactClipboardEvent,
  CompositionEvent as ReactCompositionEvent,
  FormEvent as ReactFormEvent,
  KeyboardEvent as ReactKeyboardEvent,
  PointerEvent as ReactPointerEvent,
  RefObject,
  WheelEvent as ReactWheelEvent,
} from "react";
import type { ProjectedScreenRect } from "~/features/phone";
import type { DeviceStreamClient } from "~/device/stream.ts";
import { clampUnit, computeWheelTouchStep, normalizedPointerPoint } from "./deviceStreamLayout";

export interface WheelGestureState {
  readonly curX: number;
  readonly curY: number;
  readonly timer: ReturnType<typeof setTimeout> | null;
}

export interface ActivePointerState {
  readonly id: number;
  readonly x: number;
  readonly y: number;
}

export function sameProjectedRect(
  a: ProjectedScreenRect | null | undefined,
  b: ProjectedScreenRect,
): boolean {
  return (
    a !== null &&
    a !== undefined &&
    Math.abs(a.x - b.x) < 0.5 &&
    Math.abs(a.y - b.y) < 0.5 &&
    Math.abs(a.width - b.width) < 0.5 &&
    Math.abs(a.height - b.height) < 0.5
  );
}

export interface MjpegNaturalSize {
  readonly url: string;
  readonly width: number;
  readonly height: number;
}

export function nextMjpegNaturalSize(
  current: MjpegNaturalSize | null,
  url: string,
  width: number,
  height: number,
): MjpegNaturalSize {
  if (current?.url === url && current.width === width && current.height === height) return current;
  return { url, width, height };
}

export interface KeyedScreenRect {
  readonly key: string;
  readonly rect: ProjectedScreenRect | null;
}

export function nextPhoneScreenRectState(
  current: KeyedScreenRect | null,
  deviceKey: string,
  rect: ProjectedScreenRect | null,
): KeyedScreenRect | null {
  if (rect === null) return current?.key === deviceKey ? null : current;
  if (current?.key === deviceKey && sameProjectedRect(current.rect, rect)) return current;
  return { key: deviceKey, rect };
}

export function cancelWheelGesture(
  wheelGestureRef: RefObject<WheelGestureState | null>,
  client: DeviceStreamClient | null,
  phase: "end" | "cancel",
): void {
  const gesture = wheelGestureRef.current;
  if (!gesture) return;
  wheelGestureRef.current = null;
  if (gesture.timer !== null) clearTimeout(gesture.timer);
  client?.sendTouch(phase, gesture.curX, gesture.curY);
}

export function dispatchScreenWheel(
  event: ReactWheelEvent<HTMLElement>,
  client: DeviceStreamClient | null,
  inputConnected: boolean,
  activePointerRef: RefObject<ActivePointerState | null>,
  wheelGestureRef: RefObject<WheelGestureState | null>,
): void {
  if (!client || !inputConnected || activePointerRef.current !== null) return;
  if (event.ctrlKey || event.metaKey) return;
  const step = computeWheelTouchStep(event.currentTarget.getBoundingClientRect(), event);
  if (!step) return;
  event.preventDefault();
  let gesture = wheelGestureRef.current;
  if (
    gesture &&
    (gesture.curX + step.stepX <= 0.02 ||
      gesture.curX + step.stepX >= 0.98 ||
      gesture.curY + step.stepY <= 0.02 ||
      gesture.curY + step.stepY >= 0.98)
  ) {
    cancelWheelGesture(wheelGestureRef, client, "end");
    gesture = null;
  }
  if (!gesture) {
    gesture = { curX: step.anchorX, curY: step.anchorY, timer: null };
    wheelGestureRef.current = gesture;
    client.sendTouch("begin", step.anchorX, step.anchorY);
  }
  const nextX = clampUnit(gesture.curX + step.stepX, 0.02, 0.98);
  const nextY = clampUnit(gesture.curY + step.stepY, 0.02, 0.98);
  client.sendTouch("move", nextX, nextY);
  if (gesture.timer !== null) clearTimeout(gesture.timer);
  wheelGestureRef.current = {
    curX: nextX,
    curY: nextY,
    timer: setTimeout(() => cancelWheelGesture(wheelGestureRef, client, "end"), 120),
  };
}

export function dispatchScreenPointerDown(
  event: ReactPointerEvent<HTMLElement>,
  client: DeviceStreamClient | null,
  inputConnected: boolean,
  activePointerRef: RefObject<ActivePointerState | null>,
  wheelGestureRef: RefObject<WheelGestureState | null>,
  imeInputRef: RefObject<HTMLTextAreaElement | null>,
): void {
  if (event.button !== 0 || !inputConnected || activePointerRef.current !== null) return;
  cancelWheelGesture(wheelGestureRef, client, "end");
  event.currentTarget.setPointerCapture(event.pointerId);
  const ime = imeInputRef.current;
  if (ime) ime.focus({ preventScroll: true });
  else (event.currentTarget.closest('[role="application"]') as HTMLElement | null)?.focus();
  const { x, y } = normalizedPointerPoint(event.currentTarget.getBoundingClientRect(), event.clientX, event.clientY);
  activePointerRef.current = { id: event.pointerId, x, y };
  client?.sendTouch("begin", x, y);
}

export function dispatchScreenPointerMove(
  event: ReactPointerEvent<HTMLElement>,
  client: DeviceStreamClient | null,
  activePointerRef: RefObject<ActivePointerState | null>,
): void {
  if (activePointerRef.current?.id !== event.pointerId) return;
  const { x, y } = normalizedPointerPoint(event.currentTarget.getBoundingClientRect(), event.clientX, event.clientY);
  activePointerRef.current = { id: event.pointerId, x, y };
  client?.sendTouch("move", x, y);
}

export function dispatchScreenPointerFinish(
  event: ReactPointerEvent<HTMLElement>,
  client: DeviceStreamClient | null,
  activePointerRef: RefObject<ActivePointerState | null>,
  phase: "end" | "cancel",
): void {
  const pointer = activePointerRef.current;
  if (pointer?.id !== event.pointerId) return;
  activePointerRef.current = null;
  const { x, y } =
    phase === "cancel" && event.type === "lostpointercapture"
      ? pointer
      : normalizedPointerPoint(event.currentTarget.getBoundingClientRect(), event.clientX, event.clientY);
  client?.sendTouch(phase, x, y);
}

export function isImeKeyEvent(event: ReactKeyboardEvent, composing: boolean): boolean {
  return (
    composing ||
    event.nativeEvent.isComposing ||
    event.nativeEvent.keyCode === 229 ||
    event.key === "Process"
  );
}

// Checked before the IME guard (PD-204): while composing, some browsers report Escape as key "Process" with
// keyCode 229, so the physical key code counts too.
export function isBareEscape(event: ReactKeyboardEvent): boolean {
  return (
    (event.key === "Escape" || event.code === "Escape") &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.shiftKey
  );
}

export function handleHostSurfaceKeyDown(
  event: ReactKeyboardEvent,
  composing: boolean,
  client: DeviceStreamClient | null,
  onYieldControl: () => void,
): void {
  if (event.target !== event.currentTarget) return;
  if (isBareEscape(event)) {
    event.preventDefault();
    onYieldControl();
    return;
  }
  if (isImeKeyEvent(event, composing)) return;
  if (event.metaKey && !["r", "R"].includes(event.key)) return;
  // Let browser paste chords fire the paste event.
  if (
    (event.ctrlKey && (event.key === "v" || event.key === "V")) ||
    (event.shiftKey && event.key === "Insert")
  ) {
    return;
  }
  event.preventDefault();
  client?.sendKey(event.nativeEvent, "down");
}

export function handleHostSurfaceKeyUp(
  event: ReactKeyboardEvent,
  composing: boolean,
  client: DeviceStreamClient | null,
): void {
  if (event.target !== event.currentTarget) return;
  if (isBareEscape(event)) return;
  if (isImeKeyEvent(event, composing)) return;
  client?.sendKey(event.nativeEvent, "up");
}

export function handleImeCompositionEnd(
  event: ReactCompositionEvent<HTMLTextAreaElement>,
  composingRef: RefObject<boolean>,
  discardCompositionRef: RefObject<boolean>,
  client: DeviceStreamClient | null,
): void {
  composingRef.current = false;
  const committed = event.data || event.currentTarget.value;
  event.currentTarget.value = "";
  if (discardCompositionRef.current) {
    discardCompositionRef.current = false;
    return;
  }
  if (committed) client?.sendText(committed);
}

export function handleImeInput(
  event: ReactFormEvent<HTMLTextAreaElement>,
  composingRef: RefObject<boolean>,
  discardCompositionRef: RefObject<boolean>,
  client: DeviceStreamClient | null,
): void {
  const nativeEvent = event.nativeEvent as InputEvent;
  if (composingRef.current || nativeEvent.isComposing) return;
  const value = event.currentTarget.value;
  event.currentTarget.value = "";
  if (discardCompositionRef.current) return;
  if (value) client?.sendText(value);
}

export function handleImePaste(
  event: ReactClipboardEvent<HTMLTextAreaElement>,
  client: DeviceStreamClient | null,
): void {
  event.preventDefault();
  event.stopPropagation();
  const text = event.clipboardData.getData("text/plain");
  event.currentTarget.value = "";
  if (text) client?.sendText(text);
}

export function handleImeKeyDown(
  event: ReactKeyboardEvent<HTMLTextAreaElement>,
  composing: boolean,
  client: DeviceStreamClient | null,
  onYieldControl: () => void,
): void {
  if (isBareEscape(event)) {
    event.preventDefault();
    onYieldControl();
    return;
  }
  if (isImeKeyEvent(event, composing)) return;
  if (event.metaKey && !["r", "R"].includes(event.key)) return;
  if (
    (event.ctrlKey && (event.key === "v" || event.key === "V")) ||
    (event.shiftKey && event.key === "Insert")
  ) {
    return;
  }
  if (
    event.key.length === 1 &&
    !event.ctrlKey &&
    !event.metaKey &&
    !event.altKey &&
    event.key.charCodeAt(0) > 0x7f
  ) {
    return;
  }
  event.preventDefault();
  client?.sendKey(event.nativeEvent, "down");
}
