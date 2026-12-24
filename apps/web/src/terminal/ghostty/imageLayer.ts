import { bitmapLayer } from "./bitmapLayer";
import type { Paint } from "./cursorOverlay";
import type { KittyImages, KittyPlacement } from "./kittyImages";

interface Picture {
  readonly generation: bigint;
  readonly canvas: HTMLCanvasElement;
}

/**
 * Draws the images of a terminal over its text, one bitmap for both renderers. An image behind the text (z below 0) shows
 * only through cells that have neither text nor a background of their own.
 */
export class ImageLayer {
  private readonly mount: HTMLElement;
  private readonly before: HTMLElement;
  private canvas: HTMLCanvasElement | null = null;
  private layer: HTMLDivElement | null = null;
  /** The visible pictures only: a picture that scrolls back is read again. */
  private pictures = new Map<number, Picture>();
  private drawn = "";
  private placements: readonly KittyPlacement[] = [];

  constructor(mount: HTMLElement, before: HTMLElement) {
    this.mount = mount;
    this.before = before;
  }

  /** Without images, the ones of the last frame again: the program may be in the middle of changing them. */
  draw(paint: Paint, images?: KittyImages): void {
    const placements = images ? images.placements() : this.placements;
    this.placements = placements;
    if (placements.length === 0) {
      this.clear();
      return;
    }
    const { metrics, snapshot, padding } = paint;
    const ratio = paint.context.getTransform().a;
    const { width, height } = paint.context.canvas;
    const originY = paint.originY ?? padding;
    const key = [width, height, ratio, metrics.width, metrics.height, originY, ...placements.map(placementKey)].join("|");
    const behind = placements.some((placement) => placement.z < 0);
    if (key === this.drawn && !(behind && (paint.forceFull || snapshot.dirtyRows.size > 0))) return;
    const { canvas, layer } = this.surface();
    if (images) this.readPictures(placements, images);
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    canvas.style.width = width / ratio + "px";
    canvas.style.height = height / ratio + "px";
    const context = canvas.getContext("2d");
    if (!context) return;
    context.resetTransform();
    context.clearRect(0, 0, width, height);
    context.setTransform(ratio, 0, 0, ratio, 0, 0);
    context.save();
    context.beginPath();
    context.rect(padding, originY, snapshot.cols * metrics.width, snapshot.rows * metrics.height);
    context.clip();
    const place = (placement: KittyPlacement) => {
      const picture = this.pictures.get(placement.imageId);
      if (!picture) return;
      // The library counts in the whole pixels of the last resize; the cells here can be fractions of them.
      const scaleX = metrics.width / Math.max(1, Math.round(metrics.width));
      const scaleY = metrics.height / Math.max(1, Math.round(metrics.height));
      const { source } = placement;
      context.drawImage(
        picture.canvas,
        source.x,
        source.y,
        source.width,
        source.height,
        padding + placement.column * metrics.width + placement.xOffset * scaleX,
        originY + placement.row * metrics.height + placement.yOffset * scaleY,
        placement.width * scaleX,
        placement.height * scaleY,
      );
    };
    if (behind) {
      for (const placement of placements) if (placement.z < 0) place(placement);
      this.cutText(context, paint, originY);
    }
    for (const placement of placements) if (placement.z >= 0) place(placement);
    context.restore();
    layer.hidden = false;
    this.drawn = key;
  }

  clear(): void {
    this.placements = [];
    if (!this.drawn) return;
    this.drawn = "";
    this.pictures = new Map();
    if (this.layer) this.layer.hidden = true;
    // Give the bitmap back: most terminals never show a second image.
    if (this.canvas) this.canvas.width = this.canvas.height = 0;
  }

  dispose(): void {
    this.clear();
    this.layer?.remove();
    this.layer = null;
    this.canvas = null;
  }

  private surface(): { canvas: HTMLCanvasElement; layer: HTMLDivElement } {
    const canvas = (this.canvas ??= document.createElement("canvas"));
    if (!this.layer) {
      this.layer = bitmapLayer(canvas, "goat-ghostty-gpu goat-ghostty-images");
      this.mount.insertBefore(this.layer, this.before);
    }
    return { canvas, layer: this.layer };
  }

  private readPictures(placements: readonly KittyPlacement[], images: KittyImages): void {
    const next = new Map<number, Picture>();
    for (const { imageId, generation } of placements) {
      if (next.has(imageId)) continue;
      const known = this.pictures.get(imageId);
      if (known?.generation === generation) {
        next.set(imageId, known);
        continue;
      }
      const pixels = images.pixels(imageId);
      if (!pixels) continue;
      const canvas = document.createElement("canvas");
      canvas.width = pixels.width;
      canvas.height = pixels.height;
      canvas.getContext("2d")?.putImageData(pixels, 0, 0);
      next.set(imageId, { generation, canvas });
    }
    this.pictures = next;
  }

  private cutText(context: CanvasRenderingContext2D, paint: Paint, originY: number): void {
    const { snapshot, metrics, padding } = paint;
    const { r, g, b } = snapshot.background;
    for (const [y, row] of snapshot.rowData.entries()) {
      for (const [x, cell] of row.cells.entries()) {
        const { background } = cell;
        const blank = (cell.text === "" || cell.text === " ") && cell.wide === 0 && !cell.selected;
        if (blank && background.r === r && background.g === g && background.b === b) continue;
        context.clearRect(padding + x * metrics.width, originY + y * metrics.height, metrics.width, metrics.height);
      }
    }
  }
}

function placementKey(placement: KittyPlacement): string {
  const { imageId, generation, column, row, xOffset, yOffset, width, height, source, z } = placement;
  return [imageId, generation, column, row, xOffset, yOffset, width, height, source.x, source.y, source.width, source.height, z].join();
}
