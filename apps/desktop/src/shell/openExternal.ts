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

/** Why a launch failed, safe for the app log: the URL's origin and the OS error with any URL in it replaced. */
function describeFailure(safeUrl: string, error: unknown): string {
  const origin = new URL(safeUrl).origin;
  const raw = error instanceof Error ? error.message : String(error);
  const message = raw
    .replace(/[a-z][a-z0-9+.-]*:\/\/\S+?([.,;:)]*)(?=\s|$)/gi, "<url>$1")
    .replace(/\s+/g, " ")
    .slice(0, 300);
  return `${origin}: ${message}`;
}

export async function openExternalUrlSafe(
  raw: unknown,
  openFn: (url: string) => Promise<void>,
  onFailure?: (reason: string) => void,
): Promise<boolean> {
  const safeUrl = parseSafeExternalUrl(raw);
  if (!safeUrl) {
    onFailure?.("refused an unsafe URL");
    return false;
  }
  try {
    await openFn(safeUrl);
    return true;
  } catch (error) {
    onFailure?.(describeFailure(safeUrl, error));
    return false;
  }
}
