// Adapted from GOAT 1 PreviewSessionStackSurface.tsx @916b5ccc1b2: position the floating stack under its header control.
import { createContext, type CSSProperties, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { observeResize } from "../lib/observeResize.ts";
import { AGENT_CARD_WIDTH_PX, AGENT_STACK_HEIGHT_VAR, agentCardFits, placeAgentColumn } from "./agentCardsPlacement.ts";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";

/** Remeasure the webview over its card even when moving the stack changes no dimensions. */
export const AgentStackLayoutContext = createContext("");

const DEFAULT_CHAT_CONTENT_WIDTH_PX = 700;
const STANDALONE_NARROW_VIEWPORT_PX = 640;

function readChatContentWidthPx(column: Element, paneWidth: number): number {
  if (typeof window === "undefined" || typeof window.getComputedStyle !== "function") {
    return DEFAULT_CHAT_CONTENT_WIDTH_PX;
  }
  const raw = window.getComputedStyle(column).getPropertyValue("--chat-content-max-width").trim();
  if (!raw) return DEFAULT_CHAT_CONTENT_WIDTH_PX;
  if (raw.endsWith("%")) {
    const pct = Number.parseFloat(raw);
    return Number.isFinite(pct) && pct > 0 ? (paneWidth * pct) / 100 : DEFAULT_CHAT_CONTENT_WIDTH_PX;
  }
  if (raw.endsWith("rem")) {
    const rem = Number.parseFloat(raw);
    const rootFontSize = Number.parseFloat(window.getComputedStyle(document.documentElement).fontSize) || 16;
    return Number.isFinite(rem) && rem > 0 ? rem * rootFontSize : DEFAULT_CHAT_CONTENT_WIDTH_PX;
  }
  const px = Number.parseFloat(raw);
  return Number.isFinite(px) && px > 0 ? px : DEFAULT_CHAT_CONTENT_WIDTH_PX;
}

export function PreviewSessionStackSurface({
  children,
  anchorKey,
  dockedHidden = false,
  allowNarrow = false,
  columnWidth = AGENT_CARD_WIDTH_PX,
}: {
  readonly children: ReactNode;
  readonly anchorKey?: string | undefined;
  readonly dockedHidden?: boolean;
  readonly allowNarrow?: boolean;
  /** The widest card the stack may hold now. */
  readonly columnWidth?: number;
}) {
  const probe = useRef<HTMLSpanElement | null>(null);
  const [position, setPosition] = useState<{ top: number; right: number; maxHeight: number } | null>(null);
  const [narrow, setNarrow] = useState(false);
  // ratchet-allow react-effect-hooks -- Observe the header control and viewport to anchor a floating surface.
  useLayoutEffect(() => {
    const applyNarrow = (nextNarrow: boolean) => {
      setNarrow((old) => (old === nextNarrow ? old : nextNarrow));
      usePreviewSessionStack.getState().setNarrow(nextNarrow);
    };
    const column = probe.current?.closest("[data-chat-column]");
    if (!column) {
      const measureStandalone = () => {
        const nextNarrow = window.innerWidth > 0 && window.innerWidth < STANDALONE_NARROW_VIEWPORT_PX;
        applyNarrow(nextNarrow);
        setPosition((old) =>
          old?.top === 56 && old.right === 12 && old.maxHeight === Math.max(0, window.innerHeight - 68)
            ? old
            : { top: 56, right: 12, maxHeight: Math.max(0, window.innerHeight - 68) },
        );
      };
      measureStandalone();
      window.addEventListener("resize", measureStandalone);
      return () => {
        window.removeEventListener("resize", measureStandalone);
        usePreviewSessionStack.getState().setNarrow(false);
      };
    }
    const measure = () => {
      const header = column.querySelector<HTMLElement>("[data-chat-header]");
      if (!header) return;
      const rect = header.getBoundingClientRect();
      const paneWidth = rect.right - rect.left;
      const contentWidth = readChatContentWidthPx(column, paneWidth);
      const nextNarrow = paneWidth > 0 && !agentCardFits(paneWidth, contentWidth);
      applyNarrow(nextNarrow);
      const obstacles = [...document.querySelectorAll<HTMLElement>("[data-thread-details-card]")].map((element) => element.getBoundingClientRect()).filter((box) => box.width > 0 && box.height > 0);
      const area = column.querySelector<HTMLElement>("[data-chat-composer-area]");
      const lane = area?.querySelector<HTMLElement>("[data-chat-composer-stack]")?.getBoundingClientRect();
      const areaBox = area?.getBoundingClientRect();
      const composer = areaBox && areaBox.height > 0 ? { left: (lane ?? areaBox).left, right: (lane ?? areaBox).right, top: areaBox.top, bottom: areaBox.bottom } : null;
      const columnBox = column.getBoundingClientRect();
      const next = placeAgentColumn({
        pane: { left: rect.left, right: rect.right, top: rect.bottom, bottom: columnBox.height > 0 ? columnBox.bottom : window.innerHeight },
        viewport: { width: window.innerWidth, height: window.innerHeight },
        width: columnWidth,
        obstacles,
        composer,
      });
      setPosition((old) => old?.top === next.top && old.right === next.right && old.maxHeight === next.maxHeight ? old : next);
    };
    let stopObserving = () => {};
    let lastTargets: Element[] = [];
    const moves = new MutationObserver(measure);
    const refresh = () => {
      const obstacles = [...document.querySelectorAll("[data-thread-details-card]")];
      const targetSet = new Set<Element>([column, ...column.querySelectorAll("[data-chat-header]")]);
      const composerArea = column.querySelector("[data-chat-composer-area]");
      if (composerArea) {
        targetSet.add(composerArea);
        // The timeline above gives up height whenever the composer moves, also when the composer keeps its size.
        if (composerArea.previousElementSibling) targetSet.add(composerArea.previousElementSibling);
      }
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
    return () => {
      changes.disconnect();
      moves.disconnect();
      stopObserving();
      window.removeEventListener("resize", measure);
      window.removeEventListener("scroll", measure, true);
      usePreviewSessionStack.getState().setNarrow(false);
    };
  }, [anchorKey, columnWidth]);
  const hiddenByNarrow = narrow && !allowNarrow;
  const effectiveHidden = !position || dockedHidden || hiddenByNarrow;
  const layoutVersion = !effectiveHidden ? `${position.top}|${position.right}|${position.maxHeight}` : "hidden";
  const stackStyle: CSSProperties & { [AGENT_STACK_HEIGHT_VAR]?: string } = {
    position: "fixed", top: position?.top, right: position?.right, maxHeight: position?.maxHeight,
    ...(position ? { [AGENT_STACK_HEIGHT_VAR]: `${position.maxHeight}px` } : {}),
    display: !effectiveHidden ? "flex" : "none", flexDirection: "column", minHeight: 0, pointerEvents: "none", zIndex: 40,
  };
  return <><span ref={probe} style={{ display: "contents" }} /><div data-agent-screen-stack-position="" data-agent-screen-stack-narrow={narrow ? "true" : undefined} hidden={effectiveHidden} style={stackStyle}><AgentStackLayoutContext value={layoutVersion}>{children}</AgentStackLayoutContext></div></>;
}
