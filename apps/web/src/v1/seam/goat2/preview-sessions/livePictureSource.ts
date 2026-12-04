// Adapted from GOAT 1 apps/web/src/components/preview/sessions/PreviewSessionThumbnail.tsx:28-36,225-245
// and apps/web/src/state/previewSessions.ts:25-46 @916b5ccc1b2.
import { useEffect, useState, useSyncExternalStore } from "react";
import {
  PREVIEW_FRAME_MAX_WIDTH,
  PREVIEW_FRAME_MIN_INTERVAL_MS,
  type PreviewFrameEvent,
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
  readonly bundleId?: string | undefined;
  readonly target?: string | undefined;
}

/**
 * Streams live desktop frames for one visible card over `HostClient.subscribePreviewFrames`,
 * at v1's cadence (480px max width, 500ms minimum interval). Unsubscribes immediately when
 * hidden, stopped, or unmounted so capture stops on the host, and resets the live event
 * whenever the subscription target or watching state changes.
 */
export function useLiveDesktopFrame(
  client: HostClient | null,
  target: LivePreviewTarget | null,
  watching: boolean,
): PreviewFrameEvent | null {
  const [state, setState] = useState<{
    readonly client: HostClient | null;
    readonly subKey: string | null;
    readonly event: PreviewFrameEvent | null;
  }>({
    client: null,
    subKey: null,
    event: null,
  });
  const cardId = target?.cardId;
  const threadId = target?.threadId ?? null;
  const bundleId = target?.bundleId;
  const label = target?.target;
  const key = target ? `${cardId ?? ""}\0${target.threadId}\0${bundleId ?? ""}\0${label ?? ""}` : null;
  const subKey = watching && client && threadId && typeof client.subscribePreviewFrames === "function" ? key : null;

  if (state.subKey !== subKey || state.client !== client) {
    setState({ client, subKey, event: null });
  }

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to external host preview_frame WebSocket stream while visible
  useEffect(() => {
    if (!subKey || !client || !threadId || typeof client.subscribePreviewFrames !== "function") return;
    let active = true;
    const unsubscribe = client.subscribePreviewFrames(
      {
        threadId,
        ...(bundleId ? { bundleId } : {}),
        ...(label ? { target: label } : {}),
        maxWidth: PREVIEW_FRAME_MAX_WIDTH,
        frameIntervalMs: PREVIEW_FRAME_MIN_INTERVAL_MS,
      },
      (event) => {
        if (!active) return;
        setState({ client, subKey, event });
      },
      () => {
        if (cardId) markPreviewCardDisconnected(cardId);
        if (!active) return;
        setState({ client, subKey, event: null });
      },
    );
    return () => {
      active = false;
      unsubscribe();
    };
  }, [client, subKey, cardId, threadId, bundleId, label]);

  return subKey !== null && state.subKey === subKey && state.client === client ? state.event : null;
}
