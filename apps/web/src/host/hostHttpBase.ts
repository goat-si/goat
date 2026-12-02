/** The host HTTP origin from its WebSocket URL; null for the in-page fake host. */
export function hostHttpBase(loc: Location | undefined = typeof window !== "undefined" ? window.location : undefined): string | null {
  const ws = (typeof window !== "undefined" ? window.goat2Host?.wsUrl : undefined) ??
    (loc ? new URLSearchParams(loc.search).get("host") : null);
  if (!ws) return null;
  try {
    const url = new URL(ws);
    if (url.protocol !== "ws:" && url.protocol !== "wss:" && url.protocol !== "http:" && url.protocol !== "https:") return null;
    url.protocol = url.protocol === "wss:" || url.protocol === "https:" ? "https:" : "http:";
    return url.origin;
  } catch { return null; }
}

/** The host UI bearer token from desktop preload or `?token=`; null when absent. */
export function hostAuthToken(loc: Location | undefined = typeof window !== "undefined" ? window.location : undefined): string | null {
  const injected = typeof window !== "undefined" ? window.goat2Host?.token : undefined;
  const token = injected || (loc ? new URLSearchParams(loc.search).get("token") : null);
  return token && token.length > 0 ? token : null;
}
