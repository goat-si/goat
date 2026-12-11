import { APP_SCHEMES } from "@goat2/client/mobile-app-identity";
import { MOBILE_PAIRING_URL_PARAM } from "@goat2/client/mobile-pairing-link";
import { readHostedPairingRequest } from "@goat2/shared/remote";
import * as Schema from "effect/Schema";

/** App-link protocols whose `pair` URL wraps a pairing URL; GOAT 1 and T3 Code schemes are kept for older QR codes. goat-rename: legacy */
const PAIRING_LINK_PROTOCOLS = new Set([
  ...APP_SCHEMES.map((scheme) => `${scheme}:`),
  "goat:",
  "goat-dev:",
  "goat-preview:",
  "t3code:",
  "t3code-dev:",
  "t3code-preview:",
]);

function isIpLiteral(host: string): boolean {
  try {
    const hostname = new URL(`http://${host}`).hostname.replace(/^\[|\]$/g, "");
    if (hostname.includes(":")) return true;

    const octets = hostname.split(".");
    return (
      octets.length === 4 &&
      octets.every((octet) => /^\d{1,3}$/.test(octet) && Number(octet) <= 255)
    );
  } catch {
    return false;
  }
}

export class PairingQrPayloadEmptyError extends Schema.TaggedError<PairingQrPayloadEmptyError>()(
  "PairingQrPayloadEmptyError",
  {},
) {
  override get message(): string {
    return "Scanned QR code did not contain a pairing URL.";
  }
}

/**
 * Address + Code is GOAT 1's hub pairing (an opaque code exchanged at the hub's /oauth/token), which a GOAT 2 computer
 * does not serve: GOAT 2 pairs a phone by QR or its goat2://pair link through Pen. The six-digit number GOAT 2 shows
 * confirms that pairing, and Pen's direct listener is on 47021 (47022 for Dev); typed here, either could never pair.
 */
export function looksLikeGoat2Pairing(host: string, code: string): boolean {
  if (/^\d{3} ?\d{3}$/.test(code.trim())) return true;
  const port = /:(\d+)\/?$/.exec(host.trim().split(/[?#]/, 1)[0] ?? "")?.[1];
  return port === "47021" || port === "47022";
}

export function buildPairingUrl(host: string, code: string): string {
  const h = host.trim();
  const c = code.trim();
  if (!h) return "";
  if (!c) return h;

  try {
    const url = new URL(h.includes("://") ? h : `${isIpLiteral(h) ? "http" : "https"}://${h}`);
    // The code goes to the address shown, so a query cannot name another destination.
    url.search = "";
    url.hash = new URLSearchParams([["token", c]]).toString();
    return url.toString();
  } catch {
    return `${h}#token=${c}`;
  }
}

export function parsePairingUrl(url: string): { host: string; code: string } {
  const trimmed = url.trim();
  if (!trimmed) return { host: "", code: "" };

  try {
    const parsed = new URL(trimmed);
    const hostedPairingRequest = readHostedPairingRequest(parsed);
    if (hostedPairingRequest) {
      return {
        host: hostedPairingRequest.host.replace(/\/$/, ""),
        code: hostedPairingRequest.token,
      };
    }

    const hashParams = new URLSearchParams(parsed.hash.slice(1));
    const hashToken = hashParams.get("token");
    const queryToken = parsed.searchParams.get("token");
    const code = hashToken || queryToken || "";

    parsed.hash = "";
    parsed.search = "";
    parsed.pathname = "/";
    return { host: parsed.toString().replace(/\/$/, ""), code };
  } catch {
    return { host: trimmed, code: "" };
  }
}

export function extractPairingUrlFromQrPayload(payload: string): string {
  const trimmed = payload.trim();
  if (!trimmed) {
    throw new PairingQrPayloadEmptyError({});
  }

  try {
    const url = new URL(trimmed);
    if (PAIRING_LINK_PROTOCOLS.has(url.protocol)) {
      const pairingUrl = url.searchParams.get(MOBILE_PAIRING_URL_PARAM)?.trim() ?? "";
      if (pairingUrl.length > 0) {
        return pairingUrl;
      }
    }
  } catch {}

  return trimmed;
}
