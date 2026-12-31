// CPace over Ristretto255 with SHA-512 (draft-irtf-cfrg-cpace-14), initiator side: a short code becomes a strong key.
// The answering side is crates/goat2-host-screen/src/chrome_bridge/ws_bridge/cpace.rs.
import { ristretto255 } from "@noble/curves/ed25519";
import { concatBytes } from "@goat2/pen-protocol/client/bytes";

const { Point } = ristretto255;
const UTF8 = new TextEncoder();

export interface CpaceInput {
  readonly code: Uint8Array;
  readonly channel: Uint8Array;
  readonly sid: Uint8Array;
  readonly ada: Uint8Array;
}

/** The draft's `lv_cat`: each part after its LEB128 length. */
function lvCat(...parts: readonly Uint8Array[]): Uint8Array {
  return concatBytes(
    ...parts.flatMap((part) => {
      const length: number[] = [];
      let rest = part.length;
      for (; rest >= 0x80; rest >>= 7) length.push((rest & 0x7f) | 0x80);
      return [Uint8Array.of(...length, rest), part];
    }),
  );
}

async function sha512(data: Uint8Array): Promise<Uint8Array> {
  return new Uint8Array(await crypto.subtle.digest("SHA-512", new Uint8Array(data)));
}

/** This side's share for the secret `scalar`, and the key once the other side answered with its share and `adb`. */
export async function startCpace(input: CpaceInput, scalar: bigint) {
  const dsi = UTF8.encode("CPaceRistretto255");
  // Pads the code to fill SHA-512's first 128-byte block (draft section 7.1).
  const pad = new Uint8Array(Math.max(0, 127 - lvCat(dsi, input.code).length));
  const uniform = await sha512(lvCat(dsi, input.code, pad, input.channel, input.sid));
  const share = Point.hashToCurve(uniform).multiply(scalar).toBytes();
  return {
    share,
    /** Throws for a share that is no group element or is the identity. */
    async key(peerShare: Uint8Array, adb: Uint8Array): Promise<Uint8Array> {
      const peer = Point.fromBytes(peerShare);
      if (peer.equals(Point.ZERO)) throw new Error("The pairing answer is not valid.");
      const shared = peer.multiply(scalar).toBytes();
      const label = UTF8.encode("CPaceRistretto255_ISK");
      return sha512(lvCat(label, input.sid, shared, share, input.ada, peerShare, adb));
    },
  };
}

/** A secret scalar from 64 random bytes. */
export function randomScalar(wide: Uint8Array): bigint {
  const order = Point.Fn.ORDER;
  const value = wide.reduce((sum, byte) => (sum << 8n) | BigInt(byte), 0n);
  return (value % (order - 1n)) + 1n;
}
