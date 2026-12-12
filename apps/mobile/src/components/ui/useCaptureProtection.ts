import { useEffect, useState } from "react";
import { AppState, Platform } from "react-native";

import { acquireSecretCaptureGuard, hasSecretCaptureGuard } from "./secretCaptureGuard";

/**
 * Keeps a secret out of Android's Recents preview and screenshots (FLAG_SECURE) while `active`, and says whether it
 * may be drawn. On Android that is only once the window flag is confirmed, so no frame shows it unprotected; a refused
 * request (GOAT had no window) keeps it hidden and tries again when GOAT is back in front. Platforms without the flag
 * draw it at once.
 */
export function useCaptureProtection(active: boolean): boolean {
  const needed = active && Platform.OS === "android" && hasSecretCaptureGuard();
  const [secured, setSecured] = useState(false);
  const [attempt, setAttempt] = useState(0);
  // oxlint-disable-next-line goat/react-effect-budget -- Holds the native secure-window flag while the secret is on screen.
  useEffect(() => {
    if (!needed) return;
    const release = acquireSecretCaptureGuard();
    let live = true;
    let retry: { remove: () => void } | undefined;
    void release.ready.then(
      () => {
        if (live) setSecured(true);
      },
      () => {
        if (!live) return;
        console.warn("Could not enable screen capture protection.");
        retry = AppState.addEventListener("change", (state) => {
          if (state === "active") setAttempt((count) => count + 1);
        });
      },
    );
    return () => {
      live = false;
      retry?.remove();
      release();
      setSecured(false);
    };
  }, [needed, attempt]);
  return !needed || secured;
}
