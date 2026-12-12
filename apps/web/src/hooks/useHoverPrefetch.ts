import { useState, type FocusEvent, type PointerEvent } from "react";
import { createHoverIntent } from "~/lib/hoverPrefetch";
import { useStableCallback } from "./useStableCallback";

/** Keyboard focus only: a click focuses its button too, and that click loads by itself. */
function focusVisible(element: Element): boolean {
  try {
    return element.matches(":focus-visible");
  } catch {
    return true;
  }
}

/**
 * Props for a control whose click loads something (P14-2, lib/hoverPrefetch.ts): a mouse or pen resting on it, or
 * keyboard focus, for HOVER_PREFETCH_DELAY_MS calls `prefetch` ahead of the click while `enabled`. Leaving,
 * blurring, pressing or unmounting the control drops the pending call (a pointer leaving keeps a call keyboard focus
 * still rests on); `prefetch` runs as of the latest render.
 */
export function useHoverPrefetch(prefetch: () => void, enabled: boolean) {
  const load = useStableCallback(prefetch);
  const [intent] = useState(() => createHoverIntent(load));
  return {
    ref: intent.ref,
    onPointerEnter: (event: PointerEvent<Element>) => {
      if (enabled && event.pointerType !== "touch") intent.start();
    },
    onPointerLeave: (event: PointerEvent<Element>) => {
      if (!focusVisible(event.currentTarget)) intent.cancel();
    },
    onPointerDown: intent.cancel,
    onFocus: (event: FocusEvent<Element>) => {
      if (enabled && focusVisible(event.currentTarget)) intent.start();
    },
    onBlur: intent.cancel,
  };
}
