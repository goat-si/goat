import { readToolOutputImage, toolOutputImageBlocks } from "@goat2/client/runtime/shared/toolOutput";
import * as Predicate from "effect/Predicate";

export * from "@goat2/client/runtime/shared/toolOutput";

// Only tests call the functions below, so they stay here instead of shipping in @goat2/client without a caller.
const BASE64_IMAGE_DATA_URL = /^data:([^;,]+);base64,(.*)$/s;

/**
 * A harness that reports an MCP result as its text and structured output, as Claude does,
 * leaves the images in the raw tool result, so those blocks come back beside that output.
 */
export function mcpToolResultWithRawImages(output: unknown, rawContent: unknown): unknown {
  if (toolOutputImageBlocks(output).length > 0 || toolOutputImageBlocks(rawContent).length === 0) {
    return output;
  }
  const structuredContent =
    Predicate.isObject(output) && output.structuredContent != null
      ? output.structuredContent
      : output;
  return { content: rawContent, structuredContent };
}

/** An image a provider sent as a base64 data URL, as the image block the parser reads. */
export function imageBlockFromDataUrl(
  url: string,
): { readonly type: "image"; readonly mimeType: string; readonly data: string } | undefined {
  const [, mimeType, data] = BASE64_IMAGE_DATA_URL.exec(url) ?? [];
  if (mimeType === undefined || data === undefined) return undefined;
  const block = { type: "image" as const, mimeType, data };
  return readToolOutputImage(block) === null ? undefined : block;
}

export function omitToolOutputImageData(value: unknown): unknown {
  const omit = (block: unknown) => {
    const image = readToolOutputImage(block);
    return image?.data === undefined ? block : { type: "image", mimeType: image.mimeType };
  };
  if (Array.isArray(value)) return value.map(omit);
  if (Predicate.isObject(value) && Array.isArray(value.content)) {
    return { ...value, content: value.content.map(omit) };
  }
  return omit(value);
}
