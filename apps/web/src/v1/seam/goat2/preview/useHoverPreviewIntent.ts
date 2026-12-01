// Safe hover-intent and pointer-bridge timing controller for hover preview cards.
// Delays open on trigger hover to avoid accidental flicker, keeps the card open while moving
// pointer across the gap onto the card, and closes cleanly on pointer leave, Escape, click,
// or external activation changes.
import { useEffect, useRef, useState } from "react";

export const DEFAULT_HOVER_OPEN_DELAY_MS = 200;
export const DEFAULT_HOVER_CLOSE_DELAY_MS = 180;

export interface HoverPreviewIntentOptions {
  readonly enabled: boolean;
  readonly openDelayMs?: number;
  readonly closeDelayMs?: number;
  /** Changing this key immediately dismisses any open preview (e.g. target thread/panel opened). */
  readonly dismissKey?: string | number | boolean | null;
}

export interface HoverPreviewIntentController {
  readonly open: boolean;
  readonly openImmediately: () => void;
  readonly closeImmediately: () => void;
  readonly onTriggerEnter: () => void;
  readonly onTriggerLeave: () => void;
  readonly onCardEnter: () => void;
  readonly onCardLeave: () => void;
}

export function useHoverPreviewIntent(
  options: HoverPreviewIntentOptions,
): HoverPreviewIntentController {
  const {
    enabled,
    openDelayMs = DEFAULT_HOVER_OPEN_DELAY_MS,
    closeDelayMs = DEFAULT_HOVER_CLOSE_DELAY_MS,
    dismissKey,
  } = options;
  const [open, setOpen] = useState(false);
  const openTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const closeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const clearTimers = () => {
    if (openTimerRef.current !== null) {
      clearTimeout(openTimerRef.current);
      openTimerRef.current = null;
    }
    if (closeTimerRef.current !== null) {
      clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
  };

  const closeImmediately = () => {
    clearTimers();
    setOpen(false);
  };

  const openImmediately = () => {
    if (!enabled) return;
    clearTimers();
    setOpen(true);
  };

  const onTriggerEnter = () => {
    if (!enabled) return;
    if (closeTimerRef.current !== null) {
      clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
    if (open) return;
    if (openTimerRef.current !== null) clearTimeout(openTimerRef.current);
    openTimerRef.current = setTimeout(() => {
      openTimerRef.current = null;
      setOpen(true);
    }, openDelayMs);
  };

  const scheduleClose = () => {
    if (openTimerRef.current !== null) {
      clearTimeout(openTimerRef.current);
      openTimerRef.current = null;
    }
    if (!open) return;
    if (closeTimerRef.current !== null) clearTimeout(closeTimerRef.current);
    closeTimerRef.current = setTimeout(() => {
      closeTimerRef.current = null;
      setOpen(false);
    }, closeDelayMs);
  };

  const onCardEnter = () => {
    if (closeTimerRef.current !== null) {
      clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
  };

  // ratchet-allow react-effect-hooks -- closes hover preview when disabled or when external dismissKey changes
  useEffect(() => {
    clearTimers();
    setOpen(false);
  }, [enabled, dismissKey]);

  // ratchet-allow react-effect-hooks -- listens for Escape key while hover preview is open and cleans up pending timers on unmount
  useEffect(() => {
    if (!open || typeof window === "undefined") {
      return () => {
        clearTimers();
      };
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        clearTimers();
        setOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      clearTimers();
    };
  }, [open]);

  return {
    open: enabled && open,
    openImmediately,
    closeImmediately,
    onTriggerEnter,
    onTriggerLeave: scheduleClose,
    onCardEnter,
    onCardLeave: scheduleClose,
  };
}
