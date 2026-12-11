// Wires timelineViewport's follow-state machine (`initialTimelineFollow`,
// `transitionTimelineFollow`, `navigationReleasesFollow`) into V1ThreadTimeline so user scroll-up
// gestures (including PageUp / PageDown) immediately release live follow during streaming without
// snapping back, and debounces ScrollToEndButton by 150ms to prevent jitter flashes.
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import type { LegendListRef } from "@legendapp/list/react";
import { useStableCallback } from "../hooks/useStableCallback.ts";
import { resolveTimelineIsAtEnd } from "../components/chat/MessagesTimeline.logic.ts";
import { readTimelinePosition } from "../components/chat/timelineScrollAnchoring.ts";
import {
  FOLLOWING,
  initialTimelineFollow,
  navigationReleasesFollow,
  transitionTimelineFollow,
  type TimelineFollow,
  type TimelineFollowEvent,
  type TimelineNavigation,
  type TimelineViewport,
} from "../components/chat/timelineViewport.ts";

export const SHOW_SCROLL_TO_END_DEBOUNCE_MS = 150;
export const KEY_UP_RELEASE_GUARD_MS = 250;
export const POST_SEND_GUARD_MS = 300;

export interface UseTimelineFollowInput {
  readonly threadKey: string;
  readonly listRef: RefObject<LegendListRef | null>;
  /** Pending/optimistic user messages sent from the composer (outbox / starting). */
  readonly pending?: ReadonlyArray<{ readonly id: string }> | undefined;
  /**
   * Find is open in this timeline. Find moves the list itself (jumps to
   * matches, older pages it reads), so reaching the end does not re-arm follow
   * while it is open; closing it resumes follow only when the reader is at the end.
   */
  readonly suspended?: boolean | undefined;
}

export interface UseTimelineFollowResult {
  readonly liveFollowEnabled: boolean;
  readonly isAtEnd: boolean;
  readonly showScrollToEnd: boolean;
  readonly attachTimelineViewport: (viewport: TimelineViewport) => () => void;
  readonly handleIsAtEndChange: (nextIsAtEnd: boolean) => void;
  readonly handleToolOutputCollapsedAtEnd: () => void;
  readonly scrollToEnd: () => void;
  readonly isPostSendGuarded: () => boolean;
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
  const { threadKey, listRef, pending, suspended = false } = input;
  const viewportRef = useRef<TimelineViewport | null>(null);
  const keyUpGuardUntilRef = useRef(0);
  const postSendGuardUntilRef = useRef(0);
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

  const threadSwitched = followState.threadKey !== threadKey;
  const pendingThreadSwitched = observedPending.threadKey !== threadKey;
  const hasNewPending = !pendingThreadSwitched && (pending?.some((entry) => !observedPending.pendingIds.has(entry.id)) ?? false);
  // The scroll guard deadlines are reset during render on purpose (before the layout effects that read them), in the
  // same order as before this hook compiled.
  useRenderPhase(() => {
    if (threadSwitched) {
      keyUpGuardUntilRef.current = 0;
      postSendGuardUntilRef.current = 0;
    }
    if (hasNewPending) {
      keyUpGuardUntilRef.current = 0;
      postSendGuardUntilRef.current = Date.now() + POST_SEND_GUARD_MS;
    }
  });

  if (threadSwitched) {
    setFollowState({ threadKey, follow });
  }
  if (isAtEndState.threadKey !== threadKey) {
    setIsAtEndState({ threadKey, isAtEnd });
  }

  if (pendingThreadSwitched) {
    setObservedPending({
      threadKey,
      pendingIds: new Set(pending?.map((entry) => entry.id) ?? []),
    });
  } else {
    if (!samePendingIds(observedPending.pendingIds, pending)) {
      setObservedPending({
        threadKey,
        pendingIds: new Set(pending?.map((entry) => entry.id) ?? []),
      });
    }

    if (hasNewPending) {
      if (follow.mode !== "following") {
        follow = FOLLOWING;
        setFollowState({ threadKey, follow: FOLLOWING });
      }
      if (!isAtEnd) {
        isAtEnd = true;
        setIsAtEndState({ threadKey, isAtEnd: true });
      }
      // RENDER-STABILITY-02: always trigger bottom-lock on user send (even when
      // already following at end or with anchorMessageId === null) so Bot Chat
      // cannot jump to scrollTop = 0 across pending -> committed row transitions.
      setSendScrollNonce((n) => n + 1);
    }
  }

  // Written at commit, before the layout effects and scroll handlers that read (and advance) it.
  const followRef = useLatestRef<TimelineFollow>(follow);
  const suspendedRef = useLatestRef(suspended);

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

  // Moves the scroll node itself to its end, for a send and for Scroll to end. LegendList's scrollToEnd opens a
  // scroll session that stays open while its computed end differs from the DOM's; when rows leave the list in that
  // window (the "Sending" row draining, a finished run folding its work) its onScroll clamp reads a content size that
  // is still being recomputed and scrolls to the top (owner P0 2026-12-08, sendBottomScroll.browser.test.tsx,
  // threadSwitchScroll.browser.test.tsx). Rows that measure taller on arrival are the end pin's to follow.
  const pinScrollNodeToEnd = (behavior: ScrollBehavior = "auto") => {
    const scrollNode = viewportRef.current?.scrollNode ?? listRef.current?.getScrollableNode();
    if (!scrollNode) return;
    viewportRef.current?.navigate({ releasesFollow: false });
    const top = scrollNode.scrollHeight - scrollNode.clientHeight;
    if (behavior === "smooth" && typeof scrollNode.scrollTo === "function") {
      scrollNode.scrollTo({ top, behavior });
    } else {
      scrollNode.scrollTop = top;
    }
  };
  // oxlint-disable-next-line goat/react-effect-budget -- pin the scroll node to its end with a 2-frame settle after a newly sent user message commits
  useLayoutEffect(() => {
    if (sendScrollNonce === 0) return;
    pinScrollNodeToEnd();
    if (typeof requestAnimationFrame !== "function") return;
    let frame1: number | null = null;
    let frame2: number | null = null;
    const settlePin = () => {
      if (followRef.current.mode !== "following") return;
      pinScrollNodeToEnd();
    };
    frame1 = requestAnimationFrame(() => {
      frame1 = null;
      settlePin();
      frame2 = requestAnimationFrame(() => {
        frame2 = null;
        settlePin();
      });
    });
    return () => {
      if (frame1 !== null) cancelAnimationFrame(frame1);
      if (frame2 !== null) cancelAnimationFrame(frame2);
    };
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
      postSendGuardUntilRef.current = 0;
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
    return () => {
      unsubscribe();
      clearDeferredEndCheck();
      if (viewportRef.current === viewport) viewportRef.current = null;
    };
  });

  const isPostSendGuarded = useStableCallback(
    () => Date.now() < postSendGuardUntilRef.current,
  );

  const handleIsAtEndChange = useStableCallback((nextIsAtEnd: boolean) => {
    // Ignore transient leftEnd glitches during the post-send settle window while
    // follow is still active (e.g. LegendList resetting scrollTop=0 on row swap).
    if (
      !nextIsAtEnd &&
      followRef.current.mode === "following" &&
      Date.now() < postSendGuardUntilRef.current
    ) {
      return;
    }
    // Defer transient reachedEnd signals right after an upward scroll key (PageUp/ArrowUp/Home)
    // so streaming layout/resize jitter never snaps back, then re-verify once the guard expires.
    const remainingGuardMs = keyUpGuardUntilRef.current - Date.now();
    if (nextIsAtEnd && followRef.current.mode === "released" && remainingGuardMs > 0) {
      clearDeferredEndCheck();
      deferredEndCheckTimerRef.current = setTimeout(() => {
        deferredEndCheckTimerRef.current = null;
        const scrollNode = viewportRef.current?.scrollNode;
        if (!scrollNode || followRef.current.mode !== "released" || suspendedRef.current) return;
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
    if (nextIsAtEnd && suspendedRef.current) return;
    applyFollowEvent({ type: nextIsAtEnd ? "reachedEnd" : "leftEnd" });
  });

  // Closing find: follow the live end again only from the end itself. Find
  // closing because another thread opened leaves that thread's opening follow alone.
  const committedSuspendedRef = useRef({ threadKey, suspended });
  // oxlint-disable-next-line goat/react-effect-budget -- reads the scroll node at the commit that closes find, before paint
  useLayoutEffect(() => {
    const previous = committedSuspendedRef.current;
    committedSuspendedRef.current = { threadKey, suspended };
    if (!previous.suspended || suspended || previous.threadKey !== threadKey) return;
    const scrollNode = viewportRef.current?.scrollNode;
    if (!scrollNode) return;
    const atEnd = resolveTimelineIsAtEnd({
      contentLength: scrollNode.scrollHeight,
      scroll: scrollNode.scrollTop,
      scrollLength: scrollNode.clientHeight,
    });
    if (atEnd) applyFollowEvent({ type: "followEnd" });
    else {
      applyFollowEvent({ type: "navigated" });
      applyFollowEvent({ type: "leftEnd" });
    }
  }, [applyFollowEvent, suspended, threadKey]);

  const handleToolOutputCollapsedAtEnd = useStableCallback(() => {
    keyUpGuardUntilRef.current = 0;
    clearDeferredEndCheck();
    handleIsAtEndChange(true);
  });

  const scrollToEnd = useStableCallback(() => {
    keyUpGuardUntilRef.current = 0;
    clearDeferredEndCheck();
    applyFollowEvent({ type: "followEnd" });
    setIsAtEndState((current) =>
      current.threadKey === threadKey && current.isAtEnd ? current : { threadKey, isAtEnd: true },
    );
    pinScrollNodeToEnd(prefersReducedMotion() ? "auto" : "smooth");
  });

  return {
    liveFollowEnabled: follow.mode === "following" && !suspended,
    isAtEnd,
    showScrollToEnd,
    attachTimelineViewport,
    handleIsAtEndChange,
    handleToolOutputCollapsedAtEnd,
    scrollToEnd,
    isPostSendGuarded,
  };
}
