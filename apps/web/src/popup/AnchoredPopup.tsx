// One popup layer for GOAT 2's own popups (gap G33). Lifted v1 popups (base-ui Popover/Menu/Tooltip) portal into the
// single [data-v1][data-v1-portal] root (seam/base-ui/portalRoot.ts, z-index 1000, viewport-sized, no pointer of its
// own); an anchored GOAT 2 popup used to render in place instead (position absolute inside the composer), so the chat
// column's overflow: clip cut it off in a narrow column and the thread sidebar painted over it. This renders it into the
// same root, placed against its anchor in viewport coordinates, and keeps it inside the window.
import { useLayoutEffect, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { observeResize } from "../uiHelpersEntry.ts";
import { GOAT2_POPUP_TEXT, popupRoot } from "./popupRoot.ts";
import "./popupPolish.css";

const VIEWPORT_MARGIN = 8;

export interface AnchoredPopupPlacement {
  /** Preferred side above or below the anchor, `gap` px from its near edge. */
  readonly side: "top" | "bottom";
  /** "end": right edges line up; "start": left edges line up. */
  readonly align: "start" | "end";
  readonly gap: number;
}

interface Position {
  readonly left: number;
  readonly side: AnchoredPopupPlacement["side"];
  readonly inset: number;
  readonly maxHeight: number;
  readonly scroll: boolean;
}

function place(anchor: DOMRect, node: HTMLElement, placement: AnchoredPopupPlacement): Position {
  const viewportWidth = document.documentElement.clientWidth;
  const popupWidth = node.offsetWidth;
  const wanted = placement.align === "end" ? anchor.right - popupWidth : anchor.left;
  const left = Math.max(VIEWPORT_MARGIN, Math.min(wanted, viewportWidth - VIEWPORT_MARGIN - popupWidth));

  const height = window.innerHeight;
  const room = {
    top: anchor.top - placement.gap - VIEWPORT_MARGIN,
    bottom: height - anchor.bottom - placement.gap - VIEWPORT_MARGIN,
  };
  // A previous cap can hide the full height when the anchor moves or the content grows.
  const popupHeight = Math.max(node.offsetHeight, node.scrollHeight);
  const preferred = placement.side;
  const opposite = preferred === "top" ? "bottom" : "top";
  const side = popupHeight > room[preferred] && room[opposite] > room[preferred] ? opposite : preferred;
  // An anchor can scroll out of view or span the entire window.
  const available = height - 2 * VIEWPORT_MARGIN;
  const maxHeight = Math.max(0, Math.min(available, room[side] > 0 ? room[side] : available));
  // On the smaller side let the content grow to its natural size: the observer
  // must be able to detect that it would fit better on the other side.
  const scroll = room[side] >= Math.max(room.top, room.bottom) && popupHeight >= Math.floor(maxHeight);
  return { left, side, inset: height - VIEWPORT_MARGIN - maxHeight, maxHeight, scroll };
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
      const next = place(target.getBoundingClientRect(), node, placement);
      setPosition((prev) => prev && prev.left === next.left && prev.side === next.side && prev.inset === next.inset
        && prev.maxHeight === next.maxHeight && prev.scroll === next.scroll ? prev : next);
    };
    update();
    // A capped wrapper can stay the same size while its contents grow or shrink.
    const targets = [node, ...node.children];
    if (anchor.current) targets.push(anchor.current);
    const stopObserving = observeResize(targets, update);
    window.addEventListener("resize", update);
    window.addEventListener("scroll", update, true);
    return () => { stopObserving(); window.removeEventListener("resize", update); window.removeEventListener("scroll", update, true); };
  }, [node, anchor, placement.side, placement.align, placement.gap]);
  const style: CSSProperties = {
    ...GOAT2_POPUP_TEXT,
    position: "absolute",
    zIndex: zIndex ?? 50,
    left: position?.left ?? 0,
    maxWidth: `calc(100% - ${2 * VIEWPORT_MARGIN}px)`,
    maxHeight: position?.maxHeight,
    overflow: position?.scroll ? "auto" : undefined,
    ...(position?.side === "top" ? { bottom: position.inset } : { top: position?.inset }),
    // Placed in layout effects (the ref callback and the measurement both run before paint), so the first painted frame
    // is already in place. Never hidden while measuring: a hidden element cannot take focus, and the model picker's search
    // field focuses itself on mount.
  };
  return createPortal(
    <div {...rest} data-goat2-popup="" data-goat2-popup-side={position?.side ?? placement.side}
      data-goat2-popup-constrained={position?.scroll ? "" : undefined}
      ref={(el) => { setNode(el); if (popupRef) popupRef.current = el; }} style={style}>
      {children}
    </div>,
    popupRoot(),
  );
}
