import { PROVIDER_SEND_TURN_MAX_IMAGE_BYTES } from "@goat2/contracts";
import {
  downscalableImageMimeType,
  fitImageAttachmentSize,
} from "@goat2/client/image-attachment-size";
import { IMAGE_DIMENSIONS_HEADER_BYTES, readImageDimensions } from "@goat2/client/image-dimensions";
import { loadFileSystem, loadImageManipulator } from "../native/lazyNativeModules";

const PHOTO_JPEG_QUALITY = 0.85;
const MAX_BYTE_LIMIT_SHRINKS = 3;
const IMAGE_HEADER_BASE64_CHARS = Math.ceil(IMAGE_DIMENSIONS_HEADER_BYTES / 3) * 4;

/**
 * Deletes image manipulator output this app rendered and no longer reads, such as a render that was
 * already persisted or refused. Never throws; data and content URIs are skipped.
 */
export async function discardRenderedImages(
  uris: ReadonlyArray<string | null | undefined>,
): Promise<void> {
  const rendered = [
    ...new Set(uris.filter((uri): uri is string => typeof uri === "string" && uri.startsWith("file:"))),
  ];
  if (rendered.length === 0) return;
  try {
    const { File } = await loadFileSystem();
    for (const uri of rendered) {
      try {
        const file = new File(uri);
        if (file.exists) file.delete();
      } catch (error) {
        console.warn("[composer-images] could not remove a rendered image", error);
      }
    }
  } catch (error) {
    console.warn("[composer-images] could not remove rendered images", error);
  }
}

function shrinkToByteLimit(
  size: { readonly width: number; readonly height: number },
  bytes: number,
): { width: number; height: number } | null {
  if (bytes <= PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) return null;
  // Encoded size tracks pixel count, so scale each edge by the square root with some headroom.
  const scale = Math.sqrt(PROVIDER_SEND_TURN_MAX_IMAGE_BYTES / bytes) * 0.9;
  const next = {
    width: Math.max(1, Math.floor(size.width * scale)),
    height: Math.max(1, Math.floor(size.height * scale)),
  };
  return next.width < size.width || next.height < size.height ? next : null;
}

function decodeBase64HeaderBytes(base64: string): Uint8Array {
  const header = atob(base64.slice(0, IMAGE_HEADER_BASE64_CHARS));
  const bytes = new Uint8Array(header.length);
  for (let index = 0; index < header.length; index += 1) bytes[index] = header.charCodeAt(index);
  return bytes;
}

async function readImageHeaderBytes(uri: string): Promise<Uint8Array | null> {
  if (uri.startsWith("data:")) {
    const comma = uri.indexOf(",");
    if (comma < 0) return null;
    return decodeBase64HeaderBytes(uri.slice(comma + 1));
  }
  const { File, FileMode } = await loadFileSystem();
  const file = new File(uri);
  if (typeof file.open === "function") {
    const reader = file.open(FileMode.ReadOnly);
    if (reader === undefined || reader === null) return null;
    try {
      const chunks: Uint8Array[] = [];
      let total = 0;
      while (total < IMAGE_DIMENSIONS_HEADER_BYTES) {
        const chunk = await reader.readBytes(IMAGE_DIMENSIONS_HEADER_BYTES - total);
        if (chunk.byteLength === 0) break;
        chunks.push(chunk);
        total += chunk.byteLength;
      }
      if (total === 0) return null;
      if (chunks.length === 1) return chunks[0]!;
      const merged = new Uint8Array(total);
      let offset = 0;
      for (const chunk of chunks) {
        merged.set(chunk, offset);
        offset += chunk.byteLength;
      }
      return merged;
    } finally {
      reader.close();
    }
  }
  if (typeof file.bytes === "function") {
    const bytes = await file.bytes();
    return bytes.byteLength > IMAGE_DIMENSIONS_HEADER_BYTES
      ? bytes.subarray(0, IMAGE_DIMENSIONS_HEADER_BYTES)
      : bytes;
  }
  return null;
}

export async function renderPhoto(
  uri: string,
  format: "jpeg" | "png" = "jpeg",
): Promise<{ uri: string; sizeBytes: number }> {
  const { ImageManipulator, SaveFormat } = await loadImageManipulator();
  const { File } = await loadFileSystem();
  let image = await ImageManipulator.manipulate(uri).renderAsync();
  try {
    let size = fitImageAttachmentSize(image);
    for (let shrinks = 0; ; shrinks += 1) {
      if (size !== null) {
        const resized = await ImageManipulator.manipulate(image).resize(size).renderAsync();
        image.release();
        image = resized;
      }
      const saved = await image.saveAsync({
        format: format === "png" ? SaveFormat.PNG : SaveFormat.JPEG,
        compress: PHOTO_JPEG_QUALITY,
        base64: false,
      });
      const sizeBytes = new File(saved.uri).size;
      if (sizeBytes === null || sizeBytes <= 0) {
        await discardRenderedImages([saved.uri]);
        throw new Error("The rendered photo has no bytes.");
      }
      // PNG ignores compress, so a resampled PNG can encode larger than its original.
      size = shrinks < MAX_BYTE_LIMIT_SHRINKS ? shrinkToByteLimit(image, sizeBytes) : null;
      if (size === null) return { uri: saved.uri, sizeBytes };
      try {
        const discarded = new File(saved.uri);
        if (discarded.exists) discarded.delete();
      } catch (error) {
        console.warn("[composer-images] could not remove discarded render", error);
      }
    }
  } finally {
    image.release();
  }
}

/** Returns null to keep original file if it fits, uses another format, or native rendering fails. */
export async function fitComposerImage(image: {
  readonly uri: string;
  readonly mimeType: string;
  readonly base64?: string;
}): Promise<{ uri: string; sizeBytes: number } | null> {
  const mimeType = downscalableImageMimeType(image.mimeType);
  if (mimeType === null) return null;
  try {
    const bytes =
      image.base64 !== undefined
        ? decodeBase64HeaderBytes(image.base64)
        : await readImageHeaderBytes(image.uri);
    if (bytes === null || bytes.byteLength === 0) return null;
    const dimensions = readImageDimensions(bytes);
    if (dimensions === null || fitImageAttachmentSize(dimensions) === null) return null;
    return await renderPhoto(image.uri, mimeType === "image/png" ? "png" : "jpeg");
  } catch (error) {
    console.warn("[composer-images] could not scale an oversized image", error);
    return null;
  }
}
