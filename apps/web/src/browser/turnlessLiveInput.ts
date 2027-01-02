// Minimal helper for turn-less co-browsing implicit takeover on live browser views.
// Mouse hover (pointermove without buttons) and bare modifier keys must NEVER trigger takeover.
import type { LiveViewInputEvent } from "@goat2/contracts-rs";
import {
  MAX_LIVE_CLICK_COUNT,
  clampLiveWheelDelta,
  liveModifiersBitmask,
  mouseButtonFromPointer,
  type LiveViewportPoint,
} from "./remoteBrowserInput";

const MODIFIER_ONLY_KEYS = new Set([
  "shift",
  "shiftleft",
  "shiftright",
  "control",
  "controlleft",
  "controlright",
  "ctrl",
  "alt",
  "altleft",
  "altright",
  "altgraph",
  "meta",
  "metaleft",
  "metaright",
  "os",
  "super",
  "hyper",
  "capslock",
  "numlock",
  "scrolllock",
  "fn",
  "fnlock",
]);

export function isLiveModifierOnlyKey(key: string): boolean {
  if (key.length === 0) return true;
  if (key.trim().length === 0) return false;
  return MODIFIER_ONLY_KEYS.has(key.trim().toLowerCase());
}

const pendingImplicitTakeovers = new WeakMap<object, { readonly promise: Promise<boolean>; readonly queue: LiveViewInputEvent[] }>();

export function shouldImplicitlyAcquireLiveControl(
  kind: "pointerdown" | "wheel" | "keydown" | "composition" | "paste" | "hover",
  key?: string,
): boolean {
  if (kind === "hover") return false;
  if (kind === "keydown") return typeof key === "string" && !isLiveModifierOnlyKey(key);
  return true;
}

function dispatchWithImplicitTakeover(
  opts: {
    readonly allowed: boolean;
    readonly inControl: boolean;
    readonly sendImmediate: (inputEvent: LiveViewInputEvent, readyOverride?: boolean) => void;
    readonly takeControl: () => Promise<boolean>;
    readonly streamReady: () => boolean | undefined;
    readonly frameKey?: object | null;
  },
  inputEvent: LiveViewInputEvent,
): void {
  if (!opts.allowed) return;
  if (opts.inControl) {
    opts.sendImmediate(inputEvent);
    return;
  }
  const key = opts.frameKey ?? null;
  if (key !== null) {
    const existing = pendingImplicitTakeovers.get(key);
    if (existing) {
      existing.queue.push(inputEvent);
      return;
    }
    const queue: LiveViewInputEvent[] = [inputEvent];
    const promise = opts.takeControl().then((acquired) => {
      pendingImplicitTakeovers.delete(key);
      if (acquired) {
        const ready = opts.streamReady();
        for (const ev of queue) opts.sendImmediate(ev, ready);
      }
      return acquired;
    });
    pendingImplicitTakeovers.set(key, { promise, queue });
    void promise;
    return;
  }
  void opts.takeControl().then((acquired) => {
    if (acquired) opts.sendImmediate(inputEvent, opts.streamReady());
  });
}

function tryDispatchImplicitPointerDown(
  onImplicitInput: ((inputEvent: LiveViewInputEvent) => void) | undefined,
  point: LiveViewportPoint | null,
  ev: {
    readonly button: number;
    readonly buttons: number;
    readonly detail: number;
    readonly altKey: boolean;
    readonly ctrlKey: boolean;
    readonly metaKey: boolean;
    readonly shiftKey: boolean;
    preventDefault: () => void;
  },
): boolean {
  if (!onImplicitInput || !point || !shouldImplicitlyAcquireLiveControl("pointerdown")) {
    return false;
  }
  ev.preventDefault();
  onImplicitInput({
    type: "mouse",
    action: "down",
    x: point.x,
    y: point.y,
    button: mouseButtonFromPointer(ev.button),
    buttons: ev.buttons & 7,
    clickCount: Math.min(MAX_LIVE_CLICK_COUNT, Math.max(1, ev.detail || 1)),
    modifiers: liveModifiersBitmask(ev),
  });
  return true;
}

export function tryDispatchImplicitWheel(
  onImplicitInput: ((inputEvent: LiveViewInputEvent) => void) | undefined,
  point: LiveViewportPoint,
  ev: WheelEvent,
): boolean {
  if (!onImplicitInput || !shouldImplicitlyAcquireLiveControl("wheel")) {
    return false;
  }
  ev.preventDefault();
  ev.stopPropagation();
  onImplicitInput({
    type: "wheel",
    x: point.x,
    y: point.y,
    deltaX: clampLiveWheelDelta(ev.deltaX),
    deltaY: clampLiveWheelDelta(ev.deltaY),
    modifiers: liveModifiersBitmask(ev),
  });
  return true;
}

export function dispatchLiveInputEvent(
  opts: {
    readonly canControl: boolean;
    readonly blockedByAnotherViewer?: boolean;
    readonly hasTarget: boolean;
    readonly inControl: boolean;
    readonly sendImmediate: (inputEvent: LiveViewInputEvent, readyOverride?: boolean) => void;
    readonly takeControl: () => Promise<boolean>;
    readonly frame: { readonly streamReady: () => boolean } | null;
  },
  inputEvent: LiveViewInputEvent,
): void {
  dispatchWithImplicitTakeover(
    {
      allowed: opts.canControl && !opts.blockedByAnotherViewer && opts.hasTarget,
      inControl: opts.inControl,
      sendImmediate: opts.sendImmediate,
      takeControl: opts.takeControl,
      streamReady: () => opts.frame?.streamReady(),
      frameKey: opts.frame,
    },
    inputEvent,
  );
}

export function tryDispatchPendingPointerUp(
  onImplicitInput: ((inputEvent: LiveViewInputEvent) => void) | undefined,
  frame: object,
  point: LiveViewportPoint | null,
  ev: {
    readonly button: number;
    readonly buttons: number;
    readonly detail: number;
    readonly altKey: boolean;
    readonly ctrlKey: boolean;
    readonly metaKey: boolean;
    readonly shiftKey: boolean;
  },
): boolean {
  if (!onImplicitInput || !point || !pendingImplicitTakeovers.has(frame)) return false;
  onImplicitInput({
    type: "mouse",
    action: "up",
    x: point.x,
    y: point.y,
    button: mouseButtonFromPointer(ev.button),
    buttons: ev.buttons & 7,
    clickCount: Math.min(MAX_LIVE_CLICK_COUNT, Math.max(1, ev.detail || 1)),
    modifiers: liveModifiersBitmask(ev),
  });
  return true;
}

export function handleUncontrolledPointerDown(
  onImplicitInput: ((inputEvent: LiveViewInputEvent) => void) | undefined,
  point: LiveViewportPoint | null,
  ev: Parameters<typeof tryDispatchImplicitPointerDown>[2],
  fallbackFocus: { readonly current: HTMLElement | null },
): void {
  if (!tryDispatchImplicitPointerDown(onImplicitInput, point, ev)) {
    fallbackFocus.current?.focus();
  }
}

export function dispatchLiveStageKey(
  inControl: boolean,
  onSendImmediateInput: (inputEvent: LiveViewInputEvent) => void,
  onImplicitInput: ((inputEvent: LiveViewInputEvent) => void) | undefined,
  input: LiveViewInputEvent,
): void {
  if (inControl) onSendImmediateInput(input);
  else onImplicitInput?.(input);
}

export function canDispatchLiveKeyDown(
  inControl: boolean,
  onImplicitInput: ((inputEvent: LiveViewInputEvent) => void) | undefined,
  key: string,
): boolean {
  return inControl || (onImplicitInput !== undefined && shouldImplicitlyAcquireLiveControl("keydown", key));
}
