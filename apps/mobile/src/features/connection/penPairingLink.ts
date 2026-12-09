import { isPenPairingQrPayload } from "../../connection/penRelays";

export type PenPairingDeepLink =
  | { readonly valid: true; readonly payload: string }
  | { readonly valid: false };

/**
 * Normalizes the `pen` query param from an OS Camera deep-link (`goat2://pair?pen=<payload>`)
 * into a canonical Pen pairing payload string, or flags an invalid non-empty param.
 */
export function resolvePenPairingDeepLink(
  penParam: string | undefined,
  channel: "dev" | "release" | null = "release",
): PenPairingDeepLink | null {
  const trimmed = penParam?.trim() ?? "";
  if (trimmed.length === 0) return null;
  if (isPenPairingQrPayload(trimmed)) {
    return { valid: true, payload: trimmed };
  }
  const scheme = channel === "dev" ? "goat2-dev" : "goat2";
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
