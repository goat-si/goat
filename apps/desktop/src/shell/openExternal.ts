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

/**
 * Why a launch failed, safe for the app log: the URL's origin and the error's kind. The OS message is never logged: it can
 * echo the URL or pieces of its query (sign-in state, codes) in any form.
 */
function describeFailure(safeUrl: string, error: unknown): string {
  const origin = new URL(safeUrl).origin;
  const code = (error as { code?: unknown } | null)?.code;
  const kind =
    typeof code === "string" && /^[A-Z][A-Z0-9_]{0,63}$/.test(code)
      ? code
      : error instanceof Error && /^[A-Za-z]{1,64}$/.test(error.name)
        ? error.name
        : "non-error rejection";
  return `${origin}: ${kind}`;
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
