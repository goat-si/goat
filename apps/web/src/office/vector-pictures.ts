// SVG pictures, which only an image element decodes. Workers have none, so the window validates
// and rasterizes them under strict XML/CSS/pixel bounds before returning an ImageBitmap.
import { SaxesParser } from "saxes";
import { MAX_OFFICE_IMAGE_PIXELS } from "./image-bitmap";

/** The longest side a decoded picture keeps: enough for a full-width page or slide on a high-density screen. */
export const maxImageSide = 2560;

const MAX_SVG_BYTES = 4 * 1024 * 1024;
const MAX_SVG_ELEMENTS = 10_000;
const MAX_SVG_USES = 256;
const MAX_SVG_FILTERS = 32;
const MAX_SVG_NESTING = 64;
const MAX_FILTER_STD_DEVIATION = 64;

const FORBIDDEN_SVG_TAGS = new Set([
  "script",
  "foreignobject",
  "iframe",
  "object",
  "embed",
  "applet",
  "audio",
  "video",
  "canvas",
  "meta",
  "link",
  "base",
  "set",
  "animate",
  "animatemotion",
  "animatetransform",
  "animatecolor",
  "handler",
]);

/** An SVG picture the worker cannot decode, which the window rasterizes at `size`, or at its own size when absent. */
export type VectorRequest = {
  readonly asset: string;
  readonly blob: Blob;
  readonly size: { readonly width: number; readonly height: number } | undefined;
};

/** A rasterized SVG picture, or none when the window refused or could not decode it. */
export type VectorBitmap = { readonly asset: string; readonly bitmap: ImageBitmap | undefined };

function hasForbiddenCssReference(css: string): boolean {
  const cleaned = css.replace(/\/\*[\s\S]*?\*\//g, "");
  if (cleaned.includes("\\")) return true;
  if (/@import\b/i.test(cleaned)) return true;
  if (/(?:-webkit-)?image-set\s*\(/i.test(cleaned)) return true;
  let urlCount = 0;
  for (const match of cleaned.matchAll(/\burl\s*\(([^)]*)\)/gi)) {
    urlCount += 1;
    const raw = (match[1] ?? "").trim().replace(/^['"]|['"]$/g, "").trim();
    if (!raw.startsWith("#")) return true;
  }
  const openUrlCount = cleaned.match(/\burl\s*\(/gi)?.length ?? 0;
  if (openUrlCount > urlCount) return true;
  return false;
}

/**
 * Validates an SVG payload with a strict XML parser before any browser decode.
 * Rejects DOCTYPE/entities, scripts, foreignObject, SMIL animation, event handlers,
 * non-fragment href/src/url() references, @import, and element/use/filter DoS bombs.
 */
export function isSafeSvgXml(text: string): boolean {
  const parser = new SaxesParser({ xmlns: true });
  let safe = true;
  let elements = 0;
  let uses = 0;
  let filters = 0;
  let depth = 0;
  let styleDepth = 0;
  let rootChecked = false;
  const styleChunks: string[] = [];

  const reject = () => {
    safe = false;
  };

  parser.on("doctype", reject);
  parser.on("processinginstruction", reject);
  parser.on("error", reject);
  parser.on("opentag", (tag) => {
    if (!safe) return;
    depth += 1;
    elements += 1;
    const local = tag.local.toLowerCase();
    if (!rootChecked) {
      rootChecked = true;
      if (local !== "svg") {
        reject();
        return;
      }
    }
    if (depth > MAX_SVG_NESTING || elements > MAX_SVG_ELEMENTS || FORBIDDEN_SVG_TAGS.has(local)) {
      reject();
      return;
    }
    if (local === "use" && ++uses > MAX_SVG_USES) {
      reject();
      return;
    }
    if (
      (local === "fegaussianblur" || local === "feturbulence" || local === "fedisplacementmap") &&
      ++filters > MAX_SVG_FILTERS
    ) {
      reject();
      return;
    }
    if (local === "style") {
      if (styleDepth === 0) styleChunks.length = 0;
      styleDepth += 1;
    }
    for (const attr of Object.values(tag.attributes)) {
      const name = attr.local.toLowerCase();
      const value = attr.value.trim();
      if (name.startsWith("on")) {
        reject();
        return;
      }
      if (name === "href" || name === "src") {
        if (value.length > 0 && !value.startsWith("#")) {
          reject();
          return;
        }
      }
      if (name === "style" && hasForbiddenCssReference(value)) {
        reject();
        return;
      }
      if (local === "fegaussianblur" && name === "stddeviation") {
        for (const token of value.split(/[\s,]+/).filter(Boolean)) {
          const parsed = Number(token);
          if (!Number.isFinite(parsed) || parsed < 0 || parsed > MAX_FILTER_STD_DEVIATION) {
            reject();
            return;
          }
        }
      }
      if (/(?:\burl\s*\(|(?:-webkit-)?image-set\s*\(|@import|\\)/i.test(value) && hasForbiddenCssReference(value)) {
        reject();
        return;
      }
    }
  });
  const appendStyle = (chunk: string) => {
    if (safe && styleDepth > 0) styleChunks.push(chunk);
  };
  parser.on("text", appendStyle);
  parser.on("cdata", appendStyle);
  parser.on("closetag", (tag) => {
    if (styleDepth > 0 && tag.local.toLowerCase() === "style") {
      styleDepth -= 1;
      if (styleDepth === 0) {
        if (hasForbiddenCssReference(styleChunks.join(""))) reject();
        styleChunks.length = 0;
      }
    }
    depth = Math.max(0, depth - 1);
  });

  try {
    parser.write(text).close();
  } catch {
    return false;
  }
  return safe && rootChecked;
}

function clampTargetSize(
  requested: { readonly width: number; readonly height: number } | undefined,
  naturalWidth: number,
  naturalHeight: number,
): { readonly width: number; readonly height: number } | undefined {
  if (
    !Number.isFinite(naturalWidth) ||
    !Number.isFinite(naturalHeight) ||
    naturalWidth <= 0 ||
    naturalHeight <= 0 ||
    naturalWidth > MAX_OFFICE_IMAGE_PIXELS / naturalHeight
  ) {
    return undefined;
  }
  const rawWidth = requested ? requested.width : naturalWidth;
  const rawHeight = requested ? requested.height : naturalHeight;
  if (!Number.isFinite(rawWidth) || !Number.isFinite(rawHeight) || rawWidth <= 0 || rawHeight <= 0) {
    return undefined;
  }
  const sideScale = Math.min(1, maxImageSide / Math.max(rawWidth, rawHeight));
  let width = Math.max(1, Math.min(maxImageSide, Math.round(rawWidth * sideScale)));
  let height = Math.max(1, Math.min(maxImageSide, Math.round(rawHeight * sideScale)));
  if (width > MAX_OFFICE_IMAGE_PIXELS / height) {
    const pixelScale = Math.sqrt(MAX_OFFICE_IMAGE_PIXELS / (width * height));
    width = Math.max(1, Math.floor(width * pixelScale));
    height = Math.max(1, Math.floor(height * pixelScale));
  }
  return { width, height };
}

/** Validates and rasterizes a worker's SVG picture in the window. */
export async function rasterize(request: VectorRequest): Promise<VectorBitmap> {
  if (request.blob.size === 0 || request.blob.size > MAX_SVG_BYTES) {
    return { asset: request.asset, bitmap: undefined };
  }
  const text = await request.blob.text().catch(() => "");
  if (!text || !isSafeSvgXml(text)) {
    return { asset: request.asset, bitmap: undefined };
  }
  const safeBlob = new Blob([text], { type: "image/svg+xml" });
  const url = URL.createObjectURL(safeBlob);
  const image = new Image();
  image.src = url;
  try {
    await image.decode();
    const size = clampTargetSize(request.size, image.naturalWidth, image.naturalHeight);
    if (!size) return { asset: request.asset, bitmap: undefined };
    return {
      asset: request.asset,
      bitmap: await createImageBitmap(image, {
        resizeWidth: size.width,
        resizeHeight: size.height,
        resizeQuality: "high",
      }),
    };
  } catch {
    return { asset: request.asset, bitmap: undefined };
  } finally {
    URL.revokeObjectURL(url);
  }
}
