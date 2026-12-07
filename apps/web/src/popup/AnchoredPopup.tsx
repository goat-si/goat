// One popup layer for GOAT 2's own popups (gap G33). Lifted v1 popups (base-ui Popover/Menu/Tooltip) portal into the
// single [data-v1][data-v1-portal] root (seam/base-ui/portalRoot.ts, z-index 1000, viewport-sized, no pointer of its
// own); an anchored GOAT 2 popup used to render in place instead (position absolute inside the composer), so the chat
// column's overflow: clip cut it off in a narrow column and the thread sidebar painted over it. This renders it into the
// same root, placed against its anchor in viewport coordinates, and keeps it inside the window horizontally (v1's
// collision padding, ui/popover.tsx collisionPadding 8).
import { useLayoutEffect, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { observeResize } from "../v1/lib/observeResize";
import { GOAT2_POPUP_TEXT, popupRoot } from "./popupRoot.ts";
import "./popupPolish.css";

const VIEWPORT_MARGIN = 8;

export interface AnchoredPopupPlacement {
  /** Above or below the anchor, `gap` px from its near edge. */
  readonly side: "top" | "bottom";
  /** "end": right edges line up; "start": left edges line up. */
  readonly align: "start" | "end";
  readonly gap: number;
}

interface Position { readonly left: number; readonly top?: number; readonly bottom?: number }

function place(anchor: DOMRect, popupWidth: number, placement: AnchoredPopupPlacement): Position {
  const viewportWidth = document.documentElement.clientWidth;
  const wanted = placement.align === "end" ? anchor.right - popupWidth : anchor.left;
  const left = Math.max(VIEWPORT_MARGIN, Math.min(wanted, viewportWidth - VIEWPORT_MARGIN - popupWidth));
  return placement.side === "top"
    ? { left, bottom: window.innerHeight - (anchor.top - placement.gap) }
    : { left, top: anchor.bottom + placement.gap };
}

export function AnchoredPopup({ anchor, popupRef, placement, zIndex, children, ...rest }: {
  readonly anchor: RefObject<HTMLElement | null>;
  /** The popup's own element (outside-click checks must count it as inside). */
  readonly popupRef?: RefObject<HTMLDivElement | null> | undefined;
  readonly placement: AnchoredPopupPlacement;
  readonly zIndex?: number | undefined;
  readonly children: ReactNode;
} & Record<`data-${string}`, string | undefined>) {
  const [node, setNode] = useState<HTMLDivElement | null>(null);
  const [position, setPosition] = useState<Position | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Follows the anchor in viewport coordinates while the popup is open.
  useLayoutEffect(() => {
    if (!node) return;
    const update = () => {
      const target = anchor.current;
      if (!target) return;
      const next = place(target.getBoundingClientRect(), node.offsetWidth, placement);
      setPosition((prev) => prev && prev.left === next.left && prev.top === next.top && prev.bottom === next.bottom ? prev : next);
    };
    update();
    // Size changes of either box move the popup (the shared observer, ratchet goat/no-raw-resize-observer); window resize
    // and scroll below cover the anchor moving.
    const stopObserving = observeResize(anchor.current ? [node, anchor.current] : [node], update);
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => { stopObserving(); window.removeEventListener("resize", update); window.removeEventListener("scroll", update, true); };
  }, [node, anchor, placement.side, placement.align, placement.gap]);
  const style: CSSProperties = {
    ...GOAT2_POPUP_TEXT,
    position: "absolute",
    zIndex: zIndex ?? 50,
    left: position?.left ?? 0,
    ...(position?.top !== undefined ? { top: position.top } : {}),
    ...(position?.bottom !== undefined ? { bottom: position.bottom } : {}),
    // Placed in layout effects (the ref callback and the measurement both run before paint), so the first painted frame
    // is already in place. Never hidden while measuring: a hidden element cannot take focus, and the model picker's search
    // field focuses itself on mount.
  };
  return createPortal(
    <div {...rest} data-goat2-popup="" data-goat2-popup-side={placement.side} ref={(el) => { setNode(el); if (popupRef) popupRef.current = el; }} style={style}>{children}</div>,
    popupRoot(),
  );
}
