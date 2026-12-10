// Safe hover-intent and pointer-bridge timing controller for hover preview cards.
// Delays open on trigger hover to avoid accidental flicker, keeps the card open while moving
// pointer across the gap onto the card, coordinates mutual exclusion within a named group
// (preventing stacked cards on nested rows), and closes cleanly on leave, Escape, click,
// or external activation changes.
import { useEffect, useRef, useState } from "react";

export const DEFAULT_HOVER_OPEN_DELAY_MS = 90;
export const DEFAULT_HOVER_CLOSE_DELAY_MS = 180;

interface ActiveGroupEntry {
  readonly id: symbol;
  readonly close: () => void;
}

const activeHoverByGroup = new Map<string, ActiveGroupEntry>();

export interface HoverPreviewIntentOptions {
  readonly enabled: boolean;
  readonly openDelayMs?: number;
  readonly closeDelayMs?: number;
  /** Changing this key immediately dismisses any open preview (e.g. target thread/panel opened). */
  readonly dismissKey?: string | number | boolean | null;
  /** Optional mutual-exclusion group (e.g. "sidebar") so at most one card is pending/open at a time. */
  readonly group?: string | undefined;
  /** Called when the card becomes pending or open; `close` closes it at once (the sidebar hands it to its
   * one-hover-surface owner, components/sidebar/sidebarHoverSurface.ts). */
  readonly onActivate?: ((close: () => void) => void) | undefined;
  /** Called when the card is closed again with nothing pending. */
  readonly onDeactivate?: (() => void) | undefined;
}

export interface HoverPreviewIntentController {
  readonly open: boolean;
  /** True while the card is pending or open. */
  readonly isActive: () => boolean;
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
    group,
    onActivate,
    onDeactivate,
  } = options;
  const [open, setOpen] = useState(false);
  const openTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const closeTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const activeRef = useRef(false);
  const instanceIdRef = useRef<symbol | null>(null);
  if (instanceIdRef.current === null) {
    instanceIdRef.current = Symbol("hover-preview-intent");
  }
  const instanceId = instanceIdRef.current;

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

  const releaseGroup = () => {
    if (activeRef.current) {
      activeRef.current = false;
      onDeactivate?.();
    }
    if (!group) return;
    if (activeHoverByGroup.get(group)?.id === instanceId) {
      activeHoverByGroup.delete(group);
    }
  };

  const closeImmediately = () => {
    clearTimers();
    releaseGroup();
    setOpen(false);
  };

  const claimGroup = () => {
    if (group) {
      const previous = activeHoverByGroup.get(group);
      if (previous && previous.id !== instanceId) {
        previous.close();
      }
      activeHoverByGroup.set(group, { id: instanceId, close: closeImmediately });
    }
    if (!activeRef.current) {
      activeRef.current = true;
      onActivate?.(closeImmediately);
    }
  };

  const openImmediately = () => {
    if (!enabled) return;
    claimGroup();
    clearTimers();
    setOpen(true);
  };

  const onTriggerEnter = () => {
    if (!enabled) return;
    claimGroup();
    if (closeTimerRef.current !== null) {
      clearTimeout(closeTimerRef.current);
      closeTimerRef.current = null;
    }
    if (open) return;
    // Already pending: hover intent runs from the first entry, moving across the trigger's children keeps it.
    if (openTimerRef.current !== null) return;
    openTimerRef.current = setTimeout(() => {
      openTimerRef.current = null;
      setOpen(true);
    }, openDelayMs);
  };

  const scheduleClose = () => {
    if (openTimerRef.current !== null) {
      clearTimeout(openTimerRef.current);
      openTimerRef.current = null;
      if (!open) releaseGroup();
    }
    if (!open) return;
    if (closeTimerRef.current !== null) clearTimeout(closeTimerRef.current);
    closeTimerRef.current = setTimeout(() => {
      closeTimerRef.current = null;
      releaseGroup();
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
    releaseGroup();
    setOpen(false);
  }, [enabled, dismissKey]);

  // ratchet-allow react-effect-hooks -- cleans up pending timers and active group registration on unmount
  useEffect(() => {
    return () => {
      clearTimers();
      releaseGroup();
    };
  }, []);

  // ratchet-allow react-effect-hooks -- listens for Escape key while hover preview is open
  useEffect(() => {
    if (!open || typeof window === "undefined") {
      return;
    }
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        clearTimers();
        releaseGroup();
        setOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open]);

  return {
    open: enabled && open,
    isActive: () => activeRef.current,
    openImmediately,
    closeImmediately,
    onTriggerEnter,
    onTriggerLeave: scheduleClose,
    onCardEnter,
    onCardLeave: scheduleClose,
  };
}
