// View releases and streaming changes drive idle memory reclaim in the page and desktop main process.
// Send events only, without polling.
import { useEffect, useRef } from "react";
import type { DesktopRendererActivity } from "../env.d.ts";
import { noteIdleReclaimCandidate, setIdleReclaimBusy } from "../lib/idleMemoryReclaim.ts";
import type { UiState } from "../ui-state/uiState.ts";
import type { ThreadCard } from "./wire.ts";

export interface IdleReclaimView {
  /** The main column's content: mode plus the bot or thread it shows. */
  readonly viewKey: string;
  readonly panelOpen: boolean;
  readonly panelThreadId: string | null;
  readonly splitThreadId: string | null;
  /** A turn is streaming in some thread. */
  readonly busy: boolean;
}

type ViewUi = Pick<UiState, "mode" | "botId" | "threadId" | "panelOpen" | "panelThreadId" | "splitThreadId" | "nativeAgent">;

export function idleReclaimViewOf(ui: ViewUi, busy: boolean): IdleReclaimView {
  const shown = ui.mode === "bots" ? ui.botId : ui.mode === "threads" ? (ui.threadId ?? "") : "";
  return {
    viewKey: ui.mode + "\u0000" + shown + "\u0000" + (ui.nativeAgent?.key ?? ""),
    panelOpen: ui.panelOpen,
    panelThreadId: ui.panelThreadId,
    splitThreadId: ui.splitThreadId ?? null,
    busy,
  };
}

/** The signals one view change sends; the first view only reports a stream already running. */
export function idleReclaimSignals(previous: IdleReclaimView | null, next: IdleReclaimView): DesktopRendererActivity[] {
  if (previous === null) return next.busy ? ["stream-busy"] : [];
  const signals: DesktopRendererActivity[] = [];
  if (previous.viewKey !== next.viewKey) signals.push("thread-switch");
  if (
    (previous.panelOpen && !next.panelOpen) ||
    (previous.panelThreadId !== null && next.panelThreadId === null) ||
    (previous.splitThreadId !== null && next.splitThreadId === null)
  ) {
    signals.push("panel-close");
  }
  if (!previous.busy && next.busy) signals.push("stream-busy");
  if (previous.busy && !next.busy) signals.push("stream-idle");
  return signals;
}

/** Only visible threads count as busy so background and remote turns cannot indefinitely delay reclaim. */
export function visibleReclaimThreadIds(ui: ViewUi, activeBotThreadId: string | null = null): ReadonlyArray<string> {
  const ids: string[] = [];
  if (ui.mode === "threads") {
    if (ui.threadId) ids.push(ui.threadId);
    if (ui.splitThreadId && !ids.includes(ui.splitThreadId)) ids.push(ui.splitThreadId);
  } else if (ui.mode === "bots") {
    if (activeBotThreadId) ids.push(activeBotThreadId);
  }
  if (ui.panelOpen && ui.panelThreadId && !ids.includes(ui.panelThreadId)) {
    ids.push(ui.panelThreadId);
  }
  return ids;
}

/** True only while a thread currently open/visible in this window is running (never background or remote-fleet threads). */
export function hasVisibleRunningThread(
  cards: Readonly<Record<string, Pick<ThreadCard, "status">>>,
  ui: ViewUi,
  activeBotThreadId: string | null = null,
): boolean {
  for (const id of visibleReclaimThreadIds(ui, activeBotThreadId)) {
    if (cards[id]?.status === "running") return true;
  }
  return false;
}

export function useDesktopIdleReclaimSignals(view: IdleReclaimView): void {
  const previous = useRef<IdleReclaimView | null>(null);
  const { viewKey, panelOpen, panelThreadId, splitThreadId, busy } = view;
  // ratchet-allow react-effect-hooks -- reports committed view changes to the desktop main process and the page's reclaim (external systems)
  useEffect(() => {
    const next: IdleReclaimView = { viewKey, panelOpen, panelThreadId, splitThreadId, busy };
    const before = previous.current;
    previous.current = next;
    const signals = idleReclaimSignals(before, next);
    setIdleReclaimBusy(busy);
    for (const kind of signals) if (kind !== "stream-busy") noteIdleReclaimCandidate(kind);
    const bridge = typeof window === "undefined" ? undefined : window.goat2Desktop;
    if (typeof bridge?.noteRendererActivity !== "function") return;
    for (const kind of signals) {
      try {
        bridge.noteRendererActivity(kind);
      } catch {
        // A hint only: the app keeps working without it.
      }
    }
  }, [viewKey, panelOpen, panelThreadId, splitThreadId, busy]);
}
