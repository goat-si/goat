import type { PenConnectionRegistration } from "@goat/client-runtime/connection";
import {
  executePenQrPairing,
  isPenPairingLink,
  parsePenPairingLink,
  type PairQr,
  type PairingView,
  type PenQrPairingResult,
  type RelaySocketFactory,
} from "@goat/client-runtime/connection/pen-pairing";
import { APP_SCHEMES } from "@goat/shared/mobileAppIdentity";
import { MOBILE_PAIRING_URL_PARAM } from "@goat/shared/mobilePairingLink";
import { readHostedPairingRequest } from "@goat/shared/remote";
import * as Schema from "effect/Schema";

export {
  isPenPairingLink,
  parsePenPairingLink,
  type PairQr,
  type PairingView,
  type PenQrPairingResult,
};

/** App-link protocols whose `pair` URL wraps a pairing URL; T3 Code's are kept for older QR codes. goat-rename: legacy */
const PAIRING_LINK_PROTOCOLS = new Set([
  ...APP_SCHEMES.map((scheme) => `${scheme}:`),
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
  if (isPenPairingLink(trimmed)) {
    return trimmed;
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

export async function pairViaPenQr(input: {
  readonly pairingLink: string;
  readonly device: {
    readonly name: string;
    readonly platform: string;
    readonly appVersion: string;
  };
  readonly register: (registration: PenConnectionRegistration) => Promise<unknown>;
  readonly onCode?: (code: string) => void;
  readonly onView?: (view: PairingView) => void;
  readonly relaySocketFactory?: RelaySocketFactory;
  readonly compiledRelays?: ReadonlyArray<string>;
  readonly nowSeconds?: number;
}): Promise<PenQrPairingResult> {
  const qr = parsePenPairingLink(input.pairingLink, {
    ...(input.compiledRelays === undefined ? {} : { compiledRelays: input.compiledRelays }),
    ...(input.nowSeconds === undefined ? {} : { nowSeconds: input.nowSeconds }),
  });
  const relaySocketFactory =
    input.relaySocketFactory ??
    (await import("../../connection/pen-transport")).getMobilePenRelaySocketFactory();
  if (relaySocketFactory === null) {
    throw new Error("Pen pairing requires a native build with GoatPenSocket enabled.");
  }
  const result = await executePenQrPairing({
    qr,
    relaySocketFactory,
    device: input.device,
    onView: (view) => {
      if (view.tag === "code") {
        input.onCode?.(view.code);
      }
      input.onView?.(view);
    },
  });
  if (result.status === "paired") {
    await input.register(result.registration);
  }
  return result;
}
