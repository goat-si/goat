// GOAT 2 browser zoom level indicator (v1 apps/web/src/components/preview/ZoomIndicator.tsx @ 916b5ccc1b2).
import { useEffect, useRef, useState } from "react";

import { cn } from "../lib/utils";

const HIDE_AFTER_MS = 1500;
const ZOOM_EPSILON = 0.001;

interface ZoomIndicatorProps {
  readonly zoomFactor: number;
}

export function ZoomIndicator({ zoomFactor }: ZoomIndicatorProps) {
  const [visible, setVisible] = useState(false);
  const lastFactorRef = useRef(zoomFactor);
  const timerRef = useRef<number | null>(null);

  // ratchet-allow react-effect-hooks -- schedules an auto-hide timer when browser zoomFactor changes
  useEffect(() => {
    if (Math.abs(lastFactorRef.current - zoomFactor) < ZOOM_EPSILON) return;
    lastFactorRef.current = zoomFactor;
    setVisible(true);
    if (timerRef.current !== null) window.clearTimeout(timerRef.current);
    timerRef.current = window.setTimeout(() => {
      setVisible(false);
      timerRef.current = null;
    }, HIDE_AFTER_MS);
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [zoomFactor]);

  const percent = `${Math.round(zoomFactor * 100)}%`;

  return (
    <div
      data-preview-zoom-indicator=""
      aria-hidden={!visible}
      className={cn(
        "pointer-events-none absolute top-3 right-3 z-20 select-none rounded-full border border-border bg-popover px-2.5 py-1 text-[length:max(12px,0.75rem)] font-medium text-popover-foreground shadow-md transition-[opacity,translate,visibility] duration-enter ease-out motion-reduce:transition-none",
        // invisible once faded out (visibility flips at the end of the transition): a mounted opacity-0
        // pill otherwise stays a composited layer in every browser tab.
        visible ? "visible opacity-100 translate-y-0" : "invisible opacity-0 -translate-y-1",
      )}
    >
      {percent}
    </div>
  );
}
