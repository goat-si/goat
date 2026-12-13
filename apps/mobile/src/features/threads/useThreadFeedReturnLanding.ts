import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { AppState, Platform } from "react-native";
import { useFocusEffect } from "@react-navigation/native";

import type { ThreadFeedEntry } from "../../lib/threadActivity";
import {
  attachForegroundResumeAppState,
  foregroundResumeCoordinator,
} from "../../state/foreground-resume-coordinator";

/**
 * Once the thread reports it has caught up, how long a return still waits for rows the resync
 * delivers just after (a warm resume can stay live while its replay lands).
 */
export const THREAD_FEED_RETURN_SETTLE_MS = 1_500;

/**
 * What a person last saw at the end of the feed: a new last row, or a new or longer latest message
 * (also under a trailing activity row), changes it. Older history loaded above leaves it alone.
 */
export function threadFeedTailSignature(feed: ReadonlyArray<ThreadFeedEntry>): string {
  const last = feed.at(-1);
  if (last === undefined) return "";
  const latestMessage = feed.findLast((entry) => entry.type === "message");
  const message =
    latestMessage?.type === "message"
      ? `${latestMessage.id}:${latestMessage.message.text.length}`
      : "";
  return `${last.id}|${message}`;
}

type AwayReason = "app" | "screen";

interface ThreadFeedReturnTrackerOptions {
  readonly tail: () => string;
  readonly catchingUp: () => boolean;
  readonly jumping: () => boolean;
  /** Bring the newest message into view and follow the end again. */
  readonly landAtLatest: () => void;
}

/**
 * GOAT 1 / chat-app convention (owner 2026-12-05): a person who comes back to a thread (from
 * another app or another screen, or by opening it again) sees the newest message when something
 * new arrived while they were away, also when the resync brings it a moment after they return.
 * A person who had scrolled up to read and finds nothing new keeps their place.
 *
 * The feed alone cannot do this: LegendList follows the end only from within a tenth of a
 * viewport of it, and while a sent message is anchored at the top it waits until every row below
 * the anchor is measured, which rows appended past the draw distance by one resync batch never
 * are. So the screen stayed where the person left it with the new messages below.
 */
export function createThreadFeedReturnTracker(options: ThreadFeedReturnTrackerOptions) {
  const away = { app: false, screen: false };
  let leftAt: string | null = null;
  let pending: string | null = null;
  let settleTimer: ReturnType<typeof setTimeout> | null = null;

  const clearSettle = () => {
    if (settleTimer === null) return;
    clearTimeout(settleTimer);
    settleTimer = null;
  };
  const cancel = () => {
    pending = null;
    leftAt = null;
    clearSettle();
  };
  /** The return window ends a moment after the thread has caught up, with nothing new. */
  const settle = () => {
    clearSettle();
    if (pending === null || options.catchingUp()) return;
    settleTimer = setTimeout(() => {
      settleTimer = null;
      pending = null;
    }, THREAD_FEED_RETURN_SETTLE_MS);
  };
  const isAway = () => away.app || away.screen;
  const land = () => {
    cancel();
    options.landAtLatest();
  };
  const arm = (tail: string) => {
    if (options.jumping()) return;
    pending = tail;
    settle();
  };

  return {
    /** Opening the thread is a return: the cached rows show first and the resync follows. */
    open: () => arm(options.tail()),
    leave: (reason: AwayReason) => {
      const wasAway = isAway();
      away[reason] = true;
      if (wasAway) return;
      cancel();
      leftAt = options.tail();
    },
    return: (reason: AwayReason) => {
      away[reason] = false;
      if (isAway() || leftAt === null) return;
      const left = leftAt;
      leftAt = null;
      if (options.jumping()) return;
      if (options.tail() !== left) land();
      else arm(left);
    },
    tailChanged: () => {
      if (pending === null || isAway() || options.tail() === pending) return;
      land();
    },
    catchingUpChanged: settle,
    /** The person scrolled, sent or jumped: their own move wins over the return. */
    cancel,
    dispose: cancel,
  };
}

interface UseThreadFeedReturnLandingOptions {
  readonly tail: string;
  readonly catchingUp: boolean;
  readonly jumping: boolean;
  readonly landAtLatest: () => void;
}

export function useThreadFeedReturnLanding(options: UseThreadFeedReturnLandingOptions) {
  const latest = useRef(options);
  const trackerRef = useRef<ReturnType<typeof createThreadFeedReturnTracker> | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- The tracker reads the committed tail, sync state and landing action from its callbacks.
  useLayoutEffect(() => {
    latest.current = options;
  });
  const pendingLandingRef = useRef(false);
  // oxlint-disable-next-line goat/react-effect-budget -- Opening the thread arms the return window; unmount drops its timer.
  useEffect(() => {
    const tracker = createThreadFeedReturnTracker({
      tail: () => latest.current.tail,
      catchingUp: () => latest.current.catchingUp,
      jumping: () => latest.current.jumping,
      landAtLatest: () => {
        if (foregroundResumeCoordinator.isBackgroundRenderPaused()) {
          pendingLandingRef.current = true;
          return;
        }
        pendingLandingRef.current = false;
        latest.current.landAtLatest();
      },
    });
    trackerRef.current = tracker;
    tracker.open();
    attachForegroundResumeAppState(AppState, Platform.OS);
    const stopBackground = foregroundResumeCoordinator.subscribeBackground(() => {
      pendingLandingRef.current = false;
      tracker.leave("app");
    });
    const stopUrgent = foregroundResumeCoordinator.subscribeResume("urgent", () => {
      tracker.return("app");
    });
    const stopAfterPaint = foregroundResumeCoordinator.subscribeResume("afterPaint", () => {
      if (!pendingLandingRef.current) return;
      pendingLandingRef.current = false;
      latest.current.landAtLatest();
    });
    return () => {
      pendingLandingRef.current = false;
      stopBackground();
      stopUrgent();
      stopAfterPaint();
      tracker.dispose();
      trackerRef.current = null;
    };
  }, []);
  useFocusEffect(
    useCallback(() => {
      trackerRef.current?.return("screen");
      return () => trackerRef.current?.leave("screen");
    }, []),
  );
  // oxlint-disable-next-line goat/react-effect-budget -- Rows a resync appends after the return land the reader at the newest message.
  useEffect(() => {
    trackerRef.current?.tailChanged();
  }, [options.tail]);
  // oxlint-disable-next-line goat/react-effect-budget -- The return window closes a moment after the thread has caught up.
  useEffect(() => {
    trackerRef.current?.catchingUpChanged();
  }, [options.catchingUp]);
  /** The person scrolled, sent, loaded history or jumped: their own move wins over the return. */
  const cancel = useCallback(() => {
    pendingLandingRef.current = false;
    trackerRef.current?.cancel();
  }, []);
  return { cancel };
}
