// Multiplexer pointer drags (Part 7 P1-26, MUX-2): a terminal row of the sidebar or a pane header carries an entity onto
// the stage. Thread rows keep v1's own pointer drag (threadContextDrag); both feed the stage's one resolver, so the
// composer-first precedence holds for every source. A drag starts after 4px, Escape or a lost pointer cancels it.
import { useSyncExternalStore } from "react";
import { consumeEscape } from "../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import type { MuxEntity } from "./spaces.ts";

export const MUX_DRAG_START_PX = 4;

export interface MuxDragPayload {
  readonly entity: MuxEntity;
  /** The pane the drag started from (a pane header of the active Space). */
  readonly sourcePaneId: string | null;
  readonly label: string;
}

export interface MuxDragState {
  readonly payload: MuxDragPayload;
  readonly x: number;
  readonly y: number;
}

type DropHandler = (state: MuxDragState) => void;

let current: MuxDragState | null = null;
let dropHandler: DropHandler | null = null;
let activeCancel: (() => void) | null = null;
const listeners = new Set<() => void>();

function publish(next: MuxDragState | null) {
  if (next === current) return;
  current = next;
  for (const listener of listeners) listener();
}

export function useMuxDrag(): MuxDragState | null {
  return useSyncExternalStore(
    (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    () => current,
    () => null,
  );
}

/** The stage registers where a released drag goes; the returned function unregisters it. */
export function setMuxDropHandler(handler: DropHandler): () => void {
  dropHandler = handler;
  return () => { if (dropHandler === handler) dropHandler = null; };
}

export interface PointerStart {
  readonly clientX: number;
  readonly clientY: number;
  readonly button: number;
  readonly isPrimary: boolean;
  readonly pointerType: string;
}

/** Begins tracking a possible drag from a pointerdown; document/window listeners end it on release, Escape, blur or tab hide. */
export function beginMuxDrag(start: PointerStart, payload: MuxDragPayload, target: Pick<Document, "addEventListener" | "removeEventListener"> = document): void {
  if (start.button !== 0 || !start.isPrimary || start.pointerType === "touch") return;
  activeCancel?.();
  let active = false;
  let ended = false;
  const view =
    (target as Partial<Document>).defaultView ??
    (typeof window !== "undefined" && target === document ? window : null);
  const move = (event: PointerEvent) => {
    if (!active && Math.hypot(event.clientX - start.clientX, event.clientY - start.clientY) < MUX_DRAG_START_PX) return;
    active = true;
    event.preventDefault();
    publish({ payload, x: event.clientX, y: event.clientY });
  };
  const finish = (drop: boolean) => {
    if (ended) return;
    ended = true;
    if (activeCancel === cancel) activeCancel = null;
    target.removeEventListener("pointermove", move as EventListener);
    target.removeEventListener("pointerup", up as EventListener);
    target.removeEventListener("pointercancel", cancel);
    target.removeEventListener("keydown", key as EventListener);
    target.removeEventListener("visibilitychange", onVisibilityChange);
    view?.removeEventListener("blur", cancel);
    const last = current;
    publish(null);
    if (drop && active && last) dropHandler?.(last);
  };
  const up = (event: PointerEvent) => {
    if (active && current) current = { ...current, x: event.clientX, y: event.clientY };
    finish(true);
  };
  const cancel = () => finish(false);
  const onVisibilityChange = () => {
    const state = (target as Partial<Document>).visibilityState;
    if (state === undefined || state === "hidden") finish(false);
  };
  const key = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || isImeComposingEvent(event)) return;
    if (active) consumeEscape(event);
    finish(false);
  };
  activeCancel = cancel;
  target.addEventListener("pointermove", move as EventListener);
  target.addEventListener("pointerup", up as EventListener);
  target.addEventListener("pointercancel", cancel);
  target.addEventListener("keydown", key as EventListener);
  target.addEventListener("visibilitychange", onVisibilityChange);
  view?.addEventListener("blur", cancel);
}

