// Host frame routing core (Part 3 Wave 6A, from the web host client's frames.ts): the folds the frame dispatcher runs
// on its own maps (browser tab owners, cleanup run ends, agent cursors, keyed watches) and the small frame readers it
// branches on. The caller owns the maps and notifies its listeners.
import type { AgentCursorSnapshot, HostFrame, PreviewFrameEvent, StorageCleanupRun, ThreadCard } from "@goat2/contracts-rs";
import type { AgentCursorFrameEvent } from "./clientSharedTypes.ts";
import { isStaleCardUpdate } from "./cardSync.ts";
import { visibleBotCard } from "./botNotifyDedup.ts";
import { presentFenced } from "./deriveThread.ts";
import type { BrowserOwnerFrame, BrowserOwnersCaughtUpFrame } from "./threadCommands.ts";
import { threadKey } from "./threadIdentity.ts";
import type { VcsBranchUpdateEvent, VcsStatusUpdateEvent } from "./watchCommands.ts";
import { TERMINAL_INPUT_OVERFLOW, type FrameOf } from "./wire.ts";

/** A browser tab owner record or the end of a thread's owner replay. */
export type BrowserOwnerFeedFrame = FrameOf<HostFrame, "browser_tab_owner" | "browser_tab_owners_caught_up">;

/**
 * Folds a browser tab owner frame of a thread's current subscription (viewSubId) into owners (by thread, then tab) and
 * ready (the marker that ended each thread's replay): "notify" when listeners hear it, "clear" when a malformed record drops the thread's
 * owners, "drop" when it is ignored (another subscription, another machine, an older sequence).
 */
export function foldBrowserOwnerFrame(
  owners: Map<string, Map<string, BrowserOwnerFrame>>,
  ready: Map<string, BrowserOwnersCaughtUpFrame>,
  frame: BrowserOwnerFeedFrame,
  viewSubId: string | null | undefined,
): "notify" | "clear" | "drop" {
  if (viewSubId !== frame.subId) return "drop";
  if (frame.type === "browser_tab_owners_caught_up") {
    if (!owners.has(frame.threadId)) owners.set(frame.threadId, new Map());
    ready.set(frame.threadId, frame);
    return "notify";
  }
  if (frame.machine !== undefined) return "drop";
  if (typeof frame.tabId !== "string" || !Number.isSafeInteger(frame.sequence) || frame.sequence < 1 || !Number.isSafeInteger(frame.generation) || frame.generation < 1 || typeof frame.owner !== "string") {
    return "clear";
  }
  const byTab = owners.get(frame.threadId) ?? new Map<string, BrowserOwnerFrame>();
  const previous = byTab.get(frame.tabId);
  if (previous && frame.sequence <= previous.sequence) return "drop";
  byTab.set(frame.tabId, frame); // Keep closed records as sequence watermarks until the next replay.
  owners.set(frame.threadId, byTab);
  return "notify";
}

/** Cleanup runs that ended, kept by id: a waiter finds its run's end even after the next run started. */
export const CLEANUP_RUN_ENDS_KEPT = 32;

/** Records a storage cleanup run: a finished one joins ends (newest last, the oldest dropped past
 * CLEANUP_RUN_ENDS_KEPT). Returns the highest run number seen (runs never overlap). */
export function recordCleanupRun(ends: Map<string, StorageCleanupRun>, highest: number, run: StorageCleanupRun): number {
  if (run.state !== "running") {
    ends.delete(run.runId);
    ends.set(run.runId, run);
    for (const id of ends.keys()) {
      if (ends.size <= CLEANUP_RUN_ENDS_KEPT) break;
      ends.delete(id);
    }
  }
  return Math.max(highest, run.number);
}

/** What a card frame of the current cards subscription does: the card written under its key (null removes it) and
 * whether its key leaves the replay's known-unfenced set; null when an older card loses. */
export type CardFrameStep = { readonly key: string; readonly card: ThreadCard | null; readonly forgetUnfenced: boolean } | null;

/**
 * card_changed / card_removed. During a no-cursor catch-up (fullSyncCards) every card replaces the cached one whatever
 * its cardSeq and is recorded as seen; otherwise an older cardSeq loses. A fenced card (lane C C5-3) is stored as
 * stopped, so every reader sees it stopped.
 */
export function cardFrameStep(
  frame: FrameOf<HostFrame, "card_changed" | "card_removed">,
  cards: Readonly<Record<string, ThreadCard>>,
  fullSyncCards: Set<string> | null,
): CardFrameStep {
  if (frame.type === "card_removed") return { key: threadKey(frame.threadId, frame.machine), card: null, forgetUnfenced: true };
  const key = threadKey(frame.card.id, frame.card.machine);
  if (fullSyncCards) fullSyncCards.add(key);
  else if (isStaleCardUpdate(cards[key], frame.card)) return null;
  return { key, card: presentFenced(visibleBotCard(frame.card, cards[key])), forgetUnfenced: Boolean(frame.card.fenced) };
}

/** A frame naming another machine's thread carries the machine-scoped thread key from here on. */
export function scopeFrameThread(frame: HostFrame): HostFrame {
  if ("threadId" in frame && "machine" in frame && frame.machine && typeof frame.threadId === "string") {
    return { ...frame, threadId: threadKey(frame.threadId, frame.machine) } as HostFrame;
  }
  if (frame.type === "live_view_control_changed" && frame.machine) {
    return {
      ...frame,
      control: { ...frame.control, threadId: threadKey(frame.control.threadId, frame.machine) },
    };
  }
  return frame;
}

/** A thread's own input stream (its lines and live text): a pending ended-run clear of that thread applies first. */
export function isThreadInputStreamFrame(frame: HostFrame): frame is FrameOf<HostFrame, "thread_event" | "thread_event_batch" | "text_append"> {
  return frame.type === "thread_event" || frame.type === "thread_event_batch" || frame.type === "text_append";
}

/**
 * A terminal notice the host sends without subId or reqId (terminal_error, message "<terminalId>:<detail>"):
 * undefined for any other frame, null when it names no terminal, else the terminal and whether the input queue
 * overflowed (the notice is then the one message the paste gets).
 */
export function terminalErrorNotice(frame: HostFrame): { readonly terminalId: string; readonly overflowed: boolean } | null | undefined {
  if (frame.type !== "error" || frame.code !== "terminal_error" || frame.subId !== undefined || frame.reqId !== undefined) return undefined;
  const separator = frame.message.indexOf(":");
  if (separator <= 0) return null;
  return { terminalId: frame.message.slice(0, separator), overflowed: frame.message.slice(separator) === TERMINAL_INPUT_OVERFLOW };
}

/** Max visible agent cursor entries retained if a hidden/yielded frame is missed (LRU evicted). */
export const MAX_AGENT_CURSORS = 64;

/** The agent cursor event every overlay listener hears; lastCursors (by thread and target) keeps the visible ones. */
export function agentCursorEvent(frame: FrameOf<HostFrame, "agent_cursor">, lastCursors: Map<string, AgentCursorFrameEvent>): AgentCursorFrameEvent {
  const event: AgentCursorFrameEvent = { threadId: frame.threadId, snapshot: frame.snapshot, subId: frame.subId, ...(frame.machine !== undefined ? { machine: frame.machine } : {}) };
  const key = `${frame.threadId}\u0000${frame.snapshot.identity.targetId}`;
  if (frame.snapshot.phase === "hidden" || frame.snapshot.phase === "yielded") {
    lastCursors.delete(key);
  } else {
    lastCursors.delete(key);
    lastCursors.set(key, event);
    while (lastCursors.size > MAX_AGENT_CURSORS) {
      const oldest = lastCursors.keys().next().value;
      if (oldest === undefined) break;
      lastCursors.delete(oldest);
    }
  }
  return event;
}

/** Folds an agent cursor of a thread's current subscription (viewSubId) into its cursors by target, most recent last;
 * true when the thread's cursors changed. */
export function foldThreadAgentCursor(
  byThread: Map<string, Map<string, AgentCursorSnapshot>>,
  frame: FrameOf<HostFrame, "agent_cursor">,
  viewSubId: string | null | undefined,
): boolean {
  if (viewSubId === undefined || viewSubId !== frame.subId) return false;
  const targetId = frame.snapshot.identity.targetId;
  let byTarget = byThread.get(frame.threadId);
  if (byTarget?.get(targetId) === frame.snapshot) return false;
  if (frame.snapshot.phase === "hidden") {
    if (!byTarget?.delete(targetId)) return false;
    if (byTarget.size === 0) byThread.delete(frame.threadId);
    return true;
  }
  if (!byTarget) {
    byTarget = new Map();
    byThread.set(frame.threadId, byTarget);
  }
  // Re-insert so Map iteration order tracks recency (oldest -> newest).
  byTarget.delete(targetId);
  byTarget.set(targetId, frame.snapshot);
  return true;
}

/** A keyed watch whose subscription the host refused or dropped: removed from subs and its subId cleared. */
export function takeRefusedWatch<W extends { subId: string | null }>(subs: Map<string, W>, subId: string): W | undefined {
  const watch = subs.get(subId);
  subs.delete(subId);
  if (watch && watch.subId === subId) watch.subId = null;
  return watch;
}

/** The error a keyed watch's onError hears for a refusal frame. */
export function watchRefusal(frame: FrameOf<HostFrame, "error">): { readonly code: string; readonly message: string } {
  return { code: frame.code, message: frame.message || frame.code };
}

export function vcsStatusEvent(frame: FrameOf<HostFrame, "vcs_status_changed">): VcsStatusUpdateEvent {
  return {
    cwd: frame.cwd,
    revision: frame.revision,
    ...(frame.updateKind !== undefined ? { updateKind: frame.updateKind } : {}),
    status: frame.status,
    ...(frame.machine !== undefined ? { machine: frame.machine } : {}),
  };
}

export function vcsBranchEvent(frame: FrameOf<HostFrame, "vcs_branch_changed">): VcsBranchUpdateEvent {
  return { cwd: frame.cwd, refName: frame.refName, isRepo: frame.isRepo, ...(frame.machine !== undefined ? { machine: frame.machine } : {}) };
}

/** What a live preview shows when its stream is gone: no picture from before it (fail closed). A new event each time. */
export function previewUnsupported(): PreviewFrameEvent {
  return { type: "unavailable", reason: "unsupported" };
}

/** An older host's unscoped bad_frame for subscribe_preview_frames: every preview watch is unsupported there. */
export function isPreviewSubscribeRefusal(frame: HostFrame): boolean {
  return frame.type === "error" && frame.subId === undefined && frame.code === "bad_frame" && /subscribe_preview_frames/i.test(frame.message);
}
