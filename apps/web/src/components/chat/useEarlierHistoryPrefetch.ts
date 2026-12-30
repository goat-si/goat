import type { LegendListRef } from "@legendapp/list/react";
import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { useStableCallback } from "~/hooks/useStableCallback";
import { observeResize } from "~/lib/observeResize";
import type { MessagesTimelineHistoryControls } from "./MessagesTimeline";
import {
  attachEarlierHistoryPrefetch,
  captureTimelineAnchor,
  timelineAnchorDrift,
  type EarlierHistoryGate,
  type TimelineAnchor,
} from "./timelineEarlierHistory";
import type { TimelineViewport } from "./timelineViewport";

export interface TimelineHistoryChrome extends MessagesTimelineHistoryControls {
  /** The list can scroll, so an upward scroll asks; otherwise the Load earlier button shows. */
  readonly scrollable: boolean;
  /** Keep the header height stable through loading and after the final page to avoid shifting the reader's row. */
  readonly keepSlot: boolean;
}

interface PendingPrepend {
  readonly oldestEntryId: string | null;
  anchor: TimelineAnchor | null;
  sawLoading: boolean;
}

// After a prepend, correct only the DOM drift left by LegendList's maintainVisibleContentPosition.
// Use the list's own offset and keep overflow-anchor disabled so the browser cannot correct it again.
export function useEarlierHistoryPrefetch(input: {
  readonly history: MessagesTimelineHistoryControls | undefined;
  readonly identity: string;
  /** The list opened and settled at its position; nothing else is scrolling it. */
  readonly ready: boolean;
  readonly isPostSendGuarded: (() => boolean) | undefined;
  readonly oldestEntryId: string | null;
  readonly listRef: RefObject<LegendListRef | null>;
}): {
  /** The top of the list: Load earlier and Retry capture the row being read first. */
  readonly history: TimelineHistoryChrome | undefined;
  readonly attach: (viewport: TimelineViewport) => () => void;
} {
  const { history, identity, ready, isPostSendGuarded, oldestEntryId, listRef } = input;
  const viewportRef = useRef<TimelineViewport | null>(null);
  const pendingRef = useRef<PendingPrepend | null>(null);
  const [scrollable, setScrollable] = useState(false);
  const [slotIdentity, setSlotIdentity] = useState<string | null>(null);
  if (history && (history.hasMoreHistory || history.error !== null) && slotIdentity !== identity) {
    setSlotIdentity(identity);
  }
  const gate = useStableCallback((): EarlierHistoryGate | null =>
    history
      ? {
          ready: ready && !(isPostSendGuarded?.() ?? false),
          hasMore: history.hasMoreHistory,
          loading: history.loading,
          failed: history.error !== null,
          oldestEntryId,
          progressKey: history.progressKey ?? null,
        }
      : null,
  );
  const isLoading = useStableCallback(() => history?.loading === true);
  const load = useStableCallback(() => {
    if (!history) return;
    const node = viewportRef.current?.scrollNode;
    const pending: PendingPrepend = {
      oldestEntryId,
      anchor: node ? captureTimelineAnchor(node) : null,
      sawLoading: false,
    };
    pendingRef.current = pending;
    history.onLoadEarlier();
    // A load refused before it started (the post-send settle) leaves no page to hold the row through; a later
    // prepend from elsewhere (a sent call's reveal, which scrolls to its own target) must not be corrected.
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        if (pendingRef.current === pending && !pending.sawLoading && !isLoading()) {
          pendingRef.current = null;
        }
      }),
    );
  });
  const followReadingRow = useStableCallback(() => {
    const pending = pendingRef.current;
    const node = viewportRef.current?.scrollNode;
    if (pending && node) pending.anchor = captureTimelineAnchor(node);
  });
  const attach = useStableCallback((viewport: TimelineViewport) => {
    viewportRef.current = viewport;
    const node = viewport.scrollNode;
    const measure = () => setScrollable(node.scrollHeight > node.clientHeight + 1);
    const content = node.firstElementChild;
    const stopResize = observeResize(content ? [node, content] : node, measure);
    const stopPrefetch = attachEarlierHistoryPrefetch(viewport, { gate, load, onScroll: followReadingRow });
    return () => {
      stopPrefetch();
      stopResize();
      if (viewportRef.current === viewport) viewportRef.current = null;
      pendingRef.current = null;
    };
  });
  const verifyFrameRef = useRef<number | null>(null);
  const cancelVerify = () => {
    if (verifyFrameRef.current !== null) cancelAnimationFrame(verifyFrameRef.current);
    verifyFrameRef.current = null;
  };
  // oxlint-disable-next-line goat/react-effect-budget -- the prepended rows' DOM offset is only known after they commit
  useLayoutEffect(() => {
    const pending = pendingRef.current;
    if (!pending) return;
    if (history?.loading) {
      pending.sawLoading = true;
      return;
    }
    if (pending.oldestEntryId === oldestEntryId) {
      // The page failed or brought nothing: there is no prepend to hold the row through.
      if (pending.sawLoading || history?.error) pendingRef.current = null;
      return;
    }
    pendingRef.current = null;
    const anchor = pending.anchor;
    if (!ready || !anchor) return;
    // LegendList adjusts scrollTop before its store moves the rows. Measuring now can report a full
    // page of false drift, so wait for the next animation frame before paint.
    cancelVerify();
    verifyFrameRef.current = requestAnimationFrame(() => {
      verifyFrameRef.current = null;
      const viewport = viewportRef.current;
      const list = listRef.current;
      if (!viewport || !list) return;
      const drift = timelineAnchorDrift(viewport.scrollNode, anchor);
      if (drift === null || Math.abs(drift) <= 1) return;
      const release = viewport.holdProgrammaticScroll();
      list.setVisibleContentAnchorOffset((offset) => offset + drift);
      requestAnimationFrame(release);
    });
  }, [history?.loading, history?.error, oldestEntryId, ready, listRef]);
  // oxlint-disable-next-line goat/react-effect-budget -- a pending anchor check never outlives the list
  useLayoutEffect(() => cancelVerify, []);
  return {
    history: history
      ? {
          ...history,
          onLoadEarlier: (throughEntryId?: string) => {
            if (throughEntryId === undefined) load();
            else history.onLoadEarlier(throughEntryId);
          },
          scrollable,
          keepSlot: slotIdentity === identity,
        }
      : undefined,
    attach,
  };
}
