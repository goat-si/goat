// GOAT 2 seam: wires GOAT 1's lifted timelineViewport follow-state machine
// (`initialTimelineFollow`, `transitionTimelineFollow`, `navigationReleasesFollow`)
// into V1ThreadTimeline so user scroll-up gestures immediately release live follow
// during streaming without fighting LegendList's `maintainScrollAtEnd`.
import { useLayoutEffect, useRef, useState, type RefObject } from "react";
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

export interface UseTimelineFollowInput {
  readonly threadKey: string;
  readonly listRef: RefObject<LegendListRef | null>;
  /** Pending/optimistic user messages sent from the composer (outbox / starting). */
  readonly pending?: ReadonlyArray<{ readonly id: string }> | undefined;
}

export interface UseTimelineFollowResult {
  readonly liveFollowEnabled: boolean;
  readonly isAtEnd: boolean;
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

  const [sendScrollNonce, setSendScrollNonce] = useState(0);

  let follow = followState.threadKey === threadKey ? followState.follow : initialFollowFor(threadKey);
  let isAtEnd = isAtEndState.threadKey === threadKey ? isAtEndState.isAtEnd : initialAtEndFor(threadKey);

  if (followState.threadKey !== threadKey) {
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

  // oxlint-disable-next-line goat/react-effect-budget -- scroll LegendList to end after a newly sent user message commits
  useLayoutEffect(() => {
    if (sendScrollNonce === 0) return;
    viewportRef.current?.navigate({ releasesFollow: false });
    listRef.current?.scrollToEnd({ animated: !prefersReducedMotion() });
  }, [listRef, sendScrollNonce]);

  const applyFollowEvent = useStableCallback((event: TimelineFollowEvent) => {
    setFollowState((current) => {
      const base = current.threadKey === threadKey ? current.follow : initialFollowFor(threadKey);
      const next = transitionTimelineFollow(base, event);
      if (current.threadKey === threadKey && next === current.follow) return current;
      return { threadKey, follow: next };
    });
  });

  const handleViewportNavigation = useStableCallback(
    (viewport: TimelineViewport, navigation: TimelineNavigation) => {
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
      const wasFollowing = follow.mode === "following";
      const alreadyAwayFromEnd = awayFromEnd();
      setFollowState((current) => {
        const base = current.threadKey === threadKey ? current.follow : initialFollowFor(threadKey);
        let next = transitionTimelineFollow(base, { type: "navigated" });
        // If LegendList's onScroll already reported leaving the end band before
        // viewport's scroll listener fired, record atEnd=false immediately so
        // scrolling straight back down to the bottom cleanly re-arms follow.
        if (alreadyAwayFromEnd) {
          next = transitionTimelineFollow(next, { type: "leftEnd" });
        }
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
      if (viewportRef.current === viewport) viewportRef.current = null;
    };
  });

  const handleIsAtEndChange = useStableCallback((nextIsAtEnd: boolean) => {
    setIsAtEndState((current) =>
      current.threadKey === threadKey && current.isAtEnd === nextIsAtEnd
        ? current
        : { threadKey, isAtEnd: nextIsAtEnd },
    );
    applyFollowEvent({ type: nextIsAtEnd ? "reachedEnd" : "leftEnd" });
  });

  const handleToolOutputCollapsedAtEnd = useStableCallback(() => {
    handleIsAtEndChange(true);
  });

  const scrollToEnd = useStableCallback(() => {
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
    attachTimelineViewport,
    handleIsAtEndChange,
    handleToolOutputCollapsedAtEnd,
    scrollToEnd,
  };
}
