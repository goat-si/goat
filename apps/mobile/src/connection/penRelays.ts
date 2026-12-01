import {
  decodePairQr,
  filterRelays,
  LEGACY_PAIR_LINK_SCHEMES,
  PAIR_LINK_SCHEMES,
} from "../../../../packages/v1/pen-protocol/src/client/pairing";

const PEN_PAIRING_QR_SCHEMES = new Set<string>([
  ...PAIR_LINK_SCHEMES,
  ...LEGACY_PAIR_LINK_SCHEMES,
]);
const PEN_PAIRING_QR_LINK_PATTERN = /^([a-z0-9-]+):\/\/pair\?pen=[A-Za-z0-9_-]+$/;

/** Matches a GOAT Pen pairing QR link (matching packages/v1/pen-protocol/src/client/pairing.ts). */
export function isPenPairingQrPayload(input: string): boolean {
  const match = PEN_PAIRING_QR_LINK_PATTERN.exec(input.trim());
  return match?.[1] !== undefined && PEN_PAIRING_QR_SCHEMES.has(match[1]);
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
