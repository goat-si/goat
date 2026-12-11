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
import { acquireSecretCaptureGuard, hasSecretCaptureGuard } from "./secretCaptureGuard";

function readAppState(): typeof ReactNative.AppState | null {
  try {
    return ReactNative.AppState ?? null;
  } catch {
    return null;
  }
}

interface AndroidWindowFocusTracker {
  focused: boolean;
  readonly listeners: Set<(focused: boolean) => void>;
}

const androidWindowFocusTrackers = new WeakMap<object, AndroidWindowFocusTracker>();

interface NativeWindowFocusHost {
  readonly expo?: {
    readonly modules?: {
      readonly GoatSecretInput?: {
        readonly hasWindowFocus?: () => boolean;
      };
    };
  };
}

function readNativeAndroidWindowFocus(): boolean | null {
  let fn: (() => boolean) | undefined;
  try {
    fn = (globalThis as unknown as NativeWindowFocusHost).expo?.modules?.GoatSecretInput
      ?.hasWindowFocus;
  } catch {
    return false;
  }
  if (typeof fn !== "function") return null;
  try {
    return Boolean(fn());
  } catch {
    // Native focus query exists on this binary but threw: fail closed until a focus event arrives.
    return false;
  }
}

function refreshAndroidWindowFocus(tracker: AndroidWindowFocusTracker): void {
  const nativeFocus = readNativeAndroidWindowFocus();
  if (nativeFocus === null || nativeFocus === tracker.focused) return;
  tracker.focused = nativeFocus;
  for (const listener of tracker.listeners) listener(nativeFocus);
}

/**
 * Keeps a persistent Android window-focus tracker per AppState instance so blur/focus
 * transitions occurring while a secret field is disabled (`editable === false`) or before
 * a new protected secret surface mounts are never missed. Queries the authoritative native
 * `GoatSecretInput.hasWindowFocus()` snapshot on initialization when available.
 */
function getAndroidWindowFocusTracker(
  appState: typeof ReactNative.AppState,
): AndroidWindowFocusTracker {
  const existing = androidWindowFocusTrackers.get(appState);
  if (existing) return existing;
  const nativeFocus = readNativeAndroidWindowFocus();
  const initialActive =
    appState.currentState !== "background" && appState.currentState !== "inactive";
  const tracker: AndroidWindowFocusTracker = {
    focused: nativeFocus !== null ? nativeFocus : initialActive,
    listeners: new Set(),
  };
  androidWindowFocusTrackers.set(appState, tracker);
  if (typeof appState.addEventListener === "function") {
    appState.addEventListener("blur", () => {
      if (!tracker.focused) return;
      tracker.focused = false;
      for (const listener of tracker.listeners) listener(false);
    });
    appState.addEventListener("focus", () => {
      if (tracker.focused) return;
      tracker.focused = true;
      for (const listener of tracker.listeners) listener(true);
    });
  }
  return tracker;
}

/**
 * Registers the persistent Android AppState window blur/focus tracker at app startup so
 * blurs occurring before the first protected secret surface mounts are never missed.
 * Must only be called on Android (iOS RCTAppState throws on focus event subscriptions).
 */
export function initAndroidWindowFocusTracking(): void {
  const appState = readAppState();
  if (!appState) return;
  getAndroidWindowFocusTracker(appState);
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
    const active =
      appState?.currentState !== "background" && appState?.currentState !== "inactive";
    if (!maskOnWindowBlur || !appState) return active;
    const tracker = getAndroidWindowFocusTracker(appState);
    refreshAndroidWindowFocus(tracker);
    return active && tracker.focused;
  });
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [approved, setApproved] = useState<ProtectedSecretState | null>(null);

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

  // oxlint-disable-next-line goat/react-effect-budget -- tracks AppState active state and persistent Android window focus regardless of editable; arms only after both become active
  useEffect(() => {
    const appState = readAppState();
    if (!appState || typeof appState.addEventListener !== "function") return;
    const tracker = maskOnWindowBlur ? getAndroidWindowFocusTracker(appState) : null;
    if (tracker) refreshAndroidWindowFocus(tracker);
    let appActive = appState.currentState !== "background" && appState.currentState !== "inactive";
    let windowFocused = tracker ? tracker.focused : true;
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
      if (next === "active" && tracker) {
        refreshAndroidWindowFocus(tracker);
      }
      sync(next === "active", tracker ? tracker.focused : windowFocused);
    });
    const onFocusChange = (nextFocused: boolean) => sync(appActive, nextFocused);
    tracker?.listeners.add(onFocusChange);
    return () => {
      subscription.remove();
      tracker?.listeners.delete(onFocusChange);
    };
  }, [maskOnWindowBlur]);

  const requested = editable && appForeground && state.revealed;
  const needsProtection = ReactNative.Platform.OS === "android" && hasSecretCaptureGuard();
  const revealed = requested && (!needsProtection || approved === state);
  // oxlint-disable-next-line goat/react-effect-budget -- Holds the secure window flag while this secret is visible.
  useEffect(() => {
    if (!requested || !needsProtection) return;
    const release = acquireSecretCaptureGuard();
    let live = true;
    void release.ready.then(() => {
      if (live) setApproved(state);
    }, () => {
      if (!live) return;
      console.warn("Could not enable screen capture protection.");
      setState((prev) => maskProtectedSecret(prev, Date.now()));
    });
    return () => { live = false; release(); };
  }, [requested, needsProtection, state]);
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
