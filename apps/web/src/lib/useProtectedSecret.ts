import { useEffect, useState } from "react";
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

/**
 * Runs once a frame painted after this call has been presented (two animation frames), so OS
 * capture protection is only dropped after the masked value is on screen. A hidden document gets
 * no frames, so the release waits until it is visible again, which is safe. Without animation
 * frames (no rendering) there is nothing to wait for.
 */
function afterMaskedFramePresented(run: () => void): void {
  if (typeof requestAnimationFrame !== "function") {
    run();
    return;
  }
  requestAnimationFrame(() => requestAnimationFrame(run));
}

export interface UseProtectedSecretOptions {
  /** Whether the protected surface is currently mounted and interactive. */
  readonly active?: boolean | undefined;
  /** Clickjacking-defense arming delay in ms (defaults to 500ms). */
  readonly armDelayMs?: number | undefined;
  /** Auto-hide duration in ms once revealed (defaults to 60s). */
  readonly autoHideMs?: number | undefined;
}

export interface ProtectedSecretController {
  readonly phase: ProtectedSecretPhase;
  readonly armed: boolean;
  readonly revealed: boolean;
  readonly remainingAutoHideSeconds: number;
  readonly toggleReveal: () => void;
  readonly mask: (rearm?: boolean) => void;
  readonly copyProtectedValue: (value: string) => Promise<boolean>;
}

async function writeProtectedClipboard(value: string): Promise<boolean> {
  if (value.length === 0 || typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
    return false;
  }
  try {
    await navigator.clipboard.writeText(value);
    return true;
  } catch {
    return false;
  }
}

function readInitialWebActive(): { readonly visible: boolean; readonly focused: boolean } {
  if (typeof document === "undefined") {
    return { visible: true, focused: true };
  }
  const visible = document.visibilityState !== "hidden";
  const focused = typeof document.hasFocus === "function" ? document.hasFocus() : true;
  return { visible, focused };
}

/**
 * 4-layer protected secret controller for Web secret and handoff surfaces:
 * 1. 500ms clickjacking-defense arming settle after mount and after BOTH visibility and window focus are active.
 * 2. 60s auto-hide timer with live second countdown while revealed.
 * 3. Instant re-mask + suspended arming on window blur or document visibility change to hidden.
 * 4. Guarded clipboard copy that refuses calls while unarmed, hidden, or unfocused.
 */
export function useProtectedSecret(
  options: UseProtectedSecretOptions = {},
): ProtectedSecretController {
  const active = options.active !== false;
  const armDelayMs = options.armDelayMs ?? PROTECTED_SECRET_ARM_DELAY_MS;
  const autoHideMs = options.autoHideMs ?? PROTECTED_SECRET_AUTO_HIDE_MS;

  const [state, setState] = useState<ProtectedSecretState>(() =>
    createProtectedSecretState(Date.now(), { armDelayMs, autoHideMs }),
  );
  const [surfaceFocused, setSurfaceFocused] = useState<boolean>(() => {
    const initial = readInitialWebActive();
    return initial.visible && initial.focused;
  });
  const [nowMs, setNowMs] = useState<number>(() => Date.now());
  const [approved, setApproved] = useState<ProtectedSecretState | null>(null);

  // oxlint-disable-next-line goat/react-effect-budget -- Re-arms the 500ms clickjacking guard when a protected secret surface becomes active or deactivates.
  useEffect(() => {
    const now = Date.now();
    setNowMs(now);
    setState(createProtectedSecretState(now, { armDelayMs, autoHideMs }));
  }, [active, armDelayMs, autoHideMs]);

  // oxlint-disable-next-line goat/react-effect-budget -- Schedules the 500ms clickjacking-defense arming timer only while the surface is actively visible and focused.
  useEffect(() => {
    if (!active || !surfaceFocused || state.phase !== "arming") return;
    let timer: ReturnType<typeof setTimeout>;
    const armWhenReady = () => {
      const now = Date.now();
      const remaining = remainingArmDelayMs(state, now);
      if (remaining > 0) {
        timer = setTimeout(armWhenReady, remaining);
        return;
      }
      setNowMs(now);
      setState((prev) => armProtectedSecret(prev, now));
    };
    timer = setTimeout(armWhenReady, remainingArmDelayMs(state, Date.now()));
    return () => clearTimeout(timer);
  }, [active, surfaceFocused, state.phase, state.armedAtMs]);

  // oxlint-disable-next-line goat/react-effect-budget -- Runs the 60s auto-hide timeout and 1s countdown ticker only while a secret is actively revealed.
  useEffect(() => {
    if (!active || !state.revealed || state.autoHideAtMs === null) return;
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
  }, [active, state.revealed, state.autoHideAtMs]);

  // oxlint-disable-next-line goat/react-effect-budget -- Tracks document visibility and window focus independently: conceals on either loss and starts a fresh 500ms arming settle only when both become active.
  useEffect(() => {
    if (!active || typeof window === "undefined") return;
    const initial = readInitialWebActive();
    let docVisible = initial.visible;
    let winFocused = initial.focused;
    let bothActive = docVisible && winFocused;
    setSurfaceFocused(bothActive);

    const sync = (nextVisible: boolean, nextFocused: boolean) => {
      docVisible = nextVisible;
      winFocused = nextFocused;
      const nextBoth = docVisible && winFocused;
      if (nextBoth === bothActive) return;
      bothActive = nextBoth;
      setSurfaceFocused(nextBoth);
      const now = Date.now();
      setNowMs(now);
      setState((prev) => maskProtectedSecret(prev, now, { rearm: true }));
    };

    const handleBlur = () => sync(docVisible, false);
    const handleFocus = () => sync(docVisible, true);
    const handleVisibility = () => {
      const nextVisible = typeof document === "undefined" ? true : document.visibilityState !== "hidden";
      sync(nextVisible, winFocused);
    };

    window.addEventListener("blur", handleBlur);
    window.addEventListener("focus", handleFocus);
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", handleVisibility);
    }
    return () => {
      window.removeEventListener("blur", handleBlur);
      window.removeEventListener("focus", handleFocus);
      if (typeof document !== "undefined") {
        document.removeEventListener("visibilitychange", handleVisibility);
      }
    };
  }, [active]);

  const armed = active && surfaceFocused && state.phase !== "arming";
  const requested = active && surfaceFocused && state.revealed;
  const setCapture = typeof window === "undefined" ? undefined : window.goat2Desktop?.setSecretCapture;
  const revealed = requested && (!setCapture || approved === state);
  // oxlint-disable-next-line goat/react-effect-budget -- Holds desktop capture protection only for the lifetime of a revealed value.
  useEffect(() => {
    if (!requested || !setCapture) return;
    const token = crypto.randomUUID();
    let live = true;
    let released = false;
    const release = () => {
      if (released) return;
      released = true;
      afterMaskedFramePresented(() => {
        void setCapture(false, token).catch(() => console.warn("Could not clear screen capture protection."));
      });
    };
    void setCapture(true, token).then((result) => {
      if (!live) return;
      if (result && typeof result.applied === "boolean") setApproved(state);
      else { release(); setState((prev) => maskProtectedSecret(prev, Date.now())); }
    }, () => { if (live) { release(); setState((prev) => maskProtectedSecret(prev, Date.now())); } });
    return () => { live = false; release(); };
  }, [requested, setCapture, state]);
  const remainingAutoHideSeconds = revealed
    ? Math.max(1, Math.ceil(remainingAutoHideMs(state, nowMs) / 1000))
    : 0;

  const toggleReveal = () => {
    if (!active || !surfaceFocused) return;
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

  const copyProtectedValue = (value: string): Promise<boolean> => {
    if (!active || !surfaceFocused || !isProtectedActionArmed(state, Date.now())) {
      return Promise.resolve(false);
    }
    return writeProtectedClipboard(value);
  };

  return {
    phase: !active ? "masked" : !surfaceFocused ? "arming" : state.phase,
    armed,
    revealed,
    remainingAutoHideSeconds,
    toggleReveal,
    mask,
    copyProtectedValue,
  };
}
