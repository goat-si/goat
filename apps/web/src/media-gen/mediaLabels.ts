// Short media labels in the reader's language: lengths and elapsed times ("4초", "4 s"; a minute or more stays m:ss in
// every language) and recorded pixel sizes ("1536x1024" shown as "1536 × 1024").
import type { WebTranslationKey } from "../i18n/index.ts";
import { formatMediaSizeLabel } from "./displayFormat.ts";

type Translate = (key: WebTranslationKey, vars?: Readonly<Record<string, string | number>>) => string;

/** Whole seconds as a short label: under a minute through the locale ("4초"), else "1:05". */
export function formatMediaSecondsLabel(totalSeconds: number, t: Translate): string {
  const seconds = Math.max(0, Math.round(totalSeconds));
  if (seconds < 60) return t("mediaGen.duration.seconds", { seconds });
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}

/** A recorded media length; empty when the item has none. */
export function formatMediaLengthLabel(durationMs: number | null | undefined, t: Translate): string {
  if (typeof durationMs !== "number" || !Number.isFinite(durationMs) || durationMs <= 0) return "";
  return formatMediaSecondsLabel(durationMs / 1000, t);
}

/** A recorded resolution that is a pixel size ("1536x1024", "1536 × 1024"), else null (tiers such as "2K"). */
export function parseMediaPixelSize(value: string): { readonly width: number; readonly height: number } | null {
  const match = /^\s*(\d+)\s*[x×]\s*(\d+)\s*$/i.exec(value);
  if (!match) return null;
  const width = Number(match[1]);
  const height = Number(match[2]);
  return width > 0 && height > 0 ? { width, height } : null;
}

/** A recorded resolution for display: pixel sizes in the Studio's own "W × H" form, tiers as recorded. */
export function formatMediaResolutionText(value: string, t: Translate): string {
  const size = parseMediaPixelSize(value);
  return size ? formatMediaSizeLabel(size.width, size.height, false, t) : value.trim();
}
