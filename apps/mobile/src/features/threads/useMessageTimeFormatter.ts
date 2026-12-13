import { requireNativeModule } from "expo";
import { startTransition, useEffect, useMemo, useState } from "react";
import { AppState, Platform } from "react-native";

import {
  attachForegroundResumeAppState,
  foregroundResumeCoordinator,
} from "../../state/foreground-resume-coordinator";
import { createMessageTimeFormatter } from "./messageTimestamp";

let cached24HourClock: boolean | undefined = undefined;
let clockInitialized = false;
const clockListeners = new Set<() => void>();
let stopClockResume: (() => void) | null = null;

function readSystem24HourClock(): boolean | undefined {
  if (Platform.OS !== "android") return undefined;
  return requireNativeModule<{ is24HourFormat(): boolean }>("GoatNativeControls").is24HourFormat();
}

function refreshShared24HourClock(): void {
  const next = readSystem24HourClock();
  clockInitialized = true;
  if (next === cached24HourClock) return;
  cached24HourClock = next;
  for (const listener of [...clockListeners]) listener();
}

/**
 * Shared Android 24-hour clock reader: refreshes once per foreground return during `afterPaint`
 * inside `startTransition` via the single coordinator instead of N per-feed/per-sheet raw
 * `AppState.addEventListener` listeners calling synchronous native modules on Frame 0.
 */
export function useAndroid24HourClock(): boolean | undefined {
  const [is24Hour, setIs24Hour] = useState<boolean | undefined>(() => {
    if (!clockInitialized) {
      cached24HourClock = readSystem24HourClock();
      clockInitialized = true;
    }
    return cached24HourClock;
  });

  // oxlint-disable-next-line goat/react-effect-budget -- Refresh the shared native clock preference after foreground paint on Android.
  useEffect(() => {
    if (Platform.OS !== "android") return;
    attachForegroundResumeAppState(AppState, Platform.OS);
    const onChange = () => {
      const next = cached24HourClock;
      startTransition(() => {
        setIs24Hour(next);
      });
    };
    // Re-seed cache if a prior keyed unmount (e.g. thread-to-thread switch) cleared it before this
    // mount effect ran; otherwise onChange() would overwrite is24Hour with undefined.
    if (!clockInitialized) {
      cached24HourClock = readSystem24HourClock();
      clockInitialized = true;
    }
    clockListeners.add(onChange);
    // Sync in case another consumer refreshed cached24HourClock between render and effect mount.
    onChange();
    if (stopClockResume === null) {
      stopClockResume = foregroundResumeCoordinator.subscribeResume(
        "afterPaint",
        refreshShared24HourClock,
      );
    }
    return () => {
      clockListeners.delete(onChange);
      if (clockListeners.size === 0 && stopClockResume !== null) {
        stopClockResume();
        stopClockResume = null;
        clockInitialized = false;
        cached24HourClock = undefined;
      }
    };
  }, []);

  return is24Hour;
}

export function useMessageTimeFormatter() {
  const is24Hour = useAndroid24HourClock();
  return useMemo(() => createMessageTimeFormatter(is24Hour), [is24Hour]);
}
