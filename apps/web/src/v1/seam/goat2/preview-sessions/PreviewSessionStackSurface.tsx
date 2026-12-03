// Adapted from GOAT 1 PreviewSessionStackSurface.tsx @916b5ccc1b2: position the floating stack under its header control.
import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { observeResize } from "../../../lib/observeResize.ts";

export function PreviewSessionStackSurface({ children, anchorKey }: { readonly children: ReactNode; readonly anchorKey?: string | undefined }) {
  const probe = useRef<HTMLSpanElement | null>(null);
  const [position, setPosition] = useState<{ top: number; right: number } | null>(null);
  // ratchet-allow react-effect-hooks -- Observe the header control and viewport to anchor a floating surface.
  useLayoutEffect(() => {
    const column = probe.current?.closest("[data-chat-column]");
    const anchor = column?.querySelector<HTMLElement>("[data-agent-screen-toggle]");
    if (!column || !anchor) { setPosition((old) => old?.top === 56 && old.right === 12 ? old : { top: 56, right: 12 }); return; }
    const measure = () => {
      const rect = anchor.getBoundingClientRect();
      const obstacle = column.querySelector<HTMLElement>("[data-thread-details-card]")?.getBoundingClientRect();
      const overlaps = obstacle && obstacle.width > 0 && obstacle.height > 0 && obstacle.right > rect.right - 240 && obstacle.left < rect.right && obstacle.bottom > rect.bottom;
      const top = overlaps ? Math.max(rect.bottom, obstacle.bottom + 8) : rect.bottom;
      const right = window.innerWidth - rect.right;
      setPosition((old) => old?.top === top && old.right === right ? old : { top, right });
    };
    measure();
    const stopObserving = observeResize([column, anchor, ...column.querySelectorAll("[data-thread-details-card]")], measure);
    const changes = new MutationObserver(measure);
    changes.observe(column, { childList: true, subtree: true, attributes: true, attributeFilter: ["style", "class", "data-thread-details-panel"] });
    window.addEventListener("resize", measure);
    window.addEventListener("scroll", measure, true);
    return () => { changes.disconnect(); stopObserving(); window.removeEventListener("resize", measure); window.removeEventListener("scroll", measure, true); };
  }, [anchorKey]);
  return <><span ref={probe} style={{ display: "contents" }} />{position && <div data-agent-screen-stack-position="" style={{ position: "fixed", top: position.top, right: position.right, zIndex: 40 }}>{children}</div>}</>;
}
