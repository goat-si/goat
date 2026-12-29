import { desktopHostEndpoint } from "./desktopHostEndpoint.ts";
import { isHostedBrowserOrigin } from "../hosted/hostedRuntime.ts";

// Keep the scrubbed token in memory for StrictMode remounts and later HTTP and WebSocket requests.
let capturedWindowAuthToken: string | null = null;

/** Hosted origins without a desktop preload must ignore URL host and token overrides. */
function isHostedOriginWithoutInjectedHost(loc?: Location): boolean {
  if (desktopHostEndpoint() !== null) return false;
  return loc?.hostname !== undefined ? isHostedBrowserOrigin(loc) : isHostedBrowserOrigin();
}

function decodeComponentSafe(raw: string): string {
  try {
    return decodeURIComponent(raw.replace(/\+/g, " "));
  } catch {
    return raw;
  }
}

function extractAndStripHashToken(hash: string): {
  readonly token: string | null;
  readonly nextHash: string;
  readonly hadToken: boolean;
} {
  if (!hash || hash === "#") {
    return { token: null, nextHash: hash, hadToken: false };
  }
  const raw = hash.startsWith("#") ? hash.slice(1) : hash;
  const parts = raw.split("&");
  let token: string | null = null;
  let hadToken = false;
  const kept: string[] = [];

  for (const part of parts) {
    const eqIdx = part.indexOf("=");
    const rawKey = eqIdx >= 0 ? part.slice(0, eqIdx) : part;
    if (decodeComponentSafe(rawKey) === "token") {
      hadToken = true;
      if (eqIdx >= 0 && token === null) {
        const decoded = decodeComponentSafe(part.slice(eqIdx + 1));
        if (decoded.length > 0) token = decoded;
      }
      continue;
    }
    kept.push(part);
  }

  if (!hadToken) {
    return { token: null, nextHash: hash, hadToken: false };
  }
  return {
    token,
    nextHash: kept.length > 0 ? `#${kept.join("&")}` : "",
    hadToken: true,
  };
}

/** Prefer the fragment token. On the live window, immediately strip tokens from both query and fragment
 * with replaceState, preserving the path and unrelated parameters. */
export function captureLocationAuthToken(
  loc: Location | undefined = typeof window !== "undefined" ? window.location : undefined,
): string | null {
  if (!loc) return null;
  const isWindowLocation = typeof window !== "undefined" && loc === window.location;

  const rawSearch = typeof loc.search === "string" ? loc.search : "";
  const rawHash = typeof loc.hash === "string" ? loc.hash : "";

  const searchParams = new URLSearchParams(rawSearch);
  const hadSearchToken = searchParams.has("token");
  const searchToken = hadSearchToken
    ? (searchParams.getAll("token").find((value) => value.length > 0) ?? null)
    : null;
  if (hadSearchToken) {
    searchParams.delete("token");
  }

  const { token: hashToken, nextHash, hadToken: hadHashToken } = extractAndStripHashToken(rawHash);
  const freshToken = hashToken ?? searchToken;
  const hostedNoInjected = isHostedOriginWithoutInjectedHost(loc);

  if (isWindowLocation) {
    if (!hostedNoInjected && freshToken !== null) {
      capturedWindowAuthToken = freshToken;
    }
    if ((hadSearchToken || hadHashToken) && typeof window.history?.replaceState === "function") {
      const pathname = typeof loc.pathname === "string" && loc.pathname.length > 0 ? loc.pathname : "/";
      const nextSearch = hadSearchToken
        ? (searchParams.toString().length > 0 ? `?${searchParams.toString()}` : "")
        : rawSearch;
      const scrubbedUrl = `${pathname}${nextSearch}${nextHash}`;
      try {
        window.history.replaceState(window.history.state, "", scrubbedUrl);
      } catch {
        // Sandboxed or opaque origins may forbid history.replaceState; keep the captured in-memory token.
      }
    }
    return hostedNoInjected ? null : capturedWindowAuthToken;
  }

  return hostedNoInjected ? null : freshToken;
}

/** Test-only helper to clear the in-memory captured URL token between isolated test cases. */
export function resetCapturedHostAuthTokenForTest(): void {
  capturedWindowAuthToken = null;
}

/** The host HTTP origin from its WebSocket URL; null for the in-page fake host. */
export function hostHttpBase(loc: Location | undefined = typeof window !== "undefined" ? window.location : undefined): string | null {
  // The desktop endpoint is read live (P4-A): the page loads before the host is ready and is not reloaded for it.
  const desktopWs = desktopHostEndpoint()?.wsUrl;
  const ws = desktopWs ??
    (isHostedOriginWithoutInjectedHost(loc) ? null : (loc ? new URLSearchParams(loc.search).get("host") : null));
  if (!ws) return null;
  try {
    const url = new URL(ws);
    if (url.protocol !== "ws:" && url.protocol !== "wss:" && url.protocol !== "http:" && url.protocol !== "https:") return null;
    url.protocol = url.protocol === "wss:" || url.protocol === "https:" ? "https:" : "http:";
    return url.origin;
  } catch { return null; }
}

/** The host UI bearer token from desktop preload or captured `#token=` / `?token=`; null when absent. */
export function hostAuthToken(loc: Location | undefined = typeof window !== "undefined" ? window.location : undefined): string | null {
  const urlToken = captureLocationAuthToken(loc);
  const injected = desktopHostEndpoint()?.token;
  if (injected && injected.length > 0) return injected;
  if (isHostedOriginWithoutInjectedHost(loc)) return null;
  return urlToken && urlToken.length > 0 ? urlToken : null;
}
