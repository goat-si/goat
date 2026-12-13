// Adapted from opencode (MIT). Copyright (c) 2025 opencode. See LICENSE.opencode.
import type { ImageResolver } from "@betteroffice/docx/layout/render";
import type { YrsMediaSource } from "@betteroffice/docx/yrs";
import { officeImageBitmap } from "./image-bitmap";
import { OFFICE_PREVIEW_MAX_BYTES } from "./officePreviewProtocol";
import type { VectorBitmap, VectorRequest } from "./vector-pictures";

/** An embedded image's source, which names a part of the package the session reads. */
const mediaToken = /^media:(0|[1-9]\d*)$/u;

/** Inline image data URLs decoded directly in JS without calling fetch() (CSP-safe & zero-egress). */
const safeDataImage = /^data:(image\/(?:png|jpeg|jpg|gif|webp|bmp|svg\+xml))((?:;[^;,]*)*),([\s\S]*)$/i;

/** How many bytes of decoded images stay for repaints; least recently drawn go first past it. */
const budget = 256 * 1024 * 1024;

type Size = { readonly width: number; readonly height: number };

type Decoded = {
  image: Promise<CanvasImageSource | null>;
  bitmap: ImageBitmap | undefined;
  vector: { readonly blob: Blob; failed: boolean } | undefined;
};

function decodeInlineImageDataUrl(source: string): Blob | null {
  if (source.length > OFFICE_PREVIEW_MAX_BYTES * 2) return null;
  const match = safeDataImage.exec(source);
  if (!match) return null;
  const mime = (match[1] ?? "").toLowerCase();
  const params = (match[2] ?? "").toLowerCase();
  const payload = match[3] ?? "";
  const isBase64 = /(?:^|;)base64(?:$|;)/.test(params);
  try {
    if (isBase64) {
      const cleaned = payload.replace(/\s+/g, "");
      if (Math.ceil((cleaned.length * 3) / 4) > OFFICE_PREVIEW_MAX_BYTES) return null;
      const binary = atob(cleaned);
      const bytes = new Uint8Array(binary.length);
      for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
      return new Blob([bytes], { type: mime });
    }
    const decoded = decodeURIComponent(payload);
    const bytes = new TextEncoder().encode(decoded);
    if (bytes.byteLength > OFFICE_PREVIEW_MAX_BYTES) return null;
    return new Blob([bytes], { type: mime });
  } catch {
    return null;
  }
}

/**
 * Resolves the display list's images in a worker strictly from in-memory bytes:
 * `media:{n}` tokens via the engine session and inline `data:image/...` decoded directly in JS.
 * Never calls `fetch()`, never reads `blob:` or network URLs.
 */
export function createBitmapImageResolver(media: (token: string) => YrsMediaSource | null) {
  const cache = new Map<string, Decoded>();
  const placeholder = greyBox();
  const drawn = new Set<string>();

  const decode = (source: string, entry: Decoded): Promise<CanvasImageSource | null> => {
    const token = mediaToken.test(source);
    let decoded: Blob | null = null;

    if (token) {
      const found = media(source);
      if (!found) return Promise.resolve(placeholder);
      decoded = new Blob([new Uint8Array(found.bytes)], { type: found.mimeType });
    } else if (source.startsWith("data:")) {
      decoded = decodeInlineImageDataUrl(source);
    }

    if (!decoded) return Promise.resolve(token ? placeholder : null);

    if (decoded.type === "image/svg+xml") {
      entry.vector = { blob: decoded, failed: false };
      return Promise.resolve(null);
    }

    return officeImageBitmap(decoded).then(
      (bitmap): CanvasImageSource => bitmap,
      () => (token ? placeholder : null),
    );
  };

  const resolve: ImageResolver = (source) => {
    if (!mediaToken.test(source) && !source.startsWith("data:")) return null;

    const cached = cache.get(source);
    if (cached) {
      cache.delete(source);
      cache.set(source, cached);
      if (cached.vector) drawn.add(source);
      return cached.vector
        ? Promise.resolve(cached.bitmap ?? (cached.vector.failed ? placeholder : null))
        : cached.image;
    }

    const entry: Decoded = { image: Promise.resolve(null), bitmap: undefined, vector: undefined };
    entry.image = decode(source, entry).then((decoded) => {
      if (decoded instanceof ImageBitmap) entry.bitmap = decoded;
      if (entry.vector) drawn.add(source);
      return decoded;
    });
    cache.set(source, entry);
    return entry.image;
  };

  return {
    resolve,
    vectors(sizes: ReadonlyMap<string, Size>): VectorRequest[] {
      const requests = [...drawn].flatMap((source) => {
        const entry = cache.get(source);
        const size = sizes.get(source);
        if (!entry?.vector || entry.vector.failed) return [];
        if (entry.bitmap && (!size || covers(entry.bitmap, size))) return [];
        return [{ asset: source, blob: entry.vector.blob, size }];
      });
      drawn.clear();
      return requests;
    },
    provide(bitmaps: readonly VectorBitmap[]) {
      for (const { asset, bitmap } of bitmaps) {
        const entry = cache.get(asset);
        if (!entry?.vector || (bitmap && entry.bitmap && covers(entry.bitmap, bitmap))) {
          bitmap?.close();
          continue;
        }
        if (!bitmap) {
          entry.vector.failed = !entry.bitmap;
          continue;
        }
        entry.bitmap?.close();
        entry.bitmap = bitmap;
      }
    },
    trim() {
      const size = (entry: Decoded) =>
        entry.bitmap ? entry.bitmap.width * entry.bitmap.height * 4 : 0;
      [...cache].reduce(
        (total, [source, entry]) => {
          if (total <= budget || !entry.bitmap) return total;
          const freed = size(entry);
          entry.bitmap.close();
          cache.delete(source);
          return total - freed;
        },
        [...cache.values()].reduce((total, entry) => total + size(entry), 0),
      );
    },
  };
}

function covers(bitmap: Size, size: Size) {
  return bitmap.width >= size.width && bitmap.height >= size.height;
}

function greyBox() {
  const canvas = new OffscreenCanvas(1, 1);
  const context = canvas.getContext("2d");
  if (!context) return null;
  context.fillStyle = "#e6e6e6";
  context.fillRect(0, 0, 1, 1);
  return canvas;
}
