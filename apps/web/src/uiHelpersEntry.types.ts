// The typed contract of uiHelpersEntry.ts, the small lifted DOM helpers GOAT 2 code uses outside the surfaces barrel
// (PART_HOT W4 §6 W1): batched resize observation, pausing off-screen animations, the preview action bus and preview
// focus. uiHelpersEntry.ts implements these declarations from lib/observeResize, lib/visibleAnimation,
// components/preview/previewActionBus and lib/previewFocus. Declarations only.

export type ResizeCallback = (entries: readonly ResizeObserverEntry[]) => void;
/** Observes one or more elements; callbacks of one frame run together in flushSync before paint. Returns the unsubscribe. */
export declare function observeResize(elements: Element | readonly Element[], callback: ResizeCallback): () => void;

/** Pauses the element's CSS animation (--visible-animation-state) while it is off screen, hidden or reduced motion is on.
 * Returns the cleanup, or undefined for a null element or without IntersectionObserver. */
export declare function observeVisibleAnimation(element: HTMLElement | SVGElement | null): (() => void) | undefined;

export type PreviewAction = "toggle-panel" | "refresh" | "hard-reload" | "back" | "forward" | "focus-url" | "find" | "zoom-in" | "zoom-out" | "reset-zoom";
/** Sends an action to the open preview panel. */
export declare function dispatchPreviewAction(action: PreviewAction): void;

/** True when focus is in a browser surface of the preview panel (narrower than any preview panel focus). */
export declare function isBrowserSurfaceFocused(): boolean;
