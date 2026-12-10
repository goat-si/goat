import {
  PROTECTED_SECRET_ARM_DELAY_MS,
  PROTECTED_SECRET_AUTO_HIDE_MS,
  armProtectedSecret,
  createProtectedSecretState,
  isAutoHideExpired,
  isProtectedActionArmed,
  maskProtectedSecret,
  remainingArmDelayMs,
  remainingAutoHideMs,
  requestProtectedReveal,
  type ProtectedSecretPhase,
  type ProtectedSecretState,
} from "@goat2/client";
import { useEffect, useState } from "react";
import * as ReactNative from "react-native";

function readAppState(): typeof ReactNative.AppState | null {
  try {
    return ReactNative.AppState ?? null;
  } catch {
    return null;
  }
}

export interface SecretRevealMeta {
  readonly phase: ProtectedSecretPhase;
  readonly armed: boolean;
  readonly remainingAutoHideSeconds: number;
  readonly mask: (rearm?: boolean) => void;
}

/**
 * 4-layer protected secret reveal hook for Mobile secret & handoff surfaces:
 * - 500ms clickjacking-defense arming delay after mount, refocus, or foreground return.
 * - 60s automatic re-masking timer with live second countdown while revealed.
 * - Immediate re-mask + re-arm when `!editable`, when the app leaves the foreground, and
 *   with `maskOnWindowBlur`, when the window loses focus (Android recents keeps the activity
 *   resumed; iOS refuses focus events).
 */
export function useSecretReveal(editable: boolean, maskOnWindowBlur = false) {
  const [state, setState] = useState<ProtectedSecretState>(() =>
    createProtectedSecretState(Date.now(), {
      armDelayMs: PROTECTED_SECRET_ARM_DELAY_MS,
      autoHideMs: PROTECTED_SECRET_AUTO_HIDE_MS,
    }),
  );
  const [appForeground, setAppForeground] = useState<boolean>(() => {
    const appState = readAppState();
    const current = appState?.currentState;
    return current !== "background" && current !== "inactive";
  });
  const [nowMs, setNowMs] = useState(() => Date.now());

  if (state.revealed && !editable) {
    setState((prev) => maskProtectedSecret(prev, Date.now()));
  }

  // oxlint-disable-next-line goat/react-effect-budget -- schedules the 500ms clickjacking-defense arming timer only while actively foregrounded and focused
  useEffect(() => {
    if (!editable || !appForeground || state.phase !== "arming") return;
    const delay = remainingArmDelayMs(state, Date.now());
    const timer = setTimeout(() => {
      const now = Date.now();
      setNowMs(now);
      setState((prev) => armProtectedSecret(prev, now));
    }, delay);
    return () => clearTimeout(timer);
  }, [editable, appForeground, state.phase, state.armedAtMs]);

  // oxlint-disable-next-line goat/react-effect-budget -- auto-hides revealed secret after 60s and updates countdown while visible
  useEffect(() => {
    if (!editable || !state.revealed || state.autoHideAtMs === null) return;
    const now = Date.now();
    if (isAutoHideExpired(state, now)) {
      setNowMs(now);
      setState((prev) => maskProtectedSecret(prev, now));
      return;
    }
    const remaining = remainingAutoHideMs(state, now);
    const hideTimer = setTimeout(() => {
      const now = Date.now();
      setNowMs(now);
      setState((prev) => maskProtectedSecret(prev, now));
    }, remaining);
    const tickTimer = setInterval(() => {
      setNowMs(Date.now());
    }, 1000);
    return () => {
      clearTimeout(hideTimer);
      clearInterval(tickTimer);
    };
  }, [editable, state.revealed, state.autoHideAtMs]);

  // oxlint-disable-next-line goat/react-effect-budget -- tracks AppState active state and Android window focus independently; arms only after both become active
  useEffect(() => {
    const appState = readAppState();
    if (!editable || !appState || typeof appState.addEventListener !== "function") return;
    let appActive = appState.currentState !== "background" && appState.currentState !== "inactive";
    let windowFocused = true;
    let bothActive = appActive && windowFocused;
    setAppForeground(bothActive);

    const sync = (nextActive: boolean, nextFocused: boolean) => {
      appActive = nextActive;
      windowFocused = nextFocused;
      const nextBoth = appActive && windowFocused;
      if (nextBoth === bothActive) return;
      bothActive = nextBoth;
      setAppForeground(nextBoth);
      const now = Date.now();
      setNowMs(now);
      setState((prev) => maskProtectedSecret(prev, now, { rearm: true }));
    };

    const subscription = appState.addEventListener("change", (next) => {
      sync(next === "active", windowFocused);
    });
    const blur = maskOnWindowBlur
      ? appState.addEventListener("blur", () => sync(appActive, false))
      : undefined;
    const focus = maskOnWindowBlur
      ? appState.addEventListener("focus", () => sync(appActive, true))
      : undefined;
    return () => {
      subscription.remove();
      blur?.remove();
      focus?.remove();
    };
  }, [editable, maskOnWindowBlur]);

  const revealed = editable && appForeground && state.revealed;
  const armed = editable && appForeground && state.phase !== "arming";
  const remainingAutoHideSeconds = revealed
    ? Math.max(1, Math.ceil(remainingAutoHideMs(state, nowMs) / 1000))
    : 0;

  const toggle = () => {
    if (!editable || !appForeground) return;
    const now = Date.now();
    setNowMs(now);
    setState((prev) => {
      if (prev.revealed) return maskProtectedSecret(prev, now);
      if (!isProtectedActionArmed(prev, now)) return prev;
      return requestProtectedReveal(prev, now);
    });
  };

  const mask = (rearm = false) => {
    const now = Date.now();
    setNowMs(now);
    setState((prev) => maskProtectedSecret(prev, now, { rearm }));
  };

  const meta: SecretRevealMeta = {
    phase: !editable ? "masked" : !appForeground ? "arming" : state.phase,
    armed,
    remainingAutoHideSeconds,
    mask,
  };

  return [revealed, toggle, meta] as const;
}
