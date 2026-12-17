import { createContext, use, useLayoutEffect } from "react";

import type { AdaptiveViewport, FoldWorkspaceBand, Rect } from "../lib/adaptive-viewport";

/**
 * The adaptive layout's contexts and hooks, apart from the provider so that consumers (Live, the
 * root stack, the workspace) do not import the native observers. AdaptiveLayoutProvider fills them.
 */
export const AdaptiveViewportContext = createContext<AdaptiveViewport | null>(null);
export const DetailFrameContext = createContext<Rect | null>(null);
export const RegisterDetailFrameContext = createContext<((frame: Rect) => () => void) | null>(null);
/**
 * The half of a horizontal fold the Android workspace laid its content into, or null. A composer
 * that sticks to the keyboard reads it so it only lifts by the keyboard reaching above that half.
 */
export const WorkspaceFoldBandContext = createContext<FoldWorkspaceBand | null>(null);

/** The window's adaptive viewport, or null outside AdaptiveLayoutProvider (isolated tests). */
export function useAdaptiveViewport(): AdaptiveViewport | null {
  return use(AdaptiveViewportContext);
}

/** The window's adaptive viewport for code that always renders under AdaptiveLayoutProvider. */
export function useRequiredAdaptiveViewport(): AdaptiveViewport {
  const viewport = use(AdaptiveViewportContext);
  if (!viewport) throw new Error("useRequiredAdaptiveViewport must render under AdaptiveLayoutProvider.");
  return viewport;
}

/** The active detail's rectangle in window coordinates, once the workspace has laid it out. */
export function useWindowDetailFrame(): Rect | null {
  return use(DetailFrameContext);
}

/**
 * Publishes the active detail's rectangle for window-level overlays. Only geometry crosses this
 * boundary: no route, draft or connection. A late cleanup from an older registration is ignored.
 */
export function useRegisterDetailFrame(frame: Rect | null) {
  const register = use(RegisterDetailFrameContext);
  const x = frame?.x;
  const y = frame?.y;
  const width = frame?.width;
  const height = frame?.height;
  useLayoutEffect(() => {
    if (!register || x === undefined || y === undefined || width === undefined || height === undefined) return;
    return register({ x, y, width, height });
  }, [register, x, y, width, height]);
}
