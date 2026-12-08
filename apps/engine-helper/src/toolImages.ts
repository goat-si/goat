// Image blocks for tool rows (lane ENG-MEDIA): the Codex view_image block shape the host keeps as a
// thread blob (goat2-host-core core/tool_images.rs) and web and mobile draw in the tool row.
import type { JsonValue } from "@goat2/contracts-rs";

/** Most images one tool row carries (the host's MAX_TOOL_OUTPUT_IMAGES_PER_ITEM). */
export const MAX_TOOL_IMAGES = 8;
/** Longest base64 kept for one image: 10 MiB decoded (the host's MAX_TOOL_OUTPUT_IMAGE_BYTES). */
const MAX_IMAGE_BASE64 = Math.ceil((10 * 1024 * 1024) / 3) * 4;
/** Most base64 one row keeps: 32 MiB decoded (the host's MAX_TOOL_OUTPUT_IMAGES_TOTAL_BYTES). */
const MAX_ROW_BASE64 = Math.ceil((32 * 1024 * 1024) / 3) * 4;

export interface ToolImageBlock {
  readonly type: "image";
  readonly mimeType: "image/png" | "image/jpeg" | "image/gif" | "image/webp";
  readonly data: string;
}

/** The raster type the first bytes name (PNG, JPEG, GIF or WebP), never the declared one. */
function sniff(head: Buffer): ToolImageBlock["mimeType"] | undefined {
  if (head.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) return "image/png";
  if (head[0] === 0xff && head[1] === 0xd8 && head[2] === 0xff) return "image/jpeg";
  const ascii = head.toString("latin1");
  if (ascii.startsWith("GIF87a") || ascii.startsWith("GIF89a")) return "image/gif";
  if (ascii.startsWith("RIFF") && ascii.slice(8, 12) === "WEBP") return "image/webp";
  return undefined;
}

/** A base64 image (or a base64 data URL) as the tool image block, typed by its bytes; undefined
 * for anything else, an empty or oversize payload, or a payload that is not base64. */
export function imageBlockFromBase64(value: unknown): ToolImageBlock | undefined {
  if (typeof value !== "string") return undefined;
  const dataUrl = /^data:image\/[a-z0-9.+-]+;base64,/i.exec(value);
  const data = dataUrl ? value.slice(dataUrl[0].length) : value;
  if (data.length === 0 || data.length > MAX_IMAGE_BASE64 || !/^[A-Za-z0-9+/]+={0,2}$/.test(data)) return undefined;
  const mimeType = sniff(Buffer.from(data.slice(0, 24), "base64"));
  return mimeType ? { type: "image", mimeType, data } : undefined;
}

/** The image blocks of `values` (base64 or data URLs), checked one at a time and kept while the
 * row has room: at most {@link MAX_TOOL_IMAGES} images, 32 MiB and `maxChars` of base64 (the room
 * the row's text leaves), so later ones are never decoded and the text is never pushed out. */
export function boundedImageBlocks(values: Iterable<unknown>, maxChars = MAX_ROW_BASE64): ToolImageBlock[] {
  const room = Math.min(maxChars, MAX_ROW_BASE64);
  const images: ToolImageBlock[] = [];
  let chars = 0;
  for (const value of values) {
    if (images.length >= MAX_TOOL_IMAGES) break;
    const image = imageBlockFromBase64(value);
    if (!image || chars + image.data.length > room) continue;
    chars += image.data.length;
    images.push(image);
  }
  return images;
}

/** A tool's text followed by its images, or the text alone when there are none. */
export function withToolImages(text: string | undefined, images: ReadonlyArray<ToolImageBlock>): string | JsonValue[] | undefined {
  if (images.length === 0) return text;
  return [...(text ? [{ type: "text", text }] : []), ...images.slice(0, MAX_TOOL_IMAGES).map((image) => ({ ...image }))];
}
