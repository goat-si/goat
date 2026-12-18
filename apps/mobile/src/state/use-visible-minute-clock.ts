import { minuteTick } from "@goat2/client/clock";
import { startTransition, useEffect, useState } from "react";

import * as MobileClock from "../lib/clock";
import { usePaneVisible } from "../lib/paneVisibility";
import { foregroundResumeCoordinator } from "./foreground-resume-coordinator";

function readMinuteTickToEpochMs(): ((minute: string) => number) | undefined {
  try {
    return typeof MobileClock.minuteTickToEpochMs === "function"
      ? MobileClock.minuteTickToEpochMs
      : undefined;
  } catch {
    return undefined;
  }
}

function readFallbackUseNowMinuteMs(): ((visible: boolean) => number) | undefined {
  try {
    return typeof MobileClock.useNowMinuteMs === "function"
      ? MobileClock.useNowMinuteMs
      : undefined;
  } catch {
    return undefined;
  }
}

const MINUTE_TICK_TO_EPOCH_MS = readMinuteTickToEpochMs();
const FALLBACK_USE_NOW_MINUTE_MS = readFallbackUseNowMinuteMs();
const DEFAULT_MINUTE_TICK_TO_EPOCH_MS = (minute: string) => Date.parse(`${minute}:00.000Z`);

/**
 * Subscribes to the shared minute clock ONLY while `visible` is true, its pane is shown and the app
 * is not background-paused. Never calls `useAppActive()` directly, so hidden screens perform 0 re-renders
 * across background/resume and visible screens trigger 0 Frame-0 renders on same-minute resumes,
 * catching up cross-minute ticks during `afterPaint` inside `startTransition`.
 */
function useVisibleMinuteTick(requestedVisible: boolean): string {
  const visible = usePaneVisible() && requestedVisible;
  const [tick, setTick] = useState(() => minuteTick.getSnapshot());

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to the shared minute clock only while visible and foregrounded, catching up on afterPaint inside startTransition
  useEffect(() => {
    if (!visible) return;
    let stopTick: (() => void) | null = null;
    const syncTick = (asTransition: boolean) => {
      const next = minuteTick.getSnapshot();
      if (asTransition) {
        startTransition(() => {
          setTick((prev) => (prev === next ? prev : next));
        });
      } else {
        setTick((prev) => (prev === next ? prev : next));
      }
    };
    const attach = () => {
      if (stopTick === null) {
        stopTick = minuteTick.subscribe(() => syncTick(false));
      }
    };
    const detach = () => {
      stopTick?.();
      stopTick = null;
    };
    if (!foregroundResumeCoordinator.isBackgroundRenderPaused()) {
      syncTick(false);
      attach();
    }
    const stopBg = foregroundResumeCoordinator.subscribeBackground(detach);
    const stopResume = foregroundResumeCoordinator.subscribeResume("afterPaint", () => {
      attach();
      syncTick(true);
    });
    return () => {
      detach();
      stopBg();
      stopResume();
    };
  }, [visible]);

  return tick;
}

function makeVisibleNowMinuteMsHook(
  toEpochMs: (minute: string) => number,
): (visible: boolean) => number {
  return function useVisibleNowMinuteMsDirect(visible: boolean): number {
    return toEpochMs(useVisibleMinuteTick(visible));
  };
}

export const useVisibleNowMinuteMs: (visible: boolean) => number =
  MINUTE_TICK_TO_EPOCH_MS !== undefined
    ? makeVisibleNowMinuteMsHook(MINUTE_TICK_TO_EPOCH_MS)
    : (FALLBACK_USE_NOW_MINUTE_MS ?? makeVisibleNowMinuteMsHook(DEFAULT_MINUTE_TICK_TO_EPOCH_MS));

export function useVisibleNowIsoMinute(visible: boolean): string {
  const tick = useVisibleMinuteTick(visible);
  return `${tick}:00.000Z`;
}

/**
 * Advances the effective thread-list clock past a sub-minute snooze wake timestamp when a duration
 * snooze expires mid-minute, preventing floored minute ticks from leaving `effectiveSnoozed` true
 * and spinning the wake timer every 50 ms until the next whole minute.
 */
export function resolveThreadListEffectiveNow(
  minuteIso: string,
  snoozeWakeFloorIso: string | null,
): string {
  return snoozeWakeFloorIso !== null && snoozeWakeFloorIso > minuteIso
    ? snoozeWakeFloorIso
    : minuteIso;
}
