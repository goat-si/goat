// DOMSnapshot.captureSnapshot reports boxes and scroll offsets in layout pixels: CSS pixels times the display's scale and
// the page's zoom (Electron 45 probe: 2x on a Retina display). DOM.getBoxModel, the viewport and input coordinates are CSS
// pixels, so a snapshot is converted once, before anything reads it.
import type { ScrollOffset } from "./Observation.ts";
import type { DomSnapshot } from "./ObservationDraftBuilder.ts";

export const finiteOr0 = (value: unknown): number => (typeof value === "number" && Number.isFinite(value) ? value : 0);

/**
 * Layout pixels per CSS pixel, from Page.getLayoutMetrics (never from the page's own devicePixelRatio, which it can
 * redefine). Both sizes are whole pixels, so the longest one gives the most exact ratio.
 */
export const snapshotScaleOf = (metrics: unknown): number => {
  type Size = { readonly width?: unknown; readonly height?: unknown } | undefined;
  const { contentSize, cssContentSize } = (metrics ?? {}) as { readonly contentSize?: Size; readonly cssContentSize?: Size };
  const axis = finiteOr0(cssContentSize?.height) >= finiteOr0(cssContentSize?.width) ? "height" : "width";
  const css = finiteOr0(cssContentSize?.[axis]);
  const layout = finiteOr0(contentSize?.[axis]);
  return css > 0 && layout > 0 ? layout / css : 1;
};

export const snapshotInCssPixels = (snapshot: DomSnapshot, scale: number): DomSnapshot => {
  if (scale === 1 || !(scale > 0) || snapshot?.documents === undefined) return snapshot;
  return {
    ...snapshot,
    documents: snapshot.documents.map((doc) => ({
      ...doc,
      ...(doc.scrollOffsetX !== undefined ? { scrollOffsetX: doc.scrollOffsetX / scale } : {}),
      ...(doc.scrollOffsetY !== undefined ? { scrollOffsetY: doc.scrollOffsetY / scale } : {}),
      layout: { ...doc.layout, bounds: doc.layout.bounds.map((box) => box.map((value) => value / scale)) },
    })),
  };
};

/** How far the snapshot's root document was scrolled. */
export const rootScrollOf = (snapshot: DomSnapshot): ScrollOffset => ({
  x: finiteOr0(snapshot.documents[0]?.scrollOffsetX),
  y: finiteOr0(snapshot.documents[0]?.scrollOffsetY),
});
