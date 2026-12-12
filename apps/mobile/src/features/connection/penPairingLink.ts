import { MOBILE_APP_IDENTITY } from "@goat2/client/mobile-app-identity";

import { isPenPairingQrPayload } from "../../connection/penRelays";
import type { PenBuildChannel } from "./pairingClipboard";

export type PenPairingDeepLink =
  | { readonly valid: true; readonly payload: string }
  | { readonly valid: false };

/**
 * Normalizes the `pen` query param from an OS Camera deep-link (`goat2://pair?pen=<payload>`, or
 * `goat2-dev://` in the development build) into a canonical Pen pairing payload string, or flags an
 * invalid param. Only a link without the param (`goat2://pair`) is no pairing link; a present but empty
 * or blank one (`goat2://pair?pen=`) is invalid. A bare payload gets the scheme of this build's channel:
 * the OS only opens this build for its own scheme, and a payload rebuilt on another channel's scheme
 * fails the channel check.
 */
export function resolvePenPairingDeepLink(
  penParam: string | undefined,
  channel: PenBuildChannel | null,
): PenPairingDeepLink | null {
  if (penParam === undefined) return null;
  const trimmed = penParam.trim();
  if (trimmed.length === 0) return { valid: false };
  if (isPenPairingQrPayload(trimmed)) {
    return { valid: true, payload: trimmed };
  }
  const scheme = channel === "dev" ? MOBILE_APP_IDENTITY.development.scheme : MOBILE_APP_IDENTITY.production.scheme;
  const reconstructed = `${scheme}://pair?pen=${trimmed}`;
  if (isPenPairingQrPayload(reconstructed)) {
    return { valid: true, payload: reconstructed };
  }
  return { valid: false };
}

/**
 * One invite's identity whatever form it arrived in (`goat2://`, `goat://` or another accepted scheme, with
 * surrounding spaces): its `pen` payload. Two submissions with the same key carry the same one-time invite.
 */
export function penPairingInviteKey(input: string): string {
  const trimmed = input.trim();
  return /^[a-z0-9-]+:\/\/pair\?pen=([A-Za-z0-9_-]+)$/.exec(trimmed)?.[1] ?? trimmed;
}
