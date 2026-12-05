// Adapted from GOAT 1 PreviewSessionStackSurface.tsx @916b5ccc1b2: position the floating stack under its header control.
import { createContext, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { observeResize } from "../../../lib/observeResize.ts";
import { layoutAgentScreen } from "./agentCardsPlacement.ts";

/**
 * Where the stack stands now. A tab's webview is placed over its card by measurement, so a move of the stack that
 * resizes nothing must still reach the card (GOAT 1 PreviewSessionStack.tsx layoutVersion:127-134 @916b5ccc1b2).
 */
export const AgentStackLayoutContext = createContext("");

export function PreviewSessionStackSurface({ children, anchorKey, dockedHidden = false }: { readonly children: ReactNode; readonly anchorKey?: string | undefined; readonly dockedHidden?: boolean }) {
  const probe = useRef<HTMLSpanElement | null>(null);
  const [position, setPosition] = useState<{ top: number; right: number; maxHeight: number } | null>(null);
  // ratchet-allow react-effect-hooks -- Observe the header control and viewport to anchor a floating surface.
  useLayoutEffect(() => {
    const column = probe.current?.closest("[data-chat-column]");
    if (!column) { setPosition((old) => old?.top === 56 && old.right === 12 ? old : { top: 56, right: 12, maxHeight: Math.max(0, window.innerHeight - 68) }); return; }
    const measure = () => {
      const header = column.querySelector<HTMLElement>("[data-chat-header]");
      if (!header) return;
      const rect = header.getBoundingClientRect();
      const obstacles = [...document.querySelectorAll<HTMLElement>("[data-thread-details-card], [data-preview-mini-player]")].map((element) => element.getBoundingClientRect()).filter((box) => box.width > 0 && box.height > 0);
      const next = layoutAgentScreen({ pane: { left: rect.left, right: rect.right, top: rect.bottom, bottom: window.innerHeight }, viewport: { width: window.innerWidth, height: window.innerHeight }, obstacles, browser: true }).card;
      setPosition((old) => old?.top === next.top && old.right === next.right && old.maxHeight === next.maxHeight ? old : next);
    };
    let stopObserving = () => {};
    let lastTargets: Element[] = [];
    const moves = new MutationObserver(measure);
    const refresh = () => {
      const obstacles = [...document.querySelectorAll("[data-thread-details-card], [data-preview-mini-player]")];
      const targetSet = new Set<Element>([column, ...column.querySelectorAll("[data-chat-header]")]);
      for (const obstacle of obstacles) {
        targetSet.add(obstacle);
        const panel = obstacle.closest("[data-thread-details-panel]");
        if (panel) targetSet.add(panel);
        const positioner = obstacle.closest("[data-slot='popover-positioner']");
        if (positioner) targetSet.add(positioner);
      }
      const targets = [...targetSet];
      if (targets.length === lastTargets.length && targets.every((target, index) => target === lastTargets[index])) return;
      lastTargets = targets;
      stopObserving(); moves.disconnect();
      stopObserving = observeResize(targets, measure);
      for (const target of targets.slice(1)) moves.observe(target, { attributes: true, attributeFilter: ["style", "class"] });
      measure();
    };
    const changes = new MutationObserver(refresh);
    changes.observe(document.body, { childList: true, subtree: true });
    refresh();
    window.addEventListener("resize", measure);
    window.addEventListener("scroll", measure, true);
    return () => { changes.disconnect(); moves.disconnect(); stopObserving(); window.removeEventListener("resize", measure); window.removeEventListener("scroll", measure, true); };
  }, [anchorKey]);
  const layoutVersion = position && !dockedHidden ? `${position.top}|${position.right}|${position.maxHeight}` : "hidden";
  return <><span ref={probe} style={{ display: "contents" }} /><div data-agent-screen-stack-position="" hidden={!position || dockedHidden} style={{ position: "fixed", top: position?.top, right: position?.right, maxHeight: position?.maxHeight, display: position && !dockedHidden ? "flex" : "none", flexDirection: "column", minHeight: 0, pointerEvents: "none", zIndex: 40 }}><AgentStackLayoutContext value={layoutVersion}>{children}</AgentStackLayoutContext></div></>;
}
