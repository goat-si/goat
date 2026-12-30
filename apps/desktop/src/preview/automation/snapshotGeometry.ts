// Convert DOMSnapshot layout pixels to CSS pixels once so boxes and scroll offsets match input coordinates.
import type { ScrollOffset } from "./Observation.ts";
import type { DomSnapshot } from "./ObservationDraftBuilder.ts";

export const finiteOr0 = (value: unknown): number => (typeof value === "number" && Number.isFinite(value) ? value : 0);

// Use CDP metrics because the page can redefine devicePixelRatio. The longest axis minimizes rounding error.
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

export const rootScrollOf = (snapshot: DomSnapshot): ScrollOffset => ({
  x: finiteOr0(snapshot.documents[0]?.scrollOffsetX),
  y: finiteOr0(snapshot.documents[0]?.scrollOffsetY),
});
