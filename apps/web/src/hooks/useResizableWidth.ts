import * as Schema from "effect/Schema";
import { type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent, useLayoutEffect, useState } from "react";

import { getLocalStorageItem, setLocalStorageItem } from "./useLocalStorage";
import { useResizeDrag } from "./useResizeDrag";
import { useStableCallback } from "./useStableCallback";

const WidthSchema = Schema.Finite;
/** GOAT 2 (owner 2026-12-12): the handle's keyboard steps, as the bot panel and split pane handles move. */
const KEY_STEP = 16;
const KEY_STEP_LARGE = 64;

/** The host must size itself from this custom property. */
export const RESIZABLE_WIDTH_PROPERTY = "--resizable-width";

// GOAT: a host its container caps (max-width, min()) shows less than the stored width.
function renderedWidth(host: HTMLElement | null): number | null {
  const width = host?.getBoundingClientRect().width ?? 0;
  return width > 0 ? Math.round(width) : null;
}

export interface UseResizableWidthOptions {
  readonly storageKey: string;
  readonly defaultWidth: number;
  readonly minWidth: number;
  readonly maxWidth: number;
  readonly edge: "left" | "right";
}

export interface ResizableWidthHandlers {
  readonly ref: (node: HTMLElement | null) => (() => void) | undefined;
  readonly onPointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onPointerMove: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onPointerUp: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onPointerCancel: (event: ReactPointerEvent<HTMLElement>) => void;
  readonly onLostPointerCapture: (event: ReactPointerEvent<HTMLElement>) => void;
  /** Arrow keys step the width (Shift for larger steps), Home and End go to the bounds, Enter to the default. */
  readonly onKeyDown: (event: ReactKeyboardEvent<HTMLElement>) => void;
  /** Back to the default width. */
  readonly onDoubleClick: () => void;
  readonly tabIndex: 0;
  readonly "aria-valuenow": number;
  readonly "aria-valuemin": number;
  readonly "aria-valuemax": number;
}

/** Persist on drag end to avoid a storage write on every animation frame. */
export function useResizableWidth(options: UseResizableWidthOptions): {
  readonly width: number;
  readonly handlers: ResizableWidthHandlers;
} {
  const { storageKey, defaultWidth, minWidth, maxWidth, edge } = options;

  const clamp = (value: number): number => {
    if (!Number.isFinite(value)) return defaultWidth;
    return Math.max(minWidth, Math.min(maxWidth, value));
  };

  const readWidth = () => {
    if (typeof window === "undefined") return defaultWidth;
    try {
      const stored = getLocalStorageItem(storageKey, WidthSchema);
      return clamp(stored ?? defaultWidth);
    } catch (error) {
      console.error("Could not read persisted panel width.", error);
      return defaultWidth;
    }
  };
  const [widthState, setWidthState] = useState(() => ({ storageKey, width: readWidth() }));
  if (widthState.storageKey !== storageKey) {
    setWidthState({ storageKey, width: readWidth() });
  }

  const clampedWidth = clamp(widthState.width);
  const restoreWidth = useStableCallback((host: HTMLElement | null) => {
    host?.style.setProperty(RESIZABLE_WIDTH_PROPERTY, `${clampedWidth}px`);
  });

  const drag = useResizeDrag<HTMLElement>((event) => {
    const host = event.currentTarget.parentElement;
    // Disable drag transitions through transition-property; the host renders transition-duration.
    host?.style.setProperty("transition-property", "none");
    // The drag commits to the key and width it started from, even if the panel
    // switches keys before the pointer is released.
    const startStorageKey = storageKey;
    const startWidth = Math.min(clampedWidth, renderedWidth(host) ?? clampedWidth);
    let shownWidth: number | null = null;
    return {
      width: startWidth,
      edge,
      bounds: { min: minWidth, max: maxWidth },
      resize(nextWidth) {
        host?.style.setProperty(RESIZABLE_WIDTH_PROPERTY, `${nextWidth}px`);
        return nextWidth;
      },
      finish(finalWidth, moved) {
        if (!moved) {
          restoreWidth(host);
          return;
        }
        const savedWidth = Math.min(finalWidth, shownWidth ?? finalWidth);
        setWidthState({ storageKey: startStorageKey, width: savedWidth });
        try {
          setLocalStorageItem(startStorageKey, savedWidth, WidthSchema);
        } catch (error) {
          console.error("Could not persist panel width.", error);
        }
      },
      cleanup(committed) {
        // Read while transitions are still off: a read after would see where the animation starts.
        if (committed) shownWidth = renderedWidth(host);
        host?.style.removeProperty("transition-property");
        if (!committed) restoreWidth(host);
      },
    };
  });

  // Bounds can change mid-drag (sidebar opens, window narrows), and the render
  // that carries them rewrites the committed width, so re-apply the live pointer position.
  const { refresh } = drag;
  useLayoutEffect(() => refresh({ min: minWidth, max: maxWidth }), [refresh, minWidth, maxWidth]);

  // GOAT 2: a keyboard step or a reset commits at once, as a drag's end does.
  const commit = (next: number) => {
    const value = Math.round(clamp(next));
    setWidthState({ storageKey, width: value });
    try {
      setLocalStorageItem(storageKey, value, WidthSchema);
    } catch (error) {
      console.error("Could not persist panel width.", error);
    }
  };
  const onKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (event.nativeEvent.isComposing) return;
    const step = event.shiftKey ? KEY_STEP_LARGE : KEY_STEP;
    // The handle on a panel's left edge widens it to the left; on a right edge, to the right.
    const grow = edge === "left" ? "ArrowLeft" : "ArrowRight";
    const shrink = edge === "left" ? "ArrowRight" : "ArrowLeft";
    const next = event.key === grow ? clampedWidth + step : event.key === shrink ? clampedWidth - step
      : event.key === "Home" ? minWidth : event.key === "End" ? maxWidth : event.key === "Enter" ? defaultWidth : null;
    if (next === null) return;
    event.preventDefault();
    event.stopPropagation();
    commit(next);
  };

  return {
    width: clampedWidth,
    handlers: {
      ref: drag.ref,
      onPointerDown: drag.onPointerDown,
      onPointerMove: drag.onPointerMove,
      onPointerUp: drag.onPointerUp,
      onPointerCancel: drag.onPointerCancel,
      onLostPointerCapture: drag.onLostPointerCapture,
      onKeyDown,
      onDoubleClick: () => commit(defaultWidth),
      tabIndex: 0,
      "aria-valuenow": Math.round(clampedWidth),
      "aria-valuemin": minWidth,
      "aria-valuemax": Math.round(Math.max(minWidth, maxWidth)),
    },
  };
}
