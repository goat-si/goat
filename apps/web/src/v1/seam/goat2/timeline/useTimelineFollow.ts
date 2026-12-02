// Wires timelineViewport's follow-state machine (`initialTimelineFollow`,
// `transitionTimelineFollow`, `navigationReleasesFollow`) into V1ThreadTimeline so user scroll-up
// gestures (including PageUp / PageDown) immediately release live follow during streaming without
// snapping back, and debounces ScrollToEndButton by 150ms to prevent jitter flashes.
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { LegendListRef } from "@legendapp/list/react";
import { useStableCallback } from "../../../hooks/useStableCallback.ts";
import { resolveTimelineIsAtEnd } from "../../../components/chat/MessagesTimeline.logic.ts";
import { readTimelinePosition } from "../../../components/chat/timelineScrollAnchoring.ts";
import {
  FOLLOWING,
  initialTimelineFollow,
  navigationReleasesFollow,
  transitionTimelineFollow,
  type TimelineFollow,
  type TimelineFollowEvent,
  type TimelineNavigation,
  type TimelineViewport,
} from "../../../components/chat/timelineViewport.ts";

export const SHOW_SCROLL_TO_END_DEBOUNCE_MS = 150;
export const KEY_UP_RELEASE_GUARD_MS = 250;
/** Max upward layout-reflow scrollTop drift tolerated during simultaneous streaming height growth. */
const STREAMING_GROWTH_DRIFT_TOLERANCE_PX = 32;

export interface UseTimelineFollowInput {
  readonly threadKey: string;
  readonly listRef: RefObject<LegendListRef | null>;
  /** Pending/optimistic user messages sent from the composer (outbox / starting). */
  readonly pending?: ReadonlyArray<{ readonly id: string }> | undefined;
  /** True while the active turn is streaming or working (guards against tall streaming height jumps). */
  readonly isStreaming?: boolean | undefined;
}

export interface UseTimelineFollowResult {
  readonly liveFollowEnabled: boolean;
  readonly isAtEnd: boolean;
  readonly showScrollToEnd: boolean;
  readonly viewportRef: RefObject<TimelineViewport | null>;
  readonly attachTimelineViewport: (viewport: TimelineViewport) => () => void;
  readonly handleIsAtEndChange: (nextIsAtEnd: boolean) => void;
  readonly handleToolOutputCollapsedAtEnd: () => void;
  readonly releaseFollow: () => void;
  readonly scrollToEnd: () => void;
}

function initialFollowFor(threadKey: string): TimelineFollow {
  return initialTimelineFollow(readTimelinePosition(threadKey)?.atEnd !== false);
}

function initialAtEndFor(threadKey: string): boolean {
  return readTimelinePosition(threadKey)?.atEnd !== false;
}

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

function samePendingIds(
  previous: ReadonlySet<string>,
  pending: ReadonlyArray<{ readonly id: string }> | undefined,
): boolean {
  const length = pending?.length ?? 0;
  if (previous.size !== length) return false;
  if (!pending) return true;
  for (const entry of pending) {
    if (!previous.has(entry.id)) return false;
  }
  return true;
}

export function useTimelineFollow(input: UseTimelineFollowInput): UseTimelineFollowResult {
  const { threadKey, listRef, pending } = input;
  const viewportRef = useRef<TimelineViewport | null>(null);
  const lastScrollMetricsRef = useRef<{
    readonly scrollTop: number;
    readonly scrollHeight: number;
    readonly clientHeight: number;
  } | null>(null);
  const keyUpGuardUntilRef = useRef(0);
  const deferredEndCheckTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearDeferredEndCheck = () => {
    if (deferredEndCheckTimerRef.current !== null) {
      clearTimeout(deferredEndCheckTimerRef.current);
      deferredEndCheckTimerRef.current = null;
    }
  };

  const [followState, setFollowState] = useState<{
    readonly threadKey: string;
    readonly follow: TimelineFollow;
  }>(() => ({
    threadKey,
    follow: initialFollowFor(threadKey),
  }));

  const [isAtEndState, setIsAtEndState] = useState<{
    readonly threadKey: string;
    readonly isAtEnd: boolean;
  }>(() => ({
    threadKey,
    isAtEnd: initialAtEndFor(threadKey),
  }));

  const [observedPending, setObservedPending] = useState<{
    readonly threadKey: string;
    readonly pendingIds: ReadonlySet<string>;
  }>(() => ({
    threadKey,
    pendingIds: new Set(pending?.map((entry) => entry.id) ?? []),
  }));

  const [debouncedScrollToEnd, setDebouncedScrollToEnd] = useState<{
    readonly threadKey: string;
    readonly visible: boolean;
  }>(() => ({
    threadKey,
    visible: false,
  }));

  const [sendScrollNonce, setSendScrollNonce] = useState(0);

  let follow = followState.threadKey === threadKey ? followState.follow : initialFollowFor(threadKey);
  let isAtEnd = isAtEndState.threadKey === threadKey ? isAtEndState.isAtEnd : initialAtEndFor(threadKey);

  if (followState.threadKey !== threadKey) {
    keyUpGuardUntilRef.current = 0;
    lastScrollMetricsRef.current = null;
    setFollowState({ threadKey, follow });
  }
  if (isAtEndState.threadKey !== threadKey) {
    setIsAtEndState({ threadKey, isAtEnd });
  }

  if (observedPending.threadKey !== threadKey) {
    setObservedPending({
      threadKey,
      pendingIds: new Set(pending?.map((entry) => entry.id) ?? []),
    });
  } else {
    const hasNewPending = pending?.some((entry) => !observedPending.pendingIds.has(entry.id)) ?? false;
    if (!samePendingIds(observedPending.pendingIds, pending)) {
      setObservedPending({
        threadKey,
        pendingIds: new Set(pending?.map((entry) => entry.id) ?? []),
      });
    }

    if (hasNewPending) {
      keyUpGuardUntilRef.current = 0;
      const needsScroll = follow.mode !== "following" || !isAtEnd;
      if (follow.mode !== "following") {
        follow = FOLLOWING;
        setFollowState({ threadKey, follow: FOLLOWING });
      }
      if (!isAtEnd) {
        isAtEnd = true;
        setIsAtEndState({ threadKey, isAtEnd: true });
      }
      if (needsScroll) {
        setSendScrollNonce((n) => n + 1);
      }
    }
  }

  const followRef = useRef<TimelineFollow>(follow);
  followRef.current = follow;

  const shouldOfferScrollToEnd = follow.mode !== "following" && !isAtEnd;
  const showScrollToEnd =
    shouldOfferScrollToEnd &&
    debouncedScrollToEnd.threadKey === threadKey &&
    debouncedScrollToEnd.visible;

  // oxlint-disable-next-line goat/react-effect-budget -- debounce ScrollToEndButton by 150ms so brief streaming/layout jitter never flashes the pill
  useEffect(() => {
    if (!shouldOfferScrollToEnd) {
      setDebouncedScrollToEnd((current) =>
        current.threadKey === threadKey && !current.visible
          ? current
          : { threadKey, visible: false },
      );
      return;
    }
    const timer = setTimeout(() => {
      setDebouncedScrollToEnd({ threadKey, visible: true });
    }, SHOW_SCROLL_TO_END_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [shouldOfferScrollToEnd, threadKey]);

  // oxlint-disable-next-line goat/react-effect-budget -- scroll LegendList to end after a newly sent user message commits
  useLayoutEffect(() => {
    if (sendScrollNonce === 0) return;
    viewportRef.current?.navigate({ releasesFollow: false });
    listRef.current?.scrollToEnd({ animated: !prefersReducedMotion() });
  }, [listRef, sendScrollNonce]);

  const applyFollowEvent = useStableCallback((event: TimelineFollowEvent) => {
    const next = transitionTimelineFollow(followRef.current, event);
    followRef.current = next;
    setFollowState((current) => {
      if (current.threadKey === threadKey && next === current.follow) return current;
      return { threadKey, follow: next };
    });
  });

  const recordScrollMetrics = (scrollNode: HTMLElement | null | undefined, preserveGrowthBaseline = false) => {
    if (!scrollNode) return;
    const next = {
      scrollTop: scrollNode.scrollTop,
      scrollHeight: scrollNode.scrollHeight,
      clientHeight: scrollNode.clientHeight,
    };
    if (preserveGrowthBaseline && followRef.current.mode === "following") {
      const prev = lastScrollMetricsRef.current;
      const prevAtEnd =
        prev !== null &&
        resolveTimelineIsAtEnd({
          contentLength: prev.scrollHeight,
          scroll: prev.scrollTop,
          scrollLength: prev.clientHeight,
        }) !== false;
      const nextAtEnd =
        resolveTimelineIsAtEnd({
          contentLength: next.scrollHeight,
          scroll: next.scrollTop,
          scrollLength: next.clientHeight,
        }) !== false;
      if (prevAtEnd && !nextAtEnd && next.scrollHeight > prev.scrollHeight && next.scrollTop >= prev.scrollTop) {
        return;
      }
    }
    lastScrollMetricsRef.current = next;
  };

  const handleViewportNavigation = useStableCallback(
    (viewport: TimelineViewport, navigation: TimelineNavigation) => {
      if (
        (navigation.source === "key" || navigation.source === "wheel") &&
        navigation.direction === "down"
      ) {
        keyUpGuardUntilRef.current = 0;
      }
      const { scrollNode } = viewport;
      const prevMetrics = lastScrollMetricsRef.current;
      const currentMetrics = {
        scrollTop: scrollNode.scrollTop,
        scrollHeight: scrollNode.scrollHeight,
        clientHeight: scrollNode.clientHeight,
      };
      const heightGrowth = prevMetrics ? currentMetrics.scrollHeight - prevMetrics.scrollHeight : 0;
      const wasWithinEndBandBeforeGrowth =
        prevMetrics !== null &&
        resolveTimelineIsAtEnd({
          contentLength: prevMetrics.scrollHeight,
          scroll: prevMetrics.scrollTop,
          scrollLength: prevMetrics.clientHeight,
        }) !== false;
      const streamingGrowthShield =
        followRef.current.mode === "following" &&
        heightGrowth > 0 &&
        wasWithinEndBandBeforeGrowth;

      // During tall streaming growth (e.g. an 80px+ code block or markdown chunk arriving),
      // virtualizer reflow can cause a minor upward scrollTop drift without any user gesture.
      // Never break follow-pin for reflow drift while height is actively growing; still release
      // immediately for genuine upward scrolling (static height or scroll jump past tolerance).
      if (
        navigation.source === "scroll" &&
        streamingGrowthShield &&
        prevMetrics !== null &&
        prevMetrics.scrollTop - currentMetrics.scrollTop <=
          Math.min(heightGrowth, STREAMING_GROWTH_DRIFT_TOLERANCE_PX)
      ) {
        recordScrollMetrics(scrollNode, true);
        return;
      }

      const rawAwayFromEnd = () =>
        resolveTimelineIsAtEnd({
          contentLength: currentMetrics.scrollHeight,
          scroll: currentMetrics.scrollTop,
          scrollLength: currentMetrics.clientHeight,
        }) === false;

      // While pinned at the bottom and content just jumped taller before the follow-pin caught up,
      // non-upward interactions (downward key, non-scrollbar click) must not treat the un-caught-up
      // growth gap as having scrolled away from the end.
      const awayFromEnd = () => {
        if (
          streamingGrowthShield &&
          prevMetrics !== null &&
          currentMetrics.scrollTop >= prevMetrics.scrollTop &&
          ((navigation.source === "key" && navigation.direction === "down") ||
            (navigation.source === "pointer" && !navigation.onScrollbar))
        ) {
          return false;
        }
        return rawAwayFromEnd();
      };

      const releases = navigationReleasesFollow(navigation, {
        contentScrollsUp: () => currentMetrics.scrollTop > 0,
        awayFromEnd,
      });
      recordScrollMetrics(scrollNode, !releases);
      if (!releases) return;
      const wasFollowing = followRef.current.mode === "following";
      const alreadyAwayFromEnd = rawAwayFromEnd();
      if (navigation.source === "key" && navigation.direction === "up") {
        keyUpGuardUntilRef.current = Date.now() + KEY_UP_RELEASE_GUARD_MS;
      }
      let next = transitionTimelineFollow(followRef.current, { type: "navigated" });
      // If LegendList's onScroll already reported leaving the end band before
      // viewport's scroll listener fired, record atEnd=false immediately so
      // scrolling straight back down to the bottom cleanly re-arms follow.
      if (alreadyAwayFromEnd) {
        next = transitionTimelineFollow(next, { type: "leftEnd" });
      }
      followRef.current = next;
      setFollowState((current) => {
        if (current.threadKey === threadKey && next === current.follow) return current;
        return { threadKey, follow: next };
      });
      if (alreadyAwayFromEnd) {
        setIsAtEndState((current) =>
          current.threadKey === threadKey && !current.isAtEnd ? current : { threadKey, isAtEnd: false },
        );
      }
      if (wasFollowing) {
        viewport.followReleased();
      }
    },
  );

  const attachTimelineViewport = useStableCallback((viewport: TimelineViewport) => {
    viewportRef.current = viewport;
    recordScrollMetrics(viewport.scrollNode);
    const unsubscribe = viewport.subscribe((navigation) => {
      handleViewportNavigation(viewport, navigation);
    });
    return () => {
      unsubscribe();
      clearDeferredEndCheck();
      if (viewportRef.current === viewport) {
        viewportRef.current = null;
        lastScrollMetricsRef.current = null;
      }
    };
  });

  const handleIsAtEndChange = useStableCallback((nextIsAtEnd: boolean) => {
    recordScrollMetrics(viewportRef.current?.scrollNode, !nextIsAtEnd);
    // Defer transient reachedEnd signals right after an upward scroll key (PageUp/ArrowUp/Home)
    // so streaming layout/resize jitter never snaps back, then re-verify once the guard expires.
    const remainingGuardMs = keyUpGuardUntilRef.current - Date.now();
    if (nextIsAtEnd && followRef.current.mode === "released" && remainingGuardMs > 0) {
      clearDeferredEndCheck();
      deferredEndCheckTimerRef.current = setTimeout(() => {
        deferredEndCheckTimerRef.current = null;
        const scrollNode = viewportRef.current?.scrollNode;
        if (!scrollNode || followRef.current.mode !== "released") return;
        recordScrollMetrics(scrollNode);
        const stillAtEnd = resolveTimelineIsAtEnd({
          contentLength: scrollNode.scrollHeight,
          scroll: scrollNode.scrollTop,
          scrollLength: scrollNode.clientHeight,
        });
        if (stillAtEnd) {
          setIsAtEndState((current) =>
            current.threadKey === threadKey && current.isAtEnd
              ? current
              : { threadKey, isAtEnd: true },
          );
          applyFollowEvent({ type: "reachedEnd" });
        }
      }, remainingGuardMs + 1);
      return;
    }
    clearDeferredEndCheck();
    setIsAtEndState((current) =>
      current.threadKey === threadKey && current.isAtEnd === nextIsAtEnd
        ? current
        : { threadKey, isAtEnd: nextIsAtEnd },
    );
    applyFollowEvent({ type: nextIsAtEnd ? "reachedEnd" : "leftEnd" });
  });

  const handleToolOutputCollapsedAtEnd = useStableCallback(() => {
    keyUpGuardUntilRef.current = 0;
    clearDeferredEndCheck();
    handleIsAtEndChange(true);
  });

  const releaseFollow = useStableCallback(() => {
    if (followRef.current.mode !== "following") return;
    if (viewportRef.current) {
      viewportRef.current.navigate({ releasesFollow: true });
      return;
    }
    const next = transitionTimelineFollow(followRef.current, { type: "navigated" });
    followRef.current = next;
    setFollowState((current) =>
      current.threadKey === threadKey && next === current.follow ? current : { threadKey, follow: next },
    );
  });

  const scrollToEnd = useStableCallback(() => {
    keyUpGuardUntilRef.current = 0;
    clearDeferredEndCheck();
    viewportRef.current?.navigate({ releasesFollow: false });
    applyFollowEvent({ type: "followEnd" });
    setIsAtEndState((current) =>
      current.threadKey === threadKey && current.isAtEnd ? current : { threadKey, isAtEnd: true },
    );
    listRef.current?.scrollToEnd({ animated: !prefersReducedMotion() });
    recordScrollMetrics(viewportRef.current?.scrollNode);
  });

  return {
    liveFollowEnabled: follow.mode === "following",
    isAtEnd,
    showScrollToEnd,
    viewportRef,
    attachTimelineViewport,
    handleIsAtEndChange,
    handleToolOutputCollapsedAtEnd,
    releaseFollow,
    scrollToEnd,
  };
}
