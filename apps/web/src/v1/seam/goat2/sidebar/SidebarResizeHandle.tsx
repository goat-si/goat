// GOAT 2 seam (G23 Item B / Issue #1): vertical resize handle for the second sidebar (Threads, Bots, Settings).
// Powered by verbatim-lifted v1 hooks/useResizeDrag.ts: mutates `--goat2-sidebar-width` at 60fps via rAF with zero
// React re-render thrash during pointer drag, committing final clamped width to React state & localStorage on pointer-up.
import { useCallback, type KeyboardEvent } from "react";
import { useResizeDrag } from "../../../hooks/useResizeDrag.ts";
import { useWebT } from "../../../../i18n/index.ts";
import { HintTooltip } from "../HintTooltip.tsx";

const KEYBOARD_STEP_PX = 16;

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

function setAdjacentMainWellHover(handle: HTMLElement, active: boolean): void {
  const well = resolveAdjacentMainWell(handle);
  if (!well) return;
  if (active) {
    well.setAttribute("data-edge-hover", "true");
  } else if (handle.getAttribute("data-dragging") !== "true") {
    well.removeAttribute("data-edge-hover");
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
        if (!handleEl.matches(":hover") && document.activeElement !== handleEl) {
          setAdjacentMainWellHover(handleEl, false);
        }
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

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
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
    },
    [maxWidth, minWidth, onCommitWidth, onReset, width],
  );

  return (
    <HintTooltip label={t("sidebar.resize.title")} side="right" describe>
      <div
        ref={dragRef}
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
        onFocus={(event) => setAdjacentMainWellHover(event.currentTarget, true)}
        onBlur={(event) => setAdjacentMainWellHover(event.currentTarget, false)}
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
          right: -5,
          top: "var(--sidebar-resize-top, 14px)",
          touchAction: "none",
          width: 10,
          zIndex: 25,
        }}
      >
        <span
          aria-hidden="true"
          data-sidebar-resize-hairline=""
          data-resize-rail=""
          style={{
            bottom: 0,
            left: 4.25,
            pointerEvents: "none",
            position: "absolute",
            top: 0,
            width: 1.5,
          }}
        />
      </div>
    </HintTooltip>
  );
}
