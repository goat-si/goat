// The drawn terminal surfaces of this window by thread and terminal (Part 7 MUX-3 §4): the multiplexer reads one to
// check focus and scroll position, take a selection, or hand it a chat code block as a bracketed paste. A surface
// registers while its viewport is mounted; the newest registration of a terminal wins.

import type { PasteHazardReport } from "@goat2/client";
import type { PasteChoice } from "./ghostty/surface";

export interface TerminalSurfaceHandle {
  /** The viewport element (focus and visibility checks). */
  readonly element: HTMLElement;
  isAtBottom(): boolean;
  scrollToBottom(): void;
  hasSelection(): boolean;
  getSelection(): string;
  /** Sends already-encoded input to the PTY in order with typed keys; false when the terminal takes no input now.
   * requireBracketedPaste: dropped at dispatch if the program turned bracketed paste off meanwhile. */
  sendInput(data: string, requireBracketedPaste?: boolean): boolean;
  /** Blocks keystrokes and draws a hollow cursor (reconnecting: the buffer stays readable and copyable). */
  setInputBlocked(blocked: boolean): void;
  /** The program enabled bracketed paste (DEC mode 2004). */
  isBracketedPaste(): boolean;
  /** Asks the person about a hazardous paste, over this terminal. */
  confirmPaste(report: PasteHazardReport): Promise<PasteChoice>;
  focus(): void;
  /** Fires after new output is drawn; returns the unsubscribe. */
  onOutput(listener: () => void): () => void;
}

export const MAX_FOCUSED_AT_ENTRIES = 256;
const surfaces = new Map<string, TerminalSurfaceHandle[]>();
const focusedAt = new Map<string, number>();
const listeners = new Set<() => void>();
let version = 0;

const keyOf = (threadId: string, terminalId: string) => threadId + "\n" + terminalId;

function recordFocusedAt(key: string, at: number): void {
  focusedAt.delete(key);
  focusedAt.set(key, at);
  while (focusedAt.size > MAX_FOCUSED_AT_ENTRIES) {
    let victim: string | undefined;
    for (const candidate of focusedAt.keys()) {
      if (!surfaces.has(candidate)) {
        victim = candidate;
        break;
      }
    }
    if (victim === undefined) victim = focusedAt.keys().next().value;
    if (victim === undefined) break;
    focusedAt.delete(victim);
  }
}

function emit() {
  version += 1;
  for (const listener of listeners) listener();
}

export function registerTerminalSurface(threadId: string, terminalId: string, handle: TerminalSurfaceHandle): () => void {
  const key = keyOf(threadId, terminalId);
  surfaces.set(key, [...(surfaces.get(key) ?? []), handle]);
  const onFocus = () => { recordFocusedAt(key, Date.now()); };
  handle.element.addEventListener("focusin", onFocus);
  emit();
  return () => {
    handle.element.removeEventListener("focusin", onFocus);
    const rest = (surfaces.get(key) ?? []).filter((entry) => entry !== handle);
    if (rest.length === 0) surfaces.delete(key);
    else surfaces.set(key, rest);
    emit();
  };
}

export function terminalSurface(threadId: string, terminalId: string): TerminalSurfaceHandle | null {
  return surfaces.get(keyOf(threadId, terminalId))?.at(-1) ?? null;
}

/** When the person last focused the terminal in this window (0 when never): Cmd+J attaches the most recent. */
export function terminalLastFocusedAt(threadId: string, terminalId: string): number {
  return focusedAt.get(keyOf(threadId, terminalId)) ?? 0;
}

/** The drawn terminal that holds focus now, or null. */
export function focusedTerminalSurface(): { readonly threadId: string; readonly terminalId: string; readonly handle: TerminalSurfaceHandle } | null {
  if (typeof document === "undefined" || document.activeElement === null) return null;
  const active = document.activeElement;
  for (const [key, handles] of surfaces) {
    const handle = handles.at(-1);
    if (!handle?.element.contains(active)) continue;
    const split = key.indexOf("\n");
    return { threadId: key.slice(0, split), terminalId: key.slice(split + 1), handle };
  }
  return null;
}

function shown(element: HTMLElement): boolean {
  return element.isConnected && element.getClientRects().length > 0 && element.closest("[inert]") === null;
}

/** The multiplexer's pick of the terminal beside a chat (a Space pane), when it has one. */
let adjacentResolver: ((threadId: string) => { readonly threadId: string; readonly terminalId: string } | null) | null = null;

export function setAdjacentTerminalResolver(resolver: typeof adjacentResolver): () => void {
  adjacentResolver = resolver;
  return () => { if (adjacentResolver === resolver) adjacentResolver = null; };
}

/** The terminal a chat's code block goes to: the Space's pick, else the thread's own shown terminal focused last. */
export function adjacentTerminalFor(threadId: string): { readonly threadId: string; readonly terminalId: string; readonly handle: TerminalSurfaceHandle } | null {
  const picked = adjacentResolver?.(threadId) ?? null;
  if (picked) {
    const handle = terminalSurface(picked.threadId, picked.terminalId);
    if (handle && shown(handle.element)) return { ...picked, handle };
  }
  let best: { threadId: string; terminalId: string; handle: TerminalSurfaceHandle; at: number } | null = null;
  for (const [key, handles] of surfaces) {
    const split = key.indexOf("\n");
    const handle = handles.at(-1);
    if (key.slice(0, split) !== threadId || !handle || !shown(handle.element)) continue;
    const at = focusedAt.get(key) ?? 0;
    if (best === null || at > best.at) best = { threadId, terminalId: key.slice(split + 1), handle, at };
  }
  return best;
}

export function subscribeTerminalSurfaces(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function terminalSurfacesVersion(): number {
  return version;
}

/** The terminal's viewport holds focus and the window is visible and focused: attention would only interrupt. */
export function terminalFocusedAndVisible(threadId: string, terminalId: string): boolean {
  const handle = terminalSurface(threadId, terminalId);
  if (!handle || typeof document === "undefined") return false;
  const active = document.activeElement;
  return active !== null && handle.element.contains(active) && document.visibilityState === "visible" && document.hasFocus();
}
