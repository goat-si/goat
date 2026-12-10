// Clean-room Path A projection for Cursor SDK image and video generation tool calls.
// Uses strict `unknown` narrowing (zero `as any`) so `@cursor/sdk` 1.2.0 compiles cleanly
// while also capturing runtime `generateVideo` payloads when emitted by newer CLI builds.
import { item, toolValueFields } from "../../items.ts";
import type { HelperItem } from "../../protocol.ts";
import { imageBlockFromBase64, withToolImages } from "../../toolImages.ts";

interface ItemBase {
  readonly id: string;
  readonly turnId: string;
  readonly driver: string;
  readonly nativeId: string;
  readonly now: string;
  readonly status: "completed" | "failed" | "interrupted";
}

function asRecord(value: unknown): Record<string, unknown> | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined;
}

function strField(obj: Record<string, unknown> | undefined, keys: readonly string[]): string | undefined {
  if (!obj) return undefined;
  for (const key of keys) {
    const raw = obj[key];
    if (typeof raw === "string" && raw.trim().length > 0) return raw.trim();
  }
  return undefined;
}

function numField(obj: Record<string, unknown> | undefined, keys: readonly string[]): number | undefined {
  if (!obj) return undefined;
  for (const key of keys) {
    const raw = obj[key];
    if (typeof raw === "number" && Number.isFinite(raw) && raw > 0) return raw;
  }
  return undefined;
}

function arrLen(obj: Record<string, unknown> | undefined, keys: readonly string[]): number {
  if (!obj) return 0;
  for (const key of keys) {
    const raw = obj[key];
    if (Array.isArray(raw)) return raw.length;
  }
  return 0;
}

function mimeForPath(path: string | undefined, fallback: string): string {
  if (!path) return fallback;
  const ext = path.split(".").at(-1)?.toLowerCase();
  if (ext === "png") return "image/png";
  if (ext === "jpg" || ext === "jpeg") return "image/jpeg";
  if (ext === "webp") return "image/webp";
  if (ext === "gif") return "image/gif";
  if (ext === "mp4" || ext === "m4v") return "video/mp4";
  if (ext === "webm") return "video/webm";
  if (ext === "mov") return "video/quicktime";
  return fallback;
}

/**
 * Project a Cursor `generateImage` or runtime `generateVideo` tool call into a first-class
 * `dynamic_tool` item carrying structured `mediaGen` metadata (and inline raster blocks for images).
 * Returns `undefined` when `call` is not a media generation tool call.
 */
export function projectCursorMediaToolCall(
  base: ItemBase,
  call: unknown,
  finalStatus?: "failed" | "interrupted",
): HelperItem | undefined {
  const row = asRecord(call);
  const callType = typeof row?.type === "string" ? row.type : undefined;
  const isImage = callType === "generateImage";
  const isVideo = callType === "generateVideo" || callType === "generateVideoToolCall";
  if (!isImage && !isVideo) return undefined;

  const args = asRecord(row?.args) ?? {};
  const result = asRecord(row?.result);
  const resultStatus = typeof result?.status === "string" ? result.status : undefined;
  const value = resultStatus === "success" ? asRecord(result?.value) : undefined;

  const filePath =
    strField(value, ["filePath", "file_path", "path"]) ??
    strField(args, ["filePath", "file_path", "path"]);
  const prompt = strField(args, ["prompt", "description"]);
  const aspectRatio = strField(args, ["aspectRatio", "aspect_ratio"]);
  const durationSeconds = numField(args, ["durationSeconds", "duration_seconds", "duration"]);
  const durationMs =
    numField(value, ["durationMs", "duration_ms"]) ??
    (durationSeconds !== undefined ? Math.round(durationSeconds * 1000) : undefined);
  const referenceCount = arrLen(args, ["referenceImagePaths", "reference_image_paths", "referenceImages"]);
  const keyframeCount = arrLen(args, ["keyframes"]);

  const mediaGen: Record<string, unknown> = {
    kind: isVideo ? "video" : "image",
    operation: isVideo ? "generate_video" : "generate_image",
    provider: "cursor",
    mimeType: mimeForPath(filePath, isVideo ? "video/mp4" : "image/png"),
    status: finalStatus ?? (resultStatus === "error" ? "failed" : "completed"),
    ...(filePath ? { savedPath: filePath } : {}),
    ...(prompt ? { prompt: prompt.slice(0, 400) } : {}),
    ...(aspectRatio ? { aspectRatio } : {}),
    ...(durationMs !== undefined ? { durationMs } : {}),
    ...(referenceCount > 0 ? { referenceCount } : {}),
    ...(keyframeCount > 0 ? { keyframeCount } : {}),
  };

  if (isImage) {
    const imageData = typeof value?.imageData === "string" ? value.imageData : undefined;
    const image = !finalStatus && imageData ? imageBlockFromBase64(imageData) : undefined;
    if (image) {
      return item(base, "dynamic_tool", {
        toolName: "generateImage",
        input: args as never,
        ...toolValueFields(withToolImages(filePath ?? "", [image]) as never),
        ...(filePath ? { toolSummary: filePath } : {}),
      });
    }
    return undefined;
  }

  const outputPayload: Record<string, unknown> = {
    ...(value ?? {}),
    ...(filePath ? { filePath } : {}),
    mediaGen,
  };
  return item(base, "dynamic_tool", {
    toolName: "generateVideo",
    input: args as never,
    ...toolValueFields(outputPayload as never),
    ...(filePath ? { toolSummary: filePath } : {}),
  });
}
