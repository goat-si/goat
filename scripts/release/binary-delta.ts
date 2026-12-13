/**
 * Builds a format-1 binary delta (gzip of a G2D1 container) from a base installer to a target installer.
 * The desktop updater verifies the gzip bytes before it decompresses them (apps/desktop/src/updates/deltaOta.ts).
 */
import { createHash } from "node:crypto";
import { gzipSync } from "node:zlib";

export function createBinaryDeltaV1(base: Buffer, target: Buffer): Buffer {
  let prefix = 0;
  const limit = Math.min(base.length, target.length);
  while (prefix < limit && base[prefix] === target[prefix]) prefix += 1;
  const ops: Array<["c", number, number] | ["i", number]> = [];
  if (prefix > 0) ops.push(["c", 0, prefix]);
  if (prefix < target.length) ops.push(["i", target.length - prefix]);
  const header = Buffer.from(JSON.stringify({
    format: 1,
    baseSha256: createHash("sha256").update(base).digest("hex"),
    targetSha256: createHash("sha256").update(target).digest("hex"),
    targetSize: target.length,
    ops,
  }), "utf8");
  const headerLen = Buffer.alloc(4);
  headerLen.writeUInt32BE(header.length);
  return gzipSync(Buffer.concat([Buffer.from("G2D1"), headerLen, header, target.subarray(prefix)]));
}
