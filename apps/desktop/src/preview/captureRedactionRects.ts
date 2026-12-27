// Where the boxes measured in the frames of a tab are on its picture (CaptureRedaction.ts redactPng).
import type { FrameRecord } from "./captureRedactionFrame.ts";
import type { CaptureRefusalDiagnostic, PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import type { RedactCssRect } from "./pngRedaction.ts";

/** Every box to paint, in the CSS pixels of the top frame's layout viewport. */
export const topViewportRects = (
  frames: ReadonlyMap<string, FrameRecord>,
  refuse: (rule: CaptureRefusalDiagnostic["rule"], message: string, frame: FrameRecord) => PreviewCaptureRedactionError,
): RedactCssRect[] => {
  const translated: RedactCssRect[] = [];
  for (const frame of frames.values()) {
    if (frame.state !== "verified" || frame.paintRects.length === 0) continue;
    if (frame.isTop) {
      for (const r of frame.paintRects) translated.push(r);
      continue;
    }
    if (!frame.ownerShown) continue;
    // Walk up the parent chain to translate child-frame CSS coords into top-frame viewport coords
    // and clip to each enclosing iframe content box; fail closed if any ancestor offset is missing.
    let offsetX = 0;
    let offsetY = 0;
    let scaleX = 1;
    let scaleY = 1;
    // How far the enclosing iframes moved together: every box inside grows by it on each side.
    let pad = 0;
    let clipX0 = -Infinity;
    let clipY0 = -Infinity;
    let clipX1 = Infinity;
    let clipY1 = Infinity;
    let cur: FrameRecord | undefined = frame;
    const seen = new Set<string>();
    while (cur && !cur.isTop) {
      if (seen.has(cur.frameId) || cur.parentId === undefined) {
        throw refuse("image_masking", `cannot resolve iframe offset chain for ${frame.frameId}`, frame);
      }
      seen.add(cur.frameId);
      const parent = frames.get(cur.parentId);
      const ownerBox = parent?.childFrameRects[cur.frameId];
      if (!parent || !ownerBox) {
        throw refuse("image_masking", `missing iframe offset for frame ${cur.frameId}`, frame);
      }
      const scale = cur.frameId in parent.childFrameScale ? parent.childFrameScale[cur.frameId] : { x: 1, y: 1 };
      // A turned, skewed or 3D iframe: where its boxes are drawn is not known.
      if (!scale) throw refuse("frame_transform", `no plain scale for frame ${cur.frameId}`, frame);
      offsetX = ownerBox.x + offsetX * scale.x;
      offsetY = ownerBox.y + offsetY * scale.y;
      scaleX *= scale.x;
      scaleY *= scale.y;
      pad = pad * Math.max(scale.x, scale.y) + (parent.childFramePad[cur.frameId] ?? 0);
      clipX0 = Math.max(ownerBox.x + clipX0 * scale.x, ownerBox.x);
      clipY0 = Math.max(ownerBox.y + clipY0 * scale.y, ownerBox.y);
      clipX1 = Math.min(ownerBox.x + clipX1 * scale.x, ownerBox.x + ownerBox.width);
      clipY1 = Math.min(ownerBox.y + clipY1 * scale.y, ownerBox.y + ownerBox.height);
      cur = parent;
    }
    for (const r of frame.paintRects) {
      const x0 = Math.max(r.x * scaleX + offsetX, clipX0) - pad;
      const y0 = Math.max(r.y * scaleY + offsetY, clipY0) - pad;
      const x1 = Math.min((r.x + r.width) * scaleX + offsetX, clipX1) + pad;
      const y1 = Math.min((r.y + r.height) * scaleY + offsetY, clipY1) + pad;
      if (x1 > x0 && y1 > y0) {
        translated.push({ x: x0, y: y0, width: x1 - x0, height: y1 - y0 });
      }
    }
  }
  return translated;
};

/**
 * The part of the layout viewport a picture shows, or undefined when that is all of it. A pinch zoomed page shows only
 * its visual viewport. innerWidth is the width at the smallest scale, scrollbars included, so zooming in divides it and
 * zooming out does not change it. A cut is given in points of the view, which the zoom enlarges.
 */
export const shownArea = (
  top: Pick<FrameRecord, "pinch" | "viewportWidth" | "viewportHeight"> | undefined,
  cut: RedactCssRect | undefined,
): RedactCssRect | undefined => {
  const pinch = top?.pinch;
  if (!pinch || top.viewportWidth === undefined || top.viewportHeight === undefined) return undefined;
  const { x, y, scale } = pinch, zoomedIn = Math.max(1, scale);
  return cut
    ? { x: x + cut.x / scale, y: y + cut.y / scale, width: cut.width / scale, height: cut.height / scale }
    : { x, y, width: top.viewportWidth / zoomedIn, height: top.viewportHeight / zoomedIn };
};
