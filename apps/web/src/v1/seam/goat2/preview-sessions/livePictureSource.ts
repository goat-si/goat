// Adapted from GOAT 1 apps/web/src/components/preview/sessions/PreviewSessionThumbnail.tsx:28-36,225-245
// and apps/web/src/state/previewSessions.ts:25-46 @916b5ccc1b2.
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import {
  PREVIEW_FRAME_MAX_WIDTH,
  PREVIEW_FRAME_MIN_INTERVAL_MS,
  type MachineRef,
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
  readonly machine?: MachineRef | null | undefined;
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
  const machine = target?.machine ?? null;
  const machineNodeId = machine?.nodeId ?? "";
  const machineRef = useRef(machine);
  machineRef.current = machine;
  const surface = target?.surface;
  const tabId = target?.tabId;
  const bundleId = target?.bundleId;
  const label = target?.target;
  const maxWidth = options.maxWidth ?? PREVIEW_FRAME_MAX_WIDTH;
  const frameIntervalMs = options.frameIntervalMs ?? PREVIEW_FRAME_MIN_INTERVAL_MS;
  const key = target
    ? `${cardId ?? ""}\0${target.threadId}\0${machineNodeId}\0${surface ?? ""}\0${tabId ?? ""}\0${bundleId ?? ""}\0${label ?? ""}\0${maxWidth}\0${frameIntervalMs}`
    : null;
  const subKey = watching && client && threadId && typeof client.subscribePreviewFrames === "function" ? key : null;

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to external host preview_frame WebSocket stream while visible
  useEffect(() => {
    if (!subKey || !client || !threadId || typeof client.subscribePreviewFrames !== "function") return;
    let active = true;
    const currentMachine = machineRef.current;
    const unsubscribe = client.subscribePreviewFrames(
      {
        threadId,
        ...(currentMachine ? { machine: currentMachine } : {}),
        ...(surface ? { surface } : {}),
        ...(tabId ? { tabId } : {}),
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
  }, [client, subKey, cardId, threadId, machineNodeId, surface, tabId, bundleId, label, maxWidth, frameIntervalMs]);

  return subKey !== null && state.subKey === subKey && state.client === client ? state.event : null;
}
