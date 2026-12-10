// Multiplexer pointer drags (Part 7 P1-26, MUX-2): a terminal row of the sidebar or a pane header carries an entity onto
// the stage. Thread rows keep v1's own pointer drag (threadContextDrag); both feed the stage's one resolver, so the
// composer-first precedence holds for every source. A drag starts after 4px, Escape or a lost pointer cancels it.
import { useSyncExternalStore } from "react";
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

/** Begins tracking a possible drag from a pointerdown; document listeners end it on release, Escape or blur. */
export function beginMuxDrag(start: PointerStart, payload: MuxDragPayload, target: Pick<Document, "addEventListener" | "removeEventListener"> = document): void {
  if (start.button !== 0 || !start.isPrimary || start.pointerType === "touch") return;
  let active = false;
  const move = (event: PointerEvent) => {
    if (!active && Math.hypot(event.clientX - start.clientX, event.clientY - start.clientY) < MUX_DRAG_START_PX) return;
    active = true;
    event.preventDefault();
    publish({ payload, x: event.clientX, y: event.clientY });
  };
  const finish = (drop: boolean) => {
    target.removeEventListener("pointermove", move as EventListener);
    target.removeEventListener("pointerup", up as EventListener);
    target.removeEventListener("pointercancel", cancel);
    target.removeEventListener("keydown", key as EventListener);
    const last = current;
    publish(null);
    if (drop && active && last) dropHandler?.(last);
  };
  const up = (event: PointerEvent) => {
    if (active && current) current = { ...current, x: event.clientX, y: event.clientY };
    finish(true);
  };
  const cancel = () => finish(false);
  const key = (event: KeyboardEvent) => { if (event.key === "Escape") finish(false); };
  target.addEventListener("pointermove", move as EventListener);
  target.addEventListener("pointerup", up as EventListener);
  target.addEventListener("pointercancel", cancel);
  target.addEventListener("keydown", key as EventListener);
}

/** Test seam: drop any drag in flight. */
export function __resetMuxDragForTests(): void {
  current = null;
  dropHandler = null;
}

