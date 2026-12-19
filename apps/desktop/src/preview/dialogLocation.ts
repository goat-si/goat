// Pure dialog frame origin/URL sanitizer shared by BrowserJavaScriptDialogs and AutomationLeaseHelpers.
// Allows only http/https URLs with a non-opaque origin, stripping credentials, query, and fragment.
// Unparseable or non-HTTP(S) inputs are omitted cleanly so raw strings and query secrets never leak.

export interface SanitizedDialogLocation {
  readonly origin?: string;
  readonly url?: string;
}

export function sanitizeHttpDialogUrl(
  raw: string | undefined,
): { readonly origin: string; readonly url: string } | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  try {
    const parsed = new URL(trimmed);
    if (
      (parsed.protocol !== "http:" && parsed.protocol !== "https:") ||
      parsed.origin === "null" ||
      !parsed.hostname
    ) {
      return null;
    }
    parsed.username = "";
    parsed.password = "";
    parsed.search = "";
    parsed.hash = "";
    return { origin: parsed.origin, url: parsed.toString() };
  } catch {
    return null;
  }
}

export function safeDialogOriginOf(raw: string | undefined): string {
  return sanitizeHttpDialogUrl(raw)?.origin ?? "";
}

export function resolveDialogFrameLocation(
  frame: { readonly origin?: string; readonly url?: string } | null | undefined,
  fallbackUrl?: string,
): SanitizedDialogLocation {
  const hasFrame =
    frame !== null &&
    frame !== undefined &&
    (typeof frame.url === "string" || typeof frame.origin === "string");
  if (hasFrame) {
    const fromUrl = typeof frame.url === "string" ? sanitizeHttpDialogUrl(frame.url) : null;
    if (fromUrl) return fromUrl;
    const fromOrigin = typeof frame.origin === "string" ? safeDialogOriginOf(frame.origin) : "";
    return fromOrigin.length > 0 ? { origin: fromOrigin } : {};
  }
  return sanitizeHttpDialogUrl(fallbackUrl) ?? {};
}
