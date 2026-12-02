import { isPenPairingQrPayload } from "../../connection/penRelays";

export type PenPairingDeepLink =
  | { readonly valid: true; readonly payload: string }
  | { readonly valid: false };

/**
 * Normalizes the `pen` query param from an OS Camera deep-link (`goat2://pair?pen=<payload>`)
 * into a canonical Pen pairing payload string, or flags an invalid non-empty param.
 */
export function resolvePenPairingDeepLink(penParam: string | undefined): PenPairingDeepLink | null {
  const trimmed = penParam?.trim() ?? "";
  if (trimmed.length === 0) return null;
  if (isPenPairingQrPayload(trimmed)) {
    return { valid: true, payload: trimmed };
  }
  const reconstructed = `goat2://pair?pen=${trimmed}`;
  if (isPenPairingQrPayload(reconstructed)) {
    return { valid: true, payload: reconstructed };
  }
  return { valid: false };
}
