import { startTransition, useEffect, useState } from "react";

import { useAppActive } from "../lib/appState";
import { foregroundResumeCoordinator } from "./foreground-resume-coordinator";

/**
 * True when continuous animations (Reanimated `withRepeat` loops, shimmers, eye-motion loops)
 * may run: composes `useAppActive()` (so existing `lib/appState` mocks keep controlling tests)
 * AND holds animations paused through the post-background catch-up commit window, re-enabling
 * inside `startTransition` once `afterPaint` + idle settle completes.
 */
export function useResumeSafeAnimationActive(): boolean {
  const appActive = useAppActive();
  const [settled, setSettled] = useState(
    () => !foregroundResumeCoordinator.isForegroundResumeSettling(),
  );

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to the coordinator's post-resume settle state so continuous loops wait past Frame-0 catch-up
  useEffect(() => {
    const sync = () => {
      const nextSettled = !foregroundResumeCoordinator.isForegroundResumeSettling();
      if (!nextSettled) {
        setSettled(false);
      } else {
        startTransition(() => {
          setSettled(true);
        });
      }
    };
    sync();
    return foregroundResumeCoordinator.subscribeResumeSettling(sync);
  }, []);

  return appActive && settled;
}
