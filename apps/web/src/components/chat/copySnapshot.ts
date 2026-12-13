// Point-and-Ask SnapShot clipboard copy helper (PRD Part 6): copies image blob when available,
// falling back cleanly to structured text metadata (app/window/accessibleText) without throwing unavailable.
import type { ChatImageAttachment } from "../../types.ts";
import { webT } from "../../i18n/index.ts";

export async function copyMessageSnapshot(
  image: ChatImageAttachment | undefined,
  _source: unknown,
): Promise<void> {
  if (!image) {
    throw new Error(webT("chat.snapshotUnavailable"));
  }
  const src = image.previewUrl;
  if (
    typeof fetch === "function" &&
    typeof ClipboardItem !== "undefined" &&
    typeof navigator !== "undefined" &&
    typeof navigator.clipboard?.write === "function" &&
    typeof src === "string" &&
    (src.startsWith("data:") || src.startsWith("blob:") || src.startsWith("/") || src.startsWith("http://127.0.0.1") || src.startsWith("http://localhost"))
  ) {
    try {
      const response = await fetch(src);
      if (response.ok) {
        const blob = await response.blob();
        const mimeType = blob.type || image.mimeType || "image/png";
        await navigator.clipboard.write([new ClipboardItem({ [mimeType]: blob })]);
        return;
      }
    } catch {
      // Fall through to structured metadata text copy if binary clipboard write is unavailable.
    }
  }
  if (typeof navigator !== "undefined" && typeof navigator.clipboard?.writeText === "function") {
    const parts: string[] = [];
    if (image.source?.kind === "snap-shot") {
      if (image.source.appName.trim()) parts.push(image.source.appName.trim());
      if (image.source.windowTitle.trim() && image.source.windowTitle.trim() !== image.source.appName.trim()) {
        parts.push(image.source.windowTitle.trim());
      }
      if (image.source.accessibleText?.trim()) parts.push(image.source.accessibleText.trim());
    }
    await navigator.clipboard.writeText(parts.length > 0 ? parts.join(" — ") : image.name);
    return;
  }
  throw new Error(webT("chat.snapshotUnavailable"));
}
