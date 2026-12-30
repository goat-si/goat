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

/** Hover or keyboard focus schedules the latest prefetch callback after HOVER_PREFETCH_DELAY_MS.
 * Press, blur and unmount cancel it. Pointer exit preserves a pending keyboard request. */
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
