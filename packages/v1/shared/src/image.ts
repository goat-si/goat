// Moved to @goat2/client (Cut 2A): the web seam imports it from there; v1 callers keep this path.
export * from "@goat2/client/image-mime";
import { GENERIC_MIME_TYPES } from "@goat2/client/image-mime";

// Only v1 tests call these, so they stay with v1 instead of shipping in @goat2/client without a caller.
export function isSvgAttachment(attachment: {
  readonly name: string;
  readonly mimeType: string;
}): boolean {
  const mimeType = attachment.mimeType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  return (
    mimeType === "image/svg+xml" ||
    ((mimeType === "" || GENERIC_MIME_TYPES.has(mimeType)) && /\.svg$/i.test(attachment.name))
  );
}
