// Adapted from GOAT 1 apps/web/src/components/preview/sessions/PreviewSessionThumbnail.tsx:28-36,225-245
// and apps/web/src/state/previewSessions.ts:25-46 @916b5ccc1b2.
import { useEffect, useState, useSyncExternalStore } from "react";
import { flushSync } from "react-dom";
import {
  PREVIEW_FRAME_MAX_WIDTH,
  PREVIEW_FRAME_MIN_INTERVAL_MS,
  type AgentCursorSnapshot,
  type LiveViewControlState,
  type MachineRef,
  type PreviewFrameCap,
  type PreviewFrameEvent,
  type PreviewFrameSurface,
} from "@goat2/contracts-rs";
import { createBrowserFramePainter, type PresentedFrame } from "../browser/browserFramePainter.ts";
import { browserSubKeyTarget, createUnavailableHandler } from "./browserPictureFrame.tsx";
import type { HostClient } from "../host/client.ts";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { createControlMediaStreamClient } from "./controlMediaStream.ts";

const MAX_PRIVATE_CARDS = 256;
/** Remembers cards that received a `private` refusal across stack unmount/remount cycles. */
const privateCards = new Set<string>();
/** Remembers desktop cards whose live WebSocket disconnected (e.g. mid-send cancel on Stop/Private). */
const disconnectedCards = new Set<string>();
const stoppedRuns = new Map<string, string | undefined>();

export function markPreviewRunStopped(cardId: string, runId: string | undefined): void {
  stoppedRuns.delete(cardId);
  if (stoppedRuns.size >= MAX_PRIVATE_CARDS) {
    const oldest = stoppedRuns.keys().next().value;
    if (oldest !== undefined) stoppedRuns.delete(oldest);
  }
  stoppedRuns.set(cardId, runId);
}

export function wasPreviewRunStopped(cardId: string, runId: string | undefined): boolean {
  return stoppedRuns.has(cardId) && stoppedRuns.get(cardId) === runId;
}

export function clearPriorPreviewRunStop(cardId: string, runId: string | undefined): void {
  if (stoppedRuns.has(cardId) && stoppedRuns.get(cardId) !== runId) stoppedRuns.delete(cardId);
}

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

/** Whether the document is visible; a backgrounded or minimized window streams nothing (v1 PreviewSessionThumbnail.tsx:28-36). */
export { useDocumentVisible } from "../hooks/useDocumentVisible.ts";

export interface LivePreviewTarget {
  readonly cardId?: string | undefined;
  readonly threadId: string;
  /** The thread's machine when it runs on another one (its machine captures; this host relays). */
  readonly machine?: MachineRef | null | undefined;
  readonly surface?: PreviewFrameSurface | undefined;
  readonly tabId?: string | undefined;
  readonly bundleId?: string | undefined;
  readonly target?: string | undefined;
}

interface FrameOptions {
  readonly maxWidth?: number;
  readonly frameIntervalMs?: number;
  readonly frameCap?: PreviewFrameCap;
}

type FrameArgs = [client: HostClient | null, target: LivePreviewTarget | null, watching: boolean];
type Unavailable = Extract<PreviewFrameEvent, { type: "unavailable" }>;
type PictureEvent = PreviewFrameEvent | PresentedFrame | null;

const EMPTY_FRAME_STATE: {
  readonly client: HostClient | null;
  readonly subKey: string | null;
  readonly event: PictureEvent;
} = { client: null, subKey: null, event: null };

export function useLiveDesktopFrame(...args: [...FrameArgs, FrameOptions & { browserEpoch: string }]): PresentedFrame | Unavailable | null;
export function useLiveDesktopFrame(...args: [...FrameArgs, (FrameOptions & { browserEpoch?: undefined })?]): PreviewFrameEvent | null;
export function useLiveDesktopFrame(...args: [...FrameArgs, (FrameOptions & { browserEpoch?: string | undefined })?]): PictureEvent;
export function useLiveDesktopFrame(
  client: HostClient | null, target: LivePreviewTarget | null, watching: boolean,
  options: FrameOptions & { browserEpoch?: string | undefined } = {},
): PictureEvent {
  const [state, setState] = useState(EMPTY_FRAME_STATE);
  const cardId = target?.cardId, threadId = target?.threadId ?? null;
  const machineNodeId = target?.machine?.nodeId ?? "", machineName = target?.machine?.name ?? "";
  const surface = target?.surface, tabId = target?.tabId, bundleId = target?.bundleId;
  const { keyCardId, desktopLabel } = browserSubKeyTarget(surface, cardId, tabId, target?.target);
  const maxWidth = options.maxWidth ?? PREVIEW_FRAME_MAX_WIDTH;
  const frameIntervalMs = options.frameIntervalMs ?? PREVIEW_FRAME_MIN_INTERVAL_MS;
  const frameCapJson = options.frameCap ? JSON.stringify(options.frameCap) : "";
  const browserEpoch = options.browserEpoch;
  const key = target
    ? [keyCardId, threadId, machineNodeId, surface, tabId, bundleId, desktopLabel, maxWidth, frameIntervalMs, frameCapJson, browserEpoch].join("\0")
    : null;
  const subKey = watching && client && threadId && typeof client.subscribePreviewFrames === "function" ? key : null;

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to external host preview_frame WebSocket stream while visible
  useEffect(() => {
    if (!subKey || !client || !threadId || typeof client.subscribePreviewFrames !== "function") return;
    let active = true;
    const frameCap = frameCapJson ? { frameCap: JSON.parse(frameCapJson) as PreviewFrameCap } : {};
    let viewport: Pick<LiveDesktopFrame, "viewportWidth" | "viewportHeight"> = {};
    const publish = (event: PictureEvent) => setState({ client, subKey, event });
    const painter = browserEpoch === undefined
      ? null
      : createBrowserFramePainter((frame) => flushSync(() => publish(frame)));
    const clear = (event: Unavailable | null) => {
      if (!active) return;
      viewport = {};
      painter?.clear();
      publish(event);
    };
    const handleUnavailable = createUnavailableHandler<Unavailable>(() => active, painter, clear);
    const disconnect = () => {
      if (active && cardId) markPreviewCardDisconnected(cardId);
      clear(null);
    };
    let fallbackUnsubscribe: (() => void) | null = null;
    const startLegacySubscription = () => {
      if (!active || fallbackUnsubscribe !== null) return;
      fallbackUnsubscribe = client.subscribePreviewFrames(
        {
          threadId,
          ...(machineNodeId ? { machine: { nodeId: machineNodeId, name: machineName } } : {}),
          ...(surface === "browser" ? { surface } : {}),
          ...(surface === "browser" && tabId ? { tabId } : {}),
          ...(bundleId ? { bundleId } : {}),
          ...(desktopLabel ? { target: desktopLabel } : {}),
          maxWidth,
          frameIntervalMs,
          ...frameCap,
        },
        (event) => {
          if (!active) return;
          if (event.type !== "frame") handleUnavailable(event);
          else if (painter) painter.paint(event);
          else publish(event);
        },
        disconnect,
      );
    };

    const binary = painter && !machineNodeId;
    const httpBase = binary ? hostHttpBase() : null;
    const token = binary ? hostAuthToken() : null;
    let mediaClient: ReturnType<typeof createControlMediaStreamClient> | undefined;
    if (
      painter &&
      httpBase !== null &&
      token !== null &&
      typeof WebSocket === "function" &&
      typeof fetch === "function"
    ) {
      mediaClient = createControlMediaStreamClient(
        {
          httpBase,
          token,
          surface: surface === "browser" ? "browser" : "desktop",
          threadId,
          ...(surface === "browser" && tabId ? { targetId: tabId } : {}),
          ...(bundleId ? { bundleId } : {}),
          maxWidth,
          frameIntervalMs,
          ...frameCap,
        },
        {
          onViewport: (viewportWidth, viewportHeight) => {
            viewport = { viewportWidth, viewportHeight };
          },
          onFrame: ({ width, height, payload }, mime) => {
            if (!active || (mime !== "image/jpeg" && mime !== "image/webp")) return;
            painter.paint({ width, height, ...viewport, mime, data: payload });
          },
          onUnavailable: (reason) => handleUnavailable({ type: "unavailable", reason }),
          onPrivateWipe: () => {
            if (active && cardId) markPreviewCardPrivate(cardId);
            clear({ type: "unavailable", reason: "private" });
          },
          onDisconnected: disconnect,
          onRevoked: () => {
            if (active && cardId) markPreviewCardDisconnected(cardId);
            clear({ type: "unavailable", reason: "stopped" });
          },
          onUnauthorized: startLegacySubscription,
        },
      );
    } else {
      startLegacySubscription();
    }
    return () => {
      active = false;
      painter?.clear();
      mediaClient?.stop();
      fallbackUnsubscribe?.();
      setState((prev) => (prev.client === client && prev.subKey === subKey ? EMPTY_FRAME_STATE : prev));
    };
  }, [
    client, subKey, keyCardId, threadId, machineNodeId, machineName, surface, tabId, bundleId, desktopLabel,
    maxWidth, frameIntervalMs, frameCapJson, browserEpoch,
  ]);

  return subKey !== null && state.subKey === subKey && state.client === client ? state.event : null;
}

export type LiveDesktopFrame = Extract<PreviewFrameEvent, { type: "frame" }>;

/** Accept bare window ids and the window or win prefixes used by cursor targets. */
export function extractWindowIdFromTargetId(targetId: string | null | undefined): number | null {
  if (typeof targetId !== "string") return null;
  const trimmed = targetId.trim();
  if (trimmed.length === 0) return null;
  const match = /^(?:(?:window|win)[:_-])?(\d+)$/i.exec(trimmed);
  if (!match?.[1]) return null;
  const parsed = Number(match[1]);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : null;
}

/** Browser observation time can trail the host's frame timestamp. */
export const CURSOR_CLOCK_SKEW_TOLERANCE_MS = 250;

export function isActiveCursorPhase(
  phase: AgentCursorSnapshot["phase"] | null | undefined,
): boolean {
  return phase !== undefined && phase !== null && phase !== "hidden" && phase !== "yielded";
}

// Active cursors can stay still across many frames. Reject hidden or yielded cursors and
// allow for client/host clock skew when only timestamps are available.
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

// Prefer the cursor captured with the frame, including legacy frame.cursor. Check window ids
// before using a live cursor so it cannot jump between cards with different window ids.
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

/** Record first observation after commit so render stays pure. */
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
          const subscribeConn =
            typeof client.subscribeConnection === "function" ? client.subscribeConnection : client.subscribe;
          created.offConn = subscribeConn(() => {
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

/** Clear stale control banners on tab switches and not_in_control replies. */
export function clearLiveViewControl(
  client: HostClient | null,
  target: LiveViewControlTarget | null,
): void {
  if (!client || !target) return;
  const bucket = liveViewBuckets.get(client);
  if (!bucket) return;
  let removed = false;
  if (target.tabId) {
    removed = bucket.states.delete(liveViewControlKey(target.threadId, target.surface, target.tabId)) || removed;
  } else {
    const prefix = `${target.threadId}\0${target.surface}\0`;
    for (const entryKey of [...bucket.states.keys()]) {
      if (entryKey.startsWith(prefix)) {
        bucket.states.delete(entryKey);
        removed = true;
      }
    }
  }
  removed = bucket.states.delete(liveViewControlKey(target.threadId, target.surface)) || removed;
  if (removed) notifyLiveViewBucket(bucket);
}

/** Track host control for one thread, surface and tab until WebSocket disconnect. */
export function useLiveViewControl(
  client: HostClient | null,
  target: LiveViewControlTarget | null,
): LiveViewControlState | null {
  const key = target ? liveViewControlKey(target.threadId, target.surface, target.tabId) : null;
  const subscribe = client && key ? getLiveViewBucket(client).subscribe : noopSubscribe;
  return useSyncExternalStore(
    subscribe,
    () => {
      if (!client || !key || !target) return null;
      const bucket = liveViewBuckets.get(client);
      if (!bucket) return null;
      const exact = bucket.states.get(key);
      if (exact) return exact;
      if (target.tabId) {
        return bucket.states.get(liveViewControlKey(target.threadId, target.surface)) ?? null;
      }
      // When target.tabId is omitted (e.g. "active tab"), match the highest-generation control
      // state for (threadId, surface) so host-returned tabIds remain visible to the caller.
      const prefix = `${target.threadId}\0${target.surface}\0`;
      let best: LiveViewControlState | null = null;
      for (const [entryKey, entry] of bucket.states) {
        if (entryKey.startsWith(prefix) && (best === null || entry.generation >= best.generation)) {
          best = entry;
        }
      }
      return best;
    },
    () => null,
  );
}

export interface LiveDevicePreviewTarget {
  readonly deviceId: string;
  readonly hostId?: string | undefined;
  readonly platform?: "ios" | "android" | undefined;
  readonly physical?: boolean | undefined;
}

export interface LiveDeviceFrame {
  readonly src: string;
  readonly capturedAt: number;
}

const DEVICE_PREVIEW_INTERVAL_MS = 1_500;
const DEVICE_PREVIEW_MAX_FAILURES = 3;
export const DEVICE_PREVIEW_FETCH_TIMEOUT_MS = 10_000;
const EMPTY_LIVE_DEVICE_FRAME: LiveDeviceFrame | null = null;

interface DeviceFrameBucket {
  readonly key: string;
  readonly target: LiveDevicePreviewTarget;
  readonly listeners: Set<() => void>;
  frame: LiveDeviceFrame | null;
  timer: ReturnType<typeof setTimeout> | null;
  abort: AbortController | null;
  running: boolean;
  consecutiveFailures: number;
  generation: number;
}

const deviceFrameBuckets = new Map<string, DeviceFrameBucket>();

function revokeObjectUrl(url: string | null | undefined): void {
  if (url && url.startsWith("blob:") && typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
    URL.revokeObjectURL(url);
  }
}

function deviceFrameKey(target: LiveDevicePreviewTarget): string {
  return `${target.hostId ?? "local"}\0${target.platform ?? "ios"}\0${target.physical ? "1" : "0"}\0${target.deviceId}`;
}

export function buildDevicePreviewScreenshotRequest(
  httpBase: string,
  target: LiveDevicePreviewTarget,
): { readonly url: string; readonly method: "GET" | "POST" } {
  const base = httpBase.replace(/\/+$/u, "");
  if (target.physical && (target.platform ?? "ios") === "ios") {
    return {
      url: `${base}/api/device/physical-ios/${encodeURIComponent(target.deviceId)}/screenshot`,
      method: "GET",
    };
  }
  const vendor = (target.platform ?? "ios") === "ios" ? "serve-sim" : "serve-emu";
  return {
    url: `${base}/api/device-hub/vendor/${vendor}/api/screenshot?device=${encodeURIComponent(target.deviceId)}`,
    method: "POST",
  };
}

function notifyDeviceBucket(bucket: DeviceFrameBucket): void {
  for (const listener of bucket.listeners) listener();
}

function stopDeviceBucket(bucket: DeviceFrameBucket): void {
  bucket.generation += 1;
  bucket.running = false;
  if (bucket.timer !== null) {
    clearTimeout(bucket.timer);
    bucket.timer = null;
  }
  if (bucket.abort !== null) {
    bucket.abort.abort();
    bucket.abort = null;
  }
  if (bucket.frame !== null) {
    revokeObjectUrl(bucket.frame.src);
    bucket.frame = null;
  }
  bucket.consecutiveFailures = 0;
}

function scheduleDevicePoll(bucket: DeviceFrameBucket, gen: number): void {
  if (!bucket.running || bucket.generation !== gen || bucket.listeners.size === 0) return;
  bucket.timer = setTimeout(() => {
    bucket.timer = null;
    void pollDeviceOnce(bucket, gen);
  }, DEVICE_PREVIEW_INTERVAL_MS);
}

async function pollDeviceOnce(bucket: DeviceFrameBucket, gen: number): Promise<void> {
  if (!bucket.running || bucket.generation !== gen || bucket.listeners.size === 0) return;
  const httpBase = hostHttpBase();
  if (!httpBase || typeof fetch !== "function") {
    scheduleDevicePoll(bucket, gen);
    return;
  }
  const token = hostAuthToken();
  const req = buildDevicePreviewScreenshotRequest(httpBase, bucket.target);
  const outerAbort = typeof AbortController === "function" ? new AbortController() : null;
  bucket.abort = outerAbort;
  const requestAbort = typeof AbortController === "function" ? new AbortController() : null;
  let timeoutTimer: ReturnType<typeof setTimeout> | null = null;
  const clearTimeoutTimer = () => {
    if (timeoutTimer !== null) {
      clearTimeout(timeoutTimer);
      timeoutTimer = null;
    }
  };
  const onOuterAbort = () => {
    clearTimeoutTimer();
    requestAbort?.abort(outerAbort?.signal.reason);
  };
  if (outerAbort && requestAbort) {
    if (outerAbort.signal.aborted) {
      requestAbort.abort(outerAbort.signal.reason);
    } else {
      outerAbort.signal.addEventListener("abort", onOuterAbort, { once: true });
    }
  }
  if (requestAbort && !requestAbort.signal.aborted) {
    timeoutTimer = setTimeout(() => {
      timeoutTimer = null;
      requestAbort.abort(new Error("Device preview screenshot request timed out"));
    }, DEVICE_PREVIEW_FETCH_TIMEOUT_MS);
  }
  try {
    const response = await fetch(req.url, {
      method: req.method,
      ...(token ? { headers: { Authorization: `Bearer ${token}` } } : {}),
      ...(requestAbort ? { signal: requestAbort.signal } : {}),
    });
    if (!bucket.running || bucket.generation !== gen) return;
    if (!response.ok) {
      bucket.consecutiveFailures += 1;
      if (bucket.consecutiveFailures >= DEVICE_PREVIEW_MAX_FAILURES && bucket.frame !== null) {
        const oldUrl = bucket.frame.src;
        bucket.frame = null;
        flushSync(() => notifyDeviceBucket(bucket));
        revokeObjectUrl(oldUrl);
      }
      scheduleDevicePoll(bucket, gen);
      return;
    }
    const contentType = response.headers.get("content-type") ?? "image/png";
    const bytes = await response.arrayBuffer();
    if (!bucket.running || bucket.generation !== gen) return;
    if (bytes.byteLength === 0) {
      throw new Error("Device preview screenshot response was empty");
    }
    const blob = new Blob([bytes], { type: contentType.startsWith("image/") ? contentType : "image/png" });
    const nextUrl = typeof URL !== "undefined" && typeof URL.createObjectURL === "function"
      ? URL.createObjectURL(blob)
      : null;
    if (!nextUrl) {
      scheduleDevicePoll(bucket, gen);
      return;
    }
    const prevUrl = bucket.frame?.src;
    bucket.consecutiveFailures = 0;
    bucket.frame = { src: nextUrl, capturedAt: Date.now() };
    // Commit the new image before invalidating the URL still used by the old DOM.
    flushSync(() => notifyDeviceBucket(bucket));
    revokeObjectUrl(prevUrl);
  } catch {
    if (!bucket.running || bucket.generation !== gen) return;
    bucket.consecutiveFailures += 1;
    if (bucket.consecutiveFailures >= DEVICE_PREVIEW_MAX_FAILURES && bucket.frame !== null) {
      const oldUrl = bucket.frame.src;
      bucket.frame = null;
      flushSync(() => notifyDeviceBucket(bucket));
      revokeObjectUrl(oldUrl);
    }
  } finally {
    clearTimeoutTimer();
    outerAbort?.signal.removeEventListener("abort", onOuterAbort);
    if (bucket.abort === outerAbort) bucket.abort = null;
  }
  scheduleDevicePoll(bucket, gen);
}

function subscribeDeviceFrame(
  key: string,
  target: LiveDevicePreviewTarget,
  listener: () => void,
): () => void {
  let bucket = deviceFrameBuckets.get(key);
  if (!bucket) {
    bucket = {
      key,
      target,
      listeners: new Set(),
      frame: null,
      timer: null,
      abort: null,
      running: false,
      consecutiveFailures: 0,
      generation: 0,
    };
    deviceFrameBuckets.set(key, bucket);
  }
  bucket.listeners.add(listener);
  if (!bucket.running) {
    bucket.running = true;
    const gen = ++bucket.generation;
    void pollDeviceOnce(bucket, gen);
  }
  return () => {
    bucket.listeners.delete(listener);
    if (bucket.listeners.size === 0) {
      stopDeviceBucket(bucket);
      if (deviceFrameBuckets.get(key) === bucket) {
        deviceFrameBuckets.delete(key);
      }
    }
  };
}

function createDeviceFrameSubscriber(
  key: string,
  target: LiveDevicePreviewTarget,
): (listener: () => void) => () => void {
  const snapshotTarget: LiveDevicePreviewTarget = {
    deviceId: target.deviceId,
    hostId: target.hostId,
    platform: target.platform,
    physical: target.physical,
  };
  return (listener) => subscribeDeviceFrame(key, snapshotTarget, listener);
}

// Keep snapshot reads pure until commit. Hiding or unmounting the card aborts capture and revokes blob URLs.
export function useLiveDeviceFrame(
  target: LiveDevicePreviewTarget | null,
  watching: boolean,
): LiveDeviceFrame | null {
  const activeTarget =
    watching &&
    target &&
    target.deviceId.length > 0 &&
    (target.hostId === undefined || target.hostId === "local")
      ? target
      : null;
  const key = activeTarget ? deviceFrameKey(activeTarget) : null;
  const [subState, setSubState] = useState<{
    readonly key: string | null;
    readonly subscribe: (listener: () => void) => () => void;
  }>(() => ({
    key,
    subscribe: activeTarget && key !== null ? createDeviceFrameSubscriber(key, activeTarget) : noopSubscribe,
  }));
  let subscribe = subState.subscribe;
  if (subState.key !== key) {
    subscribe = activeTarget && key !== null ? createDeviceFrameSubscriber(key, activeTarget) : noopSubscribe;
    setSubState({ key, subscribe });
  }
  return useSyncExternalStore(
    subscribe,
    () => (key !== null ? (deviceFrameBuckets.get(key)?.frame ?? EMPTY_LIVE_DEVICE_FRAME) : EMPTY_LIVE_DEVICE_FRAME),
    () => EMPTY_LIVE_DEVICE_FRAME,
  );
}

export function resetLiveDeviceFramesForTests(): void {
  for (const bucket of deviceFrameBuckets.values()) {
    stopDeviceBucket(bucket);
  }
  deviceFrameBuckets.clear();
}

export function getLiveDeviceFrameBucketCountForTests(): number {
  return deviceFrameBuckets.size;
}
