// GOAT 2 seam (G23 Item B / Issue #1): vertical resize handle for the second sidebar (Threads, Bots, Settings).
// Powered by verbatim-lifted v1 hooks/useResizeDrag.ts: mutates `--goat2-sidebar-width` at 60fps via rAF with zero
// React re-render thrash during pointer drag, committing final clamped width to React state & localStorage on pointer-up.
import { useState, type KeyboardEvent } from "react";
import { useResizeDrag } from "../hooks/useResizeDrag.ts";
import { useWebT } from "../i18n/index.ts";
import { HintTooltip } from "../HintTooltip.tsx";

const KEYBOARD_STEP_PX = 16;
/** The band to grab (DESIGN.md §8.2) and the line that shows on its sidebar edge. */
const HANDLE_WIDTH = 10;
const HAIRLINE_WIDTH = 1.5;

export interface SidebarResizeHandleProps {
  readonly width: number;
  readonly minWidth: number;
  readonly maxWidth: number;
  readonly onCommitWidth: (width: number) => void;
  readonly onReset: () => void;
  /** Optional element receiving `--goat2-sidebar-width` during drag; defaults to closest `[data-shell-root]` / `[data-frame]`. */
  readonly cssVarTarget?: HTMLElement | null;
}

function resolveCssVarTarget(handle: HTMLElement, explicit?: HTMLElement | null): HTMLElement {
  if (explicit) return explicit;
  return (
    handle.closest<HTMLElement>("[data-thread-frame]") ??
    handle.closest<HTMLElement>("[data-shell-root]") ??
    handle.closest<HTMLElement>("[data-frame]") ??
    document.documentElement
  );
}

function resolveAdjacentMainWell(handle: HTMLElement): HTMLElement | null {
  const frame = handle.closest<HTMLElement>("[data-card]") ?? handle.closest<HTMLElement>("[data-frame]");
  return frame?.querySelector<HTMLElement>("[data-main-well]") ?? null;
}

function clearAdjacentMainWellEdge(well: HTMLElement | null): void {
  if (!well) return;
  well.removeAttribute("data-edge-hover");
  well.removeAttribute("data-edge-dragging");
  well.removeAttribute("data-edge-focus");
}

function setAdjacentMainWellHover(handle: HTMLElement, active: boolean): void {
  const well = resolveAdjacentMainWell(handle);
  if (!well) return;
  if (active) {
    well.setAttribute("data-edge-hover", "true");
  } else if (handle.getAttribute("data-dragging") !== "true") {
    well.removeAttribute("data-edge-hover");
  }
}

function setAdjacentMainWellDragging(handle: HTMLElement, dragging: boolean): void {
  const well = resolveAdjacentMainWell(handle);
  if (!well) return;
  if (dragging) {
    well.setAttribute("data-edge-dragging", "true");
  } else {
    well.removeAttribute("data-edge-dragging");
  }
}

function setAdjacentMainWellFocus(handle: HTMLElement, focused: boolean): void {
  const well = resolveAdjacentMainWell(handle);
  if (!well) return;
  if (focused && handle.matches(":focus-visible")) {
    well.setAttribute("data-edge-focus", "true");
  } else {
    well.removeAttribute("data-edge-focus");
  }
}

export function SidebarResizeHandle({
  width,
  minWidth,
  maxWidth,
  onCommitWidth,
  onReset,
  cssVarTarget,
}: SidebarResizeHandleProps) {
  const t = useWebT();
  const { ref: dragRef, onPointerDown, onPointerMove, onPointerUp, onPointerCancel, onLostPointerCapture } = useResizeDrag<HTMLDivElement>((event) => {
    const handleEl = event.currentTarget;
    const target = resolveCssVarTarget(handleEl, cssVarTarget);
    const startWidth = Math.round(width);
    handleEl.setAttribute("data-dragging", "true");
    setAdjacentMainWellHover(handleEl, true);
    setAdjacentMainWellDragging(handleEl, true);
    return {
      width: startWidth,
      edge: "right",
      bounds: { min: minWidth, max: maxWidth },
      resize(nextWidth) {
        const rounded = Math.round(nextWidth);
        target.style.setProperty("--goat2-sidebar-width", `${rounded}px`);
        handleEl.setAttribute("aria-valuenow", String(rounded));
        return rounded;
      },
      cleanup(committed) {
        handleEl.removeAttribute("data-dragging");
        setAdjacentMainWellDragging(handleEl, false);
        if (!handleEl.matches(":hover")) {
          setAdjacentMainWellHover(handleEl, false);
        }
        setAdjacentMainWellFocus(handleEl, document.activeElement === handleEl);
        if (!committed) {
          target.style.setProperty("--goat2-sidebar-width", `${startWidth}px`);
          handleEl.setAttribute("aria-valuenow", String(startWidth));
        }
      },
      finish(finalWidth, moved) {
        if (moved) {
          const rounded = Math.round(finalWidth);
          target.style.setProperty("--goat2-sidebar-width", `${rounded}px`);
          onCommitWidth(rounded);
        }
      },
    };
  });

  // Created once: a new ref callback would run the old one's cleanup on re-render, abandoning a live drag
  // or stripping focus/hover highlight during keyboard resize (mirrors components/ui/sidebar.tsx:565-577).
  const [attachHandle] = useState(() => (node: HTMLDivElement | null) => {
    const releaseDrag = dragRef(node);
    if (!node) return releaseDrag;
    const well = resolveAdjacentMainWell(node);
    return () => {
      releaseDrag?.();
      clearAdjacentMainWellEdge(well);
    };
  });

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
      if (event.key === "ArrowLeft") {
        event.preventDefault();
        onCommitWidth(Math.max(minWidth, Math.round(width) - KEYBOARD_STEP_PX));
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        onCommitWidth(Math.min(maxWidth, Math.round(width) + KEYBOARD_STEP_PX));
      } else if (event.key === "Home") {
        event.preventDefault();
        onReset();
      }
    };

  return (
    <HintTooltip label={t("sidebar.resize.title")} side="right" describe>
      <div
        ref={attachHandle}
        role="separator"
        aria-orientation="vertical"
        aria-label={t("sidebar.resize.aria")}
        aria-valuenow={Math.round(width)}
        aria-valuemin={Math.round(minWidth)}
        aria-valuemax={Math.round(maxWidth)}
        tabIndex={0}
        data-sidebar-resize-handle=""
        data-resize-handle="vertical"
        onPointerEnter={(event) => setAdjacentMainWellHover(event.currentTarget, true)}
        onPointerLeave={(event) => setAdjacentMainWellHover(event.currentTarget, false)}
        onMouseEnter={(event) => setAdjacentMainWellHover(event.currentTarget, true)}
        onMouseLeave={(event) => setAdjacentMainWellHover(event.currentTarget, false)}
        onFocus={(event) => {
          setAdjacentMainWellHover(event.currentTarget, true);
          setAdjacentMainWellFocus(event.currentTarget, true);
        }}
        onBlur={(event) => {
          setAdjacentMainWellFocus(event.currentTarget, false);
          if (!event.currentTarget.matches(":hover")) {
            setAdjacentMainWellHover(event.currentTarget, false);
          }
        }}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerCancel}
        onLostPointerCapture={onLostPointerCapture}
        onDoubleClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          onReset();
        }}
        onKeyDown={handleKeyDown}
        style={{
          bottom: "var(--sidebar-resize-bottom, 14px)",
          boxSizing: "border-box",
          cursor: "col-resize",
          position: "absolute",
          // Beside the sidebar, never over it: the thread list's scroll bar runs along this edge.
          right: -HANDLE_WIDTH,
          top: "var(--sidebar-resize-top, 14px)",
          touchAction: "none",
          width: HANDLE_WIDTH,
          zIndex: 25,
        }}
      >
        <span
          aria-hidden="true"
          data-sidebar-resize-hairline=""
          style={{
            bottom: 0,
            left: -HAIRLINE_WIDTH / 2,
            pointerEvents: "none",
            position: "absolute",
            top: 0,
            width: HAIRLINE_WIDTH,
          }}
        />
      </div>
    </HintTooltip>
  );
}
