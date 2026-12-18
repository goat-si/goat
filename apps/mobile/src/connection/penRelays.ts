import {
  decodePairQr,
  filterRelays,
  LEGACY_PAIR_LINK_SCHEMES,
  normalizeRelayOrigin,
  PAIR_LINK_SCHEMES,
} from "../../../../packages/pen-protocol/src/client/pairing";
import { resolveRustPenAdapter, type RustPenSocketAdapter } from "./penTransportBridge";

export const PEN_PAIRING_QR_SCHEMES: ReadonlySet<string> = new Set<string>([
  ...PAIR_LINK_SCHEMES,
  ...LEGACY_PAIR_LINK_SCHEMES,
]);
const PEN_PAIRING_QR_LINK_PATTERN = /^([a-z0-9-]+):\/\/pair\?pen=[A-Za-z0-9_-]+$/;

/** Matches a GOAT Pen pairing QR link (matching packages/pen-protocol/src/client/pairing.ts). */
export function isPenPairingQrPayload(input: string): boolean {
  const match = PEN_PAIRING_QR_LINK_PATTERN.exec(input.trim());
  return match?.[1] !== undefined && PEN_PAIRING_QR_SCHEMES.has(match[1]);
}

// A caller that has not loaded the native channel list trusts no relays.
export const COMPILED_PEN_RELAYS: readonly string[] = Object.freeze([]);
let compiledPromise: Promise<readonly string[]> | undefined;

/**
 * This build's compiled relay list, read once per JS runtime from Rust (goat2-client-ffi pen_compiled_relays, the
 * checked-in pen/internal/relays files). Mobile Pen L3-A: there is no Go list any more, so a build without the Rust
 * transport or its export, or an export that fails, rejects (fail closed) and the next call reads again.
 */
export function loadPenRelays(): Promise<readonly string[]> {
  return compiledPromise ??= (async () => {
    const rust = await resolveRustPenAdapter();
    const list = rust?.compiledRelays() ?? null;
    if (list === null) throw rustPenUnavailable("the relay list");
    return list;
  })().catch((error: unknown) => {
    compiledPromise = undefined;
    throw error;
  });
}

/** A Pen surface whose Rust native code this binary lacks: fail closed (L3-A has no Go fallback). */
export function rustPenUnavailable(what: string): Error {
  return Object.assign(new Error("ERR_PEN_RS_UNAVAILABLE: this build has no Rust Pen " + what), {
    code: "ERR_PEN_RS_UNAVAILABLE",
  });
}

/**
 * The list a Rust machine dial uses: from the module it dials with (a failing export fails the dial before it opens),
 * or the launch's list when that GoatPenRs predates the export (which then rejects too).
 */
export async function rustDialRelays(adapter: Pick<RustPenSocketAdapter, "compiledRelays">): Promise<readonly string[]> {
  return adapter.compiledRelays() ?? loadPenRelays();
}

export function resetPenRelaysForTests(): void {
  compiledPromise = undefined;
}

/** A relay's identity for deduplication: its wss origin (a trailing slash or the https spelling ignored), else its text. */
export function relayOriginKey(url: string): string {
  return normalizeRelayOrigin(url) ?? url.replace(/\/+$/, "");
}

/**
 * The offered relays this build dials. Empty is allowed only beside direct addresses: a machine paired from a pairing
 * QR v2 without a relay this app dials (CONTRACT v1.7) is reached on its addresses alone.
 */
export function allowedPenRelays(compiled: readonly string[], offered: readonly string[], direct: readonly string[] = [], allowCachedDirect = false): string[] {
  if (!compiled.length) throw new Error("this build has no Pen relay list");
  const relays = [...filterRelays(compiled, offered, [])];
  if (!relays.length && !direct.length && !allowCachedDirect) throw new Error("no allowed Pen relays");
  return relays;
}

/**
 * The relays a dial hands Go: allowedPenRelays, each spelled as the compiled list spells it (Go's pen/internal/relays:
 * https), as Go's relays.Allowed does. Go merges them with the relays the machine itself told this phone (https too) and
 * dedupes the two lists as plain text, so a wss spelling of the same origin was dialed a second time and the saved
 * order fell behind the machine's. Saved targets keep their wss origins; only the dial changes spelling.
 */
export function dialPenRelays(compiled: readonly string[], offered: readonly string[], direct: readonly string[] = [], allowCachedDirect = false): string[] {
  const spelled = new Map<string, string>();
  for (const url of compiled) {
    const origin = normalizeRelayOrigin(url);
    if (origin !== null && !spelled.has(origin)) spelled.set(origin, url.replace(/\/+$/, ""));
  }
  return allowedPenRelays(compiled, offered, direct, allowCachedDirect).map((origin) => spelled.get(origin) ?? origin);
}

export function decodeMobilePenPairQr(
  input: string | Uint8Array,
  options: { nowSeconds: number; compiledRelays?: readonly string[] },
) {
  const compiledRelays = options.compiledRelays ?? COMPILED_PEN_RELAYS;
  if (compiledRelays.length === 0) throw new Error("this build has no Pen relay list");
  return decodePairQr(input, { compiledRelays, nowSeconds: options.nowSeconds });
}
