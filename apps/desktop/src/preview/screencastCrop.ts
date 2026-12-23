// Cutting an automation screenshot to a region of the page, and saying where the cut lies.
//
// The picture is resized after the cut, so the origin is reported in the delivered picture's pixels: the size the whole
// capture would have at that scale, and the cut's first pixel in it. The host maps a pixel of the cut back with them.

export interface CapturedImage {
  toPNG(): Uint8Array;
  isEmpty?(): boolean;
  toJPEG?(quality: number): Uint8Array;
  crop?(rect: { x: number; y: number; width: number; height: number }): CapturedImage;
  getSize?(scaleFactor?: number): { width: number; height: number };
  resize?(options: { width?: number; height?: number; quality?: "good" | "better" | "best" }): CapturedImage;
}

export interface CaptureRegion {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface CaptureViewport {
  readonly offsetX: number;
  readonly offsetY: number;
  readonly scale: number;
  readonly width: number;
  readonly height: number;
}

/** Where a cut lies in the whole capture, both counted in the delivered picture's pixels. */
export interface CaptureSource {
  readonly width: number;
  readonly height: number;
  readonly cssWidth: number;
  readonly cssHeight: number;
  readonly cropX: number;
  readonly cropY: number;
}

export interface CroppedCapture {
  readonly image: CapturedImage;
  readonly cssWidth: number;
  readonly cssHeight: number;
  /** The cut's place once the delivered picture's size is known. */
  readonly source: (delivered: { readonly width: number; readonly height: number }) => CaptureSource | undefined;
}

/** The viewport the capture shows when the page is pinch zoomed. */
export function zoomedViewport(viewport: CaptureViewport | undefined): CaptureViewport | undefined {
  return viewport && viewport.scale > 0 && viewport.scale !== 1 && viewport.width > 0 && viewport.height > 0 ? viewport : undefined;
}

export function cropToRegion(
  image: CapturedImage,
  region: CaptureRegion,
  css: { readonly width: number; readonly height: number },
  viewport: CaptureViewport | undefined,
): CroppedCapture {
  const dip = image.getSize?.();
  const raw = image.getSize?.(1) ?? dip;
  const zoomed = zoomedViewport(viewport);
  const physical = dip !== undefined && raw !== undefined && dip.width === raw.width && css.width > 0 && raw.width > css.width * 1.1;
  const scaleX = zoomed && dip && dip.width > 0 ? dip.width / zoomed.width : physical && raw ? raw.width / css.width : 1;
  const scaleY =
    zoomed && dip && dip.height > 0 ? dip.height / zoomed.height : physical && raw && css.height > 0 ? raw.height / css.height : physical ? scaleX : 1;
  const left = region.x - (zoomed?.offsetX ?? 0);
  const top = region.y - (zoomed?.offsetY ?? 0);
  const bounds = {
    width: dip && dip.width > 0 ? dip.width : undefined,
    height: dip && dip.height > 0 ? dip.height : undefined,
  };
  const start = (at: number, scale: number, limit: number | undefined) =>
    Math.min(Math.max(0, Math.round(at * scale)), limit === undefined ? Number.POSITIVE_INFINITY : Math.max(0, limit - 1));
  // A region that starts left of or above the picture loses the part outside it.
  const length = (at: number, size: number, scale: number, from: number, limit: number | undefined) =>
    Math.max(1, Math.min(Math.round((size + Math.min(0, at)) * scale), limit === undefined ? Number.POSITIVE_INFINITY : limit - from));
  const x = start(left, scaleX, bounds.width);
  const y = start(top, scaleY, bounds.height);
  const rect = {
    x,
    y,
    width: length(left, region.width, scaleX, x, bounds.width),
    height: length(top, region.height, scaleY, y, bounds.height),
  };
  if (!image.crop) return { image, cssWidth: css.width, cssHeight: css.height, source: () => undefined };
  return {
    image: image.crop(rect),
    cssWidth: Math.max(1, Math.round(rect.width / scaleX)),
    cssHeight: Math.max(1, Math.round(rect.height / scaleY)),
    source: (delivered) =>
      bounds.width === undefined || bounds.height === undefined || css.width <= 0 || css.height <= 0
        ? undefined
        : {
            width: (bounds.width * delivered.width) / rect.width,
            height: (bounds.height * delivered.height) / rect.height,
            cssWidth: css.width,
            cssHeight: css.height,
            cropX: (rect.x * delivered.width) / rect.width,
            cropY: (rect.y * delivered.height) / rect.height,
          },
  };
}
