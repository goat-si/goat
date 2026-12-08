// The one check for a remote-supplied link a client may open (provider sign-in and documentation links, forge links).
// Shared by the web app and the phone; apps/web/src/lib/safeHttpUrl.ts re-exports it.

// This package builds without DOM or Node types. Every client that runs it (browser, Electron, Hermes on the phone)
// has the WHATWG URL class; this is the part of it the check reads.
declare const URL: new (input: string) => {
  readonly href: string;
  readonly protocol: string;
  readonly hostname: string;
  readonly username: string;
  readonly password: string;
};

/**
 * Validates that a remote-supplied URL is a safe `http:` or `https:` URL.
 * Rejects non-strings, empty strings, ASCII control characters, whitespace,
 * embedded credentials (`user:pass@`), non-http(s) schemes (`javascript:`,
 * `data:`, `file:`, `tel:`, custom schemes), and URLs without a hostname.
 */
export function safeHttpUrl(raw: unknown): string | null {
  if (typeof raw !== "string" || raw.length === 0) return null;
  if (/[\u0000-\u001f\u007f\s]/.test(raw)) return null;
  let parsed: InstanceType<typeof URL>;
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
