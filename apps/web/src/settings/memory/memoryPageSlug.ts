// File-name slug for a new memory page, matching the host's `goat2_memory::paths::validate_slug`.

const UTF8_ENCODER = new TextEncoder();

const WINDOWS_RESERVED_STEMS: ReadonlySet<string> = new Set([
  "CON", "PRN", "AUX", "NUL",
  "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
  "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
]);

/** Byte cap for a new page slug; the host's own label slugs use the same cap (`LABEL_SLUG_MAX_BYTES`). */
const PAGE_SLUG_MAX_BYTES = 120;

/**
 * Turns a page name typed by a person into a file-name slug the host accepts
 * (`goat2_memory::paths::validate_slug`): NFC, Unicode letters and digits (Rust
 * `char::is_alphanumeric` = `\\p{Alphabetic}` or `\\p{N}`) plus `-`, `_`, `.`; every other run of
 * characters becomes one `-`; no leading/trailing `-` or `.`; at most 120 bytes; never a Windows
 * device name. Returns null when nothing usable is left.
 */
export function buildMemoryPageSlug(rawName: string): string | null {
  const nfc = rawName.trim().replace(/\.md$/i, "").normalize("NFC");
  let out = "";
  let pendingDash = false;
  for (const ch of nfc) {
    if (/^[\p{Alphabetic}\p{N}_.-]$/u.test(ch)) {
      const piece = pendingDash && out.length > 0 ? `-${ch}` : ch;
      if (UTF8_ENCODER.encode(out + piece).byteLength > PAGE_SLUG_MAX_BYTES) break;
      out += piece;
      pendingDash = false;
    } else {
      pendingDash = true;
    }
  }
  const slug = out.replace(/-{2,}/g, "-").replace(/^[-.]+|[-.]+$/g, "");
  if (slug.length === 0) return null;
  const stem = (slug.split(".")[0] ?? "").toUpperCase();
  return WINDOWS_RESERVED_STEMS.has(stem) ? `page-${slug}` : slug;
}
