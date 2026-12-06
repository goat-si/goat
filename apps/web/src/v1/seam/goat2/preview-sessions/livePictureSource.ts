// Adapted from GOAT 1 apps/web/src/components/preview/sessions/PreviewSessionThumbnail.tsx:28-36,225-245
// and apps/web/src/state/previewSessions.ts:25-46 @916b5ccc1b2.
import { useEffect, useState, useSyncExternalStore } from "react";
import {
  PREVIEW_FRAME_MAX_WIDTH,
  PREVIEW_FRAME_MIN_INTERVAL_MS,
  type AgentCursorSnapshot,
  type LiveViewControlState,
  type PreviewFrameEvent,
  type PreviewFrameSurface,
} from "@goat2/contracts-rs";
import type { PreviewSessionFrameEvent } from "@goat/contracts";
import type { HostClient } from "../../../../host/client.ts";

const MAX_PRIVATE_CARDS = 256;
/** Remembers cards that received a `private` refusal across stack unmount/remount cycles. */
const privateCards = new Set<string>();
/** Remembers desktop cards whose live WebSocket disconnected (e.g. mid-send cancel on Stop/Private). */
const disconnectedCards = new Set<string>();

function addBounded(set: Set<string>, cardId: string): void {
  if (set.has(cardId)) return;
  if (set.size >= MAX_PRIVATE_CARDS) {
    const oldest = set.values().next().value;
    if (oldest !== undefined) set.delete(oldest);
  }
  set.add(cardId);
}

export function markPreviewCardPrivate(cardId: string): void {
  addBounded(privateCards, cardId);
}

export function clearPreviewCardPrivate(cardId: string): void {
  privateCards.delete(cardId);
}

export function wasPreviewCardPrivate(cardId: string): boolean {
  return privateCards.has(cardId);
}

export function markPreviewCardDisconnected(cardId: string): void {
  addBounded(disconnectedCards, cardId);
}

export function clearPreviewCardDisconnected(cardId: string): void {
  disconnectedCards.delete(cardId);
}

export function wasPreviewCardDisconnected(cardId: string): boolean {
  return disconnectedCards.has(cardId);
}

const noopSubscribe = () => () => {};

/** Primitive connection + disconnect-epoch snapshot so cards clear retained JPEGs on WS teardown. */
export function useHostConnectionEpoch(client: HostClient | null): string {
  return useSyncExternalStore(
    client?.subscribe ?? noopSubscribe,
    () => {
      if (!client) return "1:0";
      const open = client.getSnapshot().connection === "open" ? 1 : 0;
      const epoch = typeof client.getPreviewDisconnectEpoch === "function"
        ? client.getPreviewDisconnectEpoch()
        : 0;
      return `${open}:${epoch}`;
    },
    () => "1:0",
  );
}

/** Subscribes to live frames only while the session card is visible. */
export interface LivePictureSource {
  subscribe(environmentId: string, sessionId: string, onEvent: (event: PreviewSessionFrameEvent) => void): () => void;
}

/** Whether the document is visible; a backgrounded or minimized window streams nothing (v1 PreviewSessionThumbnail.tsx:28-36). */
export function useDocumentVisible(doc: Document | undefined = typeof document === "undefined" ? undefined : document): boolean {
  return useSyncExternalStore(
    (onChange) => {
      if (!doc) return () => {};
      doc.addEventListener("visibilitychange", onChange);
      return () => doc.removeEventListener("visibilitychange", onChange);
    },
    () => (doc ? doc.visibilityState === "visible" : true),
    () => true,
  );
}

export interface LivePreviewTarget {
  readonly cardId?: string | undefined;
  readonly threadId: string;
  readonly surface?: PreviewFrameSurface | undefined;
  readonly tabId?: string | undefined;
  readonly bundleId?: string | undefined;
  readonly target?: string | undefined;
}

/**
 * Streams live desktop frames for one visible card over `HostClient.subscribePreviewFrames`,
 * at v1's cadence (480px max width, 500ms minimum interval). Unsubscribes immediately when
 * hidden, stopped, or unmounted so capture stops on the host, and resets the live event
 * whenever the subscription target or watching state changes.
 */
const EMPTY_FRAME_STATE: {
  readonly client: HostClient | null;
  readonly subKey: string | null;
  readonly event: PreviewFrameEvent | null;
} = {
  client: null,
  subKey: null,
  event: null,
};

export function useLiveDesktopFrame(
  client: HostClient | null,
  target: LivePreviewTarget | null,
  watching: boolean,
  options: { readonly maxWidth?: number; readonly frameIntervalMs?: number } = {},
): PreviewFrameEvent | null {
  const [state, setState] = useState(EMPTY_FRAME_STATE);
  const cardId = target?.cardId;
  const threadId = target?.threadId ?? null;
  const surface = target?.surface;
  const tabId = target?.tabId;
  const bundleId = target?.bundleId;
  const label = target?.target;
  const maxWidth = options.maxWidth ?? PREVIEW_FRAME_MAX_WIDTH;
  const frameIntervalMs = options.frameIntervalMs ?? PREVIEW_FRAME_MIN_INTERVAL_MS;
  const key = target
    ? `${cardId ?? ""}\0${target.threadId}\0${surface ?? ""}\0${tabId ?? ""}\0${bundleId ?? ""}\0${label ?? ""}\0${maxWidth}\0${frameIntervalMs}`
    : null;
  const subKey = watching && client && threadId && typeof client.subscribePreviewFrames === "function" ? key : null;

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to external host preview_frame WebSocket stream while visible
  useEffect(() => {
    if (!subKey || !client || !threadId || typeof client.subscribePreviewFrames !== "function") return;
    let active = true;
    const unsubscribe = client.subscribePreviewFrames(
      {
        threadId,
        ...(surface === "browser" ? { surface } : {}),
        ...(surface === "browser" && tabId ? { tabId } : {}),
        ...(bundleId ? { bundleId } : {}),
        ...(label ? { target: label } : {}),
        maxWidth,
        frameIntervalMs,
      },
      (event) => {
        if (!active) return;
        setState({ client, subKey, event });
      },
      () => {
        if (!active) return;
        if (cardId) markPreviewCardDisconnected(cardId);
        setState({ client, subKey, event: null });
      },
    );
    return () => {
      active = false;
      unsubscribe();
      setState((prev) => (prev.client === client && prev.subKey === subKey ? EMPTY_FRAME_STATE : prev));
    };
  }, [client, subKey, cardId, threadId, surface, tabId, bundleId, label, maxWidth, frameIntervalMs]);

  return subKey !== null && state.subKey === subKey && state.client === client ? state.event : null;
}

export type LiveDesktopFrame = Extract<PreviewFrameEvent, { type: "frame" }>;

/**
 * Extracts a numeric desktop window id from a cursor `targetId` (e.g. `"window:42"`, `"win:42"`, or `"42"`).
 * Returns `null` when the target id does not encode a numeric window identifier.
 */
export function extractWindowIdFromTargetId(targetId: string | null | undefined): number | null {
  if (typeof targetId !== "string") return null;
  const trimmed = targetId.trim();
  if (trimmed.length === 0) return null;
  const match = /^(?:(?:window|win)[:_-])?(\d+)$/i.exec(trimmed);
  if (!match?.[1]) return null;
  const parsed = Number(match[1]);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : null;
}

/**
 * Minor negative client-vs-host clock skew tolerance (in ms) when comparing browser-observed
 * cursor timestamps against host `frame.capturedAt`.
 */
export const CURSOR_CLOCK_SKEW_TOLERANCE_MS = 250;

/** Whether a cursor phase represents an active (visible) cursor rather than hidden/yielded. */
export function isActiveCursorPhase(
  phase: AgentCursorSnapshot["phase"] | null | undefined,
): boolean {
  return phase !== undefined && phase !== null && phase !== "hidden" && phase !== "yielded";
}

/**
 * Freshness gate for pairing an unpaired fallback cursor with a captured frame:
 * - Rejects `hidden` / `yielded` phases explicitly.
 * - Keeps stationary active cursors visible across consecutive frames while phase is active
 *   (not `hidden`/`yielded`), instead of dropping them when `frame.capturedAt` advances.
 * - When evaluating raw client-vs-host timestamps without an active phase, tolerates minor
 *   negative client-vs-host clock skew (`CURSOR_CLOCK_SKEW_TOLERANCE_MS`, 250ms) rather than
 *   enforcing a strict `cursorAt >= capturedAt` browser-vs-host wall-clock check.
 */
export function isCursorFreshForFrame(
  cursorAt: number | null | undefined,
  capturedAt: number | null | undefined,
  options?: {
    readonly phase?: AgentCursorSnapshot["phase"] | null | undefined;
    readonly skewToleranceMs?: number | undefined;
  },
): boolean {
  if (options?.phase === "hidden" || options?.phase === "yielded") {
    return false;
  }
  if (isActiveCursorPhase(options?.phase)) {
    return true;
  }
  if (
    typeof cursorAt === "number" &&
    Number.isFinite(cursorAt) &&
    typeof capturedAt === "number" &&
    Number.isFinite(capturedAt)
  ) {
    const toleranceMs =
      typeof options?.skewToleranceMs === "number" &&
      Number.isFinite(options.skewToleranceMs) &&
      options.skewToleranceMs >= 0
        ? options.skewToleranceMs
        : CURSOR_CLOCK_SKEW_TOLERANCE_MS;
    return cursorAt + toleranceMs >= capturedAt;
  }
  return true;
}

/**
 * Pairs a live desktop preview frame with its authoritative agent cursor snapshot:
 * 1. Prefer host-paired `frame.cursorState` (or synthesized legacy `frame.cursor`) captured at `capturedAt`.
 * 2. Otherwise fall back to the live cursor stream while active (tolerating minor negative
 *    client-vs-host skew and keeping stationary active cursors visible across consecutive frames)
 *    and matching `frame.windowId` (enabling accurate multi-card desktop live frames without a single-card cap).
 */
export function pairLiveFrameCursor(input: {
  readonly frame: LiveDesktopFrame | null;
  readonly fallbackCursor: AgentCursorSnapshot | null;
  readonly fallbackCursorAt?: number | null | undefined;
  readonly threadId: string;
  readonly runId: string;
  readonly allowUnscopedFallback?: boolean | undefined;
}): AgentCursorSnapshot | null {
  const { frame, fallbackCursor, fallbackCursorAt, threadId, runId, allowUnscopedFallback = true } = input;
  if (frame === null) return null;

  if (frame.cursorState) {
    if (frame.cursorState.phase === "hidden" || frame.cursorState.phase === "yielded") {
      return null;
    }
    if (
      frame.windowId !== undefined &&
      extractWindowIdFromTargetId(frame.cursorState.identity.targetId) !== null &&
      extractWindowIdFromTargetId(frame.cursorState.identity.targetId) !== frame.windowId
    ) {
      return null;
    }
    return frame.cursorState;
  }

  if (frame.cursor) {
    if (frame.windowId !== undefined && frame.cursor.windowId !== frame.windowId) {
      return null;
    }
    return {
      identity: {
        environmentId: threadId,
        runId,
        turnId: "",
        targetId: `window:${frame.cursor.windowId}`,
        generation: 1,
        sequence: frame.seq,
      },
      phase: frame.cursor.phase,
      point: frame.cursor.point,
    };
  }

  if (fallbackCursor === null) return null;
  if (fallbackCursor.phase === "hidden" || fallbackCursor.phase === "yielded") return null;

  if (!isCursorFreshForFrame(fallbackCursorAt, frame.capturedAt, { phase: fallbackCursor.phase })) {
    return null;
  }

  const cursorWindowId = extractWindowIdFromTargetId(fallbackCursor.identity.targetId);
  if (frame.windowId !== undefined) {
    if (cursorWindowId !== null) {
      return cursorWindowId === frame.windowId ? fallbackCursor : null;
    }
    return allowUnscopedFallback ? fallbackCursor : null;
  }

  return allowUnscopedFallback ? fallbackCursor : null;
}

/**
 * Tracks when the latest live cursor snapshot reference was first observed (via effect, zero render-time mutation).
 * Paired with `isCursorFreshForFrame`, minor negative client-vs-host clock skew is tolerated and
 * stationary active cursors remain visible across consecutive frames until hidden or yielded.
 */
export function useObservedCursorTimestamp(snapshot: AgentCursorSnapshot | null): number | null {
  const [tracked, setTracked] = useState<{
    readonly snapshot: AgentCursorSnapshot | null;
    readonly observedAt: number | null;
  }>({ snapshot: null, observedAt: null });

  // oxlint-disable-next-line goat/react-effect-budget -- records observation wall time for external live cursor snapshots
  useEffect(() => {
    setTracked((prev) => {
      if (prev.snapshot === snapshot) return prev;
      if (snapshot === null || !isActiveCursorPhase(snapshot.phase)) {
        return { snapshot, observedAt: null };
      }
      return { snapshot, observedAt: Date.now() };
    });
  }, [snapshot]);

  return tracked.snapshot === snapshot ? tracked.observedAt : null;
}

export interface LiveViewControlTarget {
  readonly threadId: string;
  readonly surface: PreviewFrameSurface;
  readonly tabId?: string | undefined;
}

interface LiveViewControlBucket {
  readonly listeners: Set<() => void>;
  readonly states: Map<string, LiveViewControlState>;
  readonly subscribe: (listener: () => void) => () => void;
  offControl: (() => void) | null;
  offConn: (() => void) | null;
  lastEpoch: number;
}

const liveViewBuckets = new WeakMap<HostClient, LiveViewControlBucket>();

function liveViewControlKey(threadId: string, surface: PreviewFrameSurface, tabId?: string): string {
  return `${threadId}\0${surface}\0${tabId ?? ""}`;
}

function getLiveViewBucket(client: HostClient): LiveViewControlBucket {
  let bucket = liveViewBuckets.get(client);
  if (!bucket) {
    const created: LiveViewControlBucket = {
      listeners: new Set(),
      states: new Map(),
      offControl: null,
      offConn: null,
      lastEpoch: typeof client.getPreviewDisconnectEpoch === "function" ? client.getPreviewDisconnectEpoch() : 0,
      subscribe: (listener) => {
        if (typeof client.subscribeLiveViewControl !== "function") return () => undefined;
        created.listeners.add(listener);
        if (created.offControl === null) {
          created.offControl = client.subscribeLiveViewControl((control) => {
            const controlKey = liveViewControlKey(control.threadId, control.surface, control.tabId);
            created.states.set(controlKey, control);
            notifyLiveViewBucket(created);
          });
          created.offConn = client.subscribe(() => {
            const epoch = typeof client.getPreviewDisconnectEpoch === "function" ? client.getPreviewDisconnectEpoch() : 0;
            const open = client.getSnapshot().connection === "open";
            if (!open || epoch !== created.lastEpoch) {
              created.lastEpoch = epoch;
              if (created.states.size > 0) {
                created.states.clear();
                notifyLiveViewBucket(created);
              }
            }
          });
        }
        return () => {
          created.listeners.delete(listener);
          if (created.listeners.size === 0) {
            created.offControl?.();
            created.offConn?.();
            created.offControl = null;
            created.offConn = null;
          }
        };
      },
    };
    liveViewBuckets.set(client, created);
    bucket = created;
  }
  return bucket;
}

function notifyLiveViewBucket(bucket: LiveViewControlBucket): void {
  for (const listener of bucket.listeners) listener();
}

/**
 * External-store subscription to authoritative `live_view_control_changed` updates for one
 * `(threadId, surface, tabId)` target (0 useEffect hooks; resets cleanly on WS disconnect).
 */
export function useLiveViewControl(
  client: HostClient | null,
  target: LiveViewControlTarget | null,
): LiveViewControlState | null {
  const key = target ? liveViewControlKey(target.threadId, target.surface, target.tabId) : null;
  const subscribe = client && key ? getLiveViewBucket(client).subscribe : noopSubscribe;
  return useSyncExternalStore(
    subscribe,
    () => {
      if (!client || !key) return null;
      const bucket = liveViewBuckets.get(client);
      if (!bucket) return null;
      return (
        bucket.states.get(key) ??
        (target?.tabId ? bucket.states.get(liveViewControlKey(target.threadId, target.surface)) : undefined) ??
        null
      );
    },
    () => null,
  );
}
