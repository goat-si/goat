// Strict http/https external URL opener for Electron main process (default OS browser, never child window).
const SAFE_WEB_PROTOCOLS = new Set(["http:", "https:"]);
const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const MAX_EXTERNAL_URL_LEN = 4096;

export function parseSafeExternalUrl(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed.length > MAX_EXTERNAL_URL_LEN) return null;
  if (CONTROL_CHAR_RE.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    if (!SAFE_WEB_PROTOCOLS.has(parsed.protocol)) return null;
    if (parsed.username.length > 0 || parsed.password.length > 0) return null;
    return parsed.toString();
  } catch {
    return null;
  }
}

export async function openExternalUrlSafe(
  raw: unknown,
  openFn: (url: string) => Promise<void>,
): Promise<boolean> {
  const safeUrl = parseSafeExternalUrl(raw);
  if (!safeUrl) return false;
  try {
    await openFn(safeUrl);
    return true;
  } catch {
    return false;
  }
}
