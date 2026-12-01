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

const WINDOW_UP_KEYS = new Set(["PageUp", "Home", "ArrowUp"]);
const WINDOW_DOWN_KEYS = new Set(["PageDown", "End", "ArrowDown"]);

export interface UseTimelineFollowInput {
  readonly threadKey: string;
  readonly listRef: RefObject<LegendListRef | null>;
  /** Pending/optimistic user messages sent from the composer (outbox / starting). */
  readonly pending?: ReadonlyArray<{ readonly id: string }> | undefined;
}

export interface UseTimelineFollowResult {
  readonly liveFollowEnabled: boolean;
  readonly isAtEnd: boolean;
  readonly showScrollToEnd: boolean;
  readonly attachTimelineViewport: (viewport: TimelineViewport) => () => void;
  readonly handleIsAtEndChange: (nextIsAtEnd: boolean) => void;
  readonly handleToolOutputCollapsedAtEnd: () => void;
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
  const keyUpGuardUntilRef = useRef(0);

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

  const handleViewportNavigation = useStableCallback(
    (viewport: TimelineViewport, navigation: TimelineNavigation) => {
      if (
        (navigation.source === "key" || navigation.source === "wheel") &&
        navigation.direction === "down"
      ) {
        keyUpGuardUntilRef.current = 0;
      }
      const { scrollNode } = viewport;
      const awayFromEnd = () =>
        resolveTimelineIsAtEnd({
          contentLength: scrollNode.scrollHeight,
          scroll: scrollNode.scrollTop,
          scrollLength: scrollNode.clientHeight,
        }) === false;
      const releases = navigationReleasesFollow(navigation, {
        contentScrollsUp: () => scrollNode.scrollTop > 0,
        awayFromEnd,
      });
      if (!releases) return;
      const wasFollowing = followRef.current.mode === "following";
      const alreadyAwayFromEnd = awayFromEnd();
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
    const unsubscribe = viewport.subscribe((navigation) => {
      handleViewportNavigation(viewport, navigation);
    });
    // Fallback for PageUp/PageDown dispatched directly on window (non-Node target) while no editable element is focused.
    const handleWindowKeyDown = (event: KeyboardEvent) => {
      if (event.target instanceof Node || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) {
        return;
      }
      const direction = WINDOW_UP_KEYS.has(event.key)
        ? "up"
        : WINDOW_DOWN_KEYS.has(event.key)
          ? "down"
          : null;
      if (direction === null) return;
      const active = typeof document !== "undefined" ? document.activeElement : null;
      if (
        active instanceof HTMLElement &&
        (active.tagName === "INPUT" ||
          active.tagName === "TEXTAREA" ||
          active.tagName === "SELECT" ||
          active.isContentEditable)
      ) {
        return;
      }
      handleViewportNavigation(viewport, { source: "key", key: event.key, direction });
    };
    if (typeof window !== "undefined") {
      window.addEventListener("keydown", handleWindowKeyDown);
    }
    return () => {
      unsubscribe();
      if (typeof window !== "undefined") {
        window.removeEventListener("keydown", handleWindowKeyDown);
      }
      if (viewportRef.current === viewport) viewportRef.current = null;
    };
  });

  const handleIsAtEndChange = useStableCallback((nextIsAtEnd: boolean) => {
    // Ignore transient reachedEnd signals right after an upward scroll key (PageUp/ArrowUp/Home)
    // so streaming layout/resize jitter never snaps the viewport back to live follow.
    if (
      nextIsAtEnd &&
      followRef.current.mode === "released" &&
      Date.now() < keyUpGuardUntilRef.current
    ) {
      return;
    }
    setIsAtEndState((current) =>
      current.threadKey === threadKey && current.isAtEnd === nextIsAtEnd
        ? current
        : { threadKey, isAtEnd: nextIsAtEnd },
    );
    applyFollowEvent({ type: nextIsAtEnd ? "reachedEnd" : "leftEnd" });
  });

  const handleToolOutputCollapsedAtEnd = useStableCallback(() => {
    keyUpGuardUntilRef.current = 0;
    handleIsAtEndChange(true);
  });

  const scrollToEnd = useStableCallback(() => {
    keyUpGuardUntilRef.current = 0;
    viewportRef.current?.navigate({ releasesFollow: false });
    applyFollowEvent({ type: "followEnd" });
    setIsAtEndState((current) =>
      current.threadKey === threadKey && current.isAtEnd ? current : { threadKey, isAtEnd: true },
    );
    listRef.current?.scrollToEnd({ animated: !prefersReducedMotion() });
  });

  return {
    liveFollowEnabled: follow.mode === "following",
    isAtEnd,
    showScrollToEnd,
    attachTimelineViewport,
    handleIsAtEndChange,
    handleToolOutputCollapsedAtEnd,
    scrollToEnd,
  };
}
