import { parseUrl } from "./parseUrl.ts";
import { PRODUCTION_SCHEME } from "./mobileAppIdentity.ts";

/** Query parameter of a `goat2://pair` link that carries the server's pairing URL. */
export const MOBILE_PAIRING_URL_PARAM = "pairingUrl";

/** Every GOAT 2 channel scheme, plus legacy GOAT 1 and T3 Code schemes that older servers printed. */
const PAIRING_APP_LINK_PROTOCOL = /^(?:goat2?|t3code)(?:-[a-z]+)?:$/; // goat-rename: legacy

/**
 * Wraps a server pairing URL in the app's `goat2://pair` link for phone QR codes. Every build
 * gets the production scheme: the in-app scanner unwraps any GOAT 2 or legacy GOAT 1 / T3 Code
 * scheme, and the wrapped URL keeps its token in the fragment.
 */
export function buildMobilePairingLink(pairingUrl: string): string {
  const url = new URL(`${PRODUCTION_SCHEME}://pair`);
  url.searchParams.set(MOBILE_PAIRING_URL_PARAM, pairingUrl);
  return url.toString();
}

/** Reads the pairing URL out of a `goat2://pair` (or legacy GOAT 1 / T3 Code) link, or null for any other link. */
export function readPairingAppLink(value: string): string | null {
  const url = parseUrl(value);
  if (url === null) return null;
  if (!PAIRING_APP_LINK_PROTOCOL.test(url.protocol) || url.host !== "pair") return null;
  if (url.pathname !== "" && url.pathname !== "/") return null;
  return url.searchParams.get(MOBILE_PAIRING_URL_PARAM)?.trim() || null;
}
