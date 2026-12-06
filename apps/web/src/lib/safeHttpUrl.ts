/**
 * Validates that a remote-supplied URL is a safe `http:` or `https:` URL.
 * Rejects non-strings, empty strings, ASCII control characters, whitespace,
 * embedded credentials (`user:pass@`), non-http(s) schemes (`javascript:`,
 * `data:`, `file:`, `tel:`, custom schemes), and URLs without a hostname.
 */
export function safeHttpUrl(raw: unknown): string | null {
  if (typeof raw !== "string" || raw.length === 0) return null;
  if (/[\u0000-\u001f\u007f\s]/.test(raw)) return null;
  let parsed: URL;
  try {
    parsed = new URL(raw);
  } catch {
    return null;
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") return null;
  if (!parsed.hostname) return null;
  if (parsed.username !== "" || parsed.password !== "") return null;
  return parsed.href;
}
