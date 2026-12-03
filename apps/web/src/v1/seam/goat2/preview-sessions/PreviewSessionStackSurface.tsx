// Adapted from GOAT 1 PreviewSessionStackSurface.tsx and useAgentScreenCards.ts @916b5ccc1b2.
import { useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { observeResize } from "../../../lib/observeResize.ts";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { agentCardFits, layoutAgentScreen } from "./agentCardsPlacement.ts";

export function PreviewSessionStackSurface({ children, anchorKey, dockedHidden = false }: { readonly children: ReactNode; readonly anchorKey?: string | undefined; readonly dockedHidden?: boolean }) {
  const probe = useRef<HTMLSpanElement | null>(null);
  const widthProbe = useRef<HTMLSpanElement | null>(null);
  const revealed = usePreviewSessionStack((state) => anchorKey ? state.revealed[anchorKey] === true : false);
  const setNarrow = usePreviewSessionStack((state) => state.setNarrow);
  const [position, setPosition] = useState<{ top: number; right: number; maxHeight: number } | null>(null);
  // ratchet-allow react-effect-hooks -- Observe the chat header and floating obstacles for docked placement.
  useLayoutEffect(() => {
    const column = probe.current?.closest("[data-chat-column]");
    if (!column) { setPosition({ top: 56, right: 12, maxHeight: Math.max(0, window.innerHeight - 68) }); return; }
    const measure = () => {
      const header = column.querySelector<HTMLElement>("[data-chat-header]");
      if (!header) { setPosition({ top: 56, right: 12, maxHeight: Math.max(0, window.innerHeight - 68) }); return; }
      const rect = header.getBoundingClientRect();
      const contentWidth = widthProbe.current?.getBoundingClientRect().width ?? 0;
      const narrow = !agentCardFits(rect.width, contentWidth);
      if (anchorKey) setNarrow(anchorKey, narrow);
      if (narrow && !revealed) { setPosition(null); return; }
      const obstacles = [...document.querySelectorAll<HTMLElement>("[data-thread-details-card], [data-preview-mini-player]")].map((el) => el.getBoundingClientRect()).filter((box) => box.width > 0 && box.height > 0);
      const next = layoutAgentScreen({ pane: { left: rect.left, right: rect.right, top: rect.bottom, bottom: window.innerHeight }, viewport: { width: window.innerWidth, height: window.innerHeight }, obstacles, browser: true }).card;
      setPosition((old) => old?.top === next.top && old.right === next.right && old.maxHeight === next.maxHeight ? old : next);
    };
    let stopObserving = () => {};
    const refresh = () => {
      stopObserving();
      stopObserving = observeResize([column, ...(widthProbe.current ? [widthProbe.current] : []), ...column.querySelectorAll("[data-chat-header], [data-thread-details-card], [data-preview-mini-player]")], measure);
      measure();
    };
    const changes = new MutationObserver(refresh);
    changes.observe(document.body, { childList: true, subtree: true });
    const moves = new MutationObserver(measure);
    moves.observe(column, { attributes: true, subtree: true, attributeFilter: ["style"] });
    refresh();
    window.addEventListener("resize", measure);
    window.addEventListener("scroll", measure, true);
    return () => { changes.disconnect(); moves.disconnect(); stopObserving(); window.removeEventListener("resize", measure); window.removeEventListener("scroll", measure, true); };
  }, [anchorKey, revealed, setNarrow]);
  return <><span ref={probe} style={{ display: "contents" }} /><span ref={widthProbe} aria-hidden="true" className="pointer-events-none invisible fixed top-0 left-0 h-0" style={{ position: "fixed", visibility: "hidden", pointerEvents: "none", height: 0, width: "var(--chat-content-max-width, 700px)" }} /><div data-agent-screen-stack-position="" hidden={!position || dockedHidden} style={{ position: "fixed", top: position?.top, right: position?.right, maxHeight: position?.maxHeight, zIndex: 40, display: position && !dockedHidden ? "flex" : "none", flexDirection: "column", minHeight: 0, pointerEvents: "none" }}>{children}</div></>;
}
