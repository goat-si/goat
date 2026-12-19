// Shared checks for a sidecar slot id and its loopback base URL. The bearer token is never read here.
export const SIDECAR_SLOT_ID_RE = /^[a-z0-9][a-z0-9_-]{0,63}$/;

/** http only, no userinfo, host is 127.0.0.1, localhost, or ::1. */
export function isLoopbackSidecarBaseUrl(raw: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(raw.trim());
  } catch {
    return false;
  }
  if (parsed.protocol !== "http:") return false;
  if (parsed.username !== "" || parsed.password !== "") return false;
  const host = parsed.hostname.toLowerCase().replaceAll("[", "").replaceAll("]", "");
  return host === "127.0.0.1" || host === "localhost" || host === "::1";
}
