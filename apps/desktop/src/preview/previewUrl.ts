import {
  normalizeWebPreviewUrl,
  previewUrlErrorMessage,
  previewUrlProtocol,
  type PreviewUrlErrorFields,
} from "@goat2/client/runtime/shared/previewUrl";
import { isLocalPreviewUrl, LOCAL_PREVIEW_SCHEME } from "./LocalPreviewProtocol.ts";

export { stripPreviewUrlUserinfo } from "@goat2/client/runtime/shared/previewUrl";

export class PreviewUrlNormalizationError extends Error {
  readonly _tag = "PreviewUrlNormalizationError";
  readonly inputLength: number;
  readonly reason: "empty" | "parse" | "unsupported-protocol";
  readonly protocol: string | undefined;
  constructor(input: PreviewUrlErrorFields) {
    super(previewUrlErrorMessage(input));
    this.name = "PreviewUrlNormalizationError";
    this.inputLength = input.inputLength;
    this.reason = input.reason;
    this.protocol = input.protocol;
  }
}

export function normalizePreviewUrl(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  const explicitProtocol = previewUrlProtocol(trimmed);
  if (explicitProtocol === `${LOCAL_PREVIEW_SCHEME}:`) {
    if (!isLocalPreviewUrl(trimmed)) {
      throw new PreviewUrlNormalizationError({
        inputLength: rawUrl.length,
        reason: "parse",
        protocol: explicitProtocol,
      });
    }
    return new URL(trimmed).href;
  }
  return normalizeWebPreviewUrl(rawUrl, PreviewUrlNormalizationError);
}
