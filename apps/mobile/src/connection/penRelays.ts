import { decodePairQr, filterRelays } from "../../../../packages/v1/pen-protocol/src/client/pairing";

const PEN_PAIRING_QR_LINK_PATTERN = /^(goat|goat-dev|goat-preview):\/\/pair\?pen=[A-Za-z0-9_-]+$/;

/** Matches a GOAT Pen pairing QR link (matching packages/v1/pen-protocol/src/client/pairing.ts). */
export function isPenPairingQrPayload(input: string): boolean {
  return PEN_PAIRING_QR_LINK_PATTERN.test(input.trim());
}

// A caller that has not loaded the native channel list trusts no relays.
export const COMPILED_PEN_RELAYS: readonly string[] = Object.freeze([]);
let compiledPromise: Promise<readonly string[]> | undefined;
export function loadPenRelays(): Promise<readonly string[]> {
  return compiledPromise ??= import("@goat/mobile-pen-native").then((native) => native.allowedRelays());
}

export function allowedPenRelays(compiled: readonly string[], offered: readonly string[]): string[] {
  if (!compiled.length) throw new Error("this build has no Pen relay list");
  const relays = [...filterRelays(compiled, offered, [])];
  if (!relays.length) throw new Error("no allowed Pen relays");
  return relays;
}

export function decodeMobilePenPairQr(
  input: string | Uint8Array,
  options: { nowSeconds: number; compiledRelays?: readonly string[] },
) {
  const compiledRelays = options.compiledRelays ?? COMPILED_PEN_RELAYS;
  if (compiledRelays.length === 0) throw new Error("this build has no Pen relay list");
  return decodePairQr(input, { compiledRelays, nowSeconds: options.nowSeconds });
}
