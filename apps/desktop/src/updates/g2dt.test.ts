import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { deflateSync } from "node:zlib";
import { DEFAULT_G2DT_LIMITS, DeltaFallback, G2DT_OP_ADD, G2DT_OP_COPY, G2DT_OP_INSERT, applyG2dtPatch, encodeG2dtHeader, encodeVarint, type G2dtLimits } from "./g2dt.ts";

const digest = (bytes: Uint8Array): Buffer => createHash("sha256").update(bytes).digest();
const BASE = Buffer.from("the base file, long enough to copy from");

function op(tag: number, numbers: readonly number[], literal: Uint8Array = Buffer.alloc(0)): Buffer {
  const head = [tag];
  for (const value of numbers) encodeVarint(value, head);
  return Buffer.concat([Buffer.from(head), literal]);
}

interface PatchParts {
  readonly ops: readonly Buffer[];
  readonly target: Buffer;
  readonly opCount?: number;
  readonly payload?: (raw: Buffer) => Buffer;
  readonly compression?: number;
  readonly edit?: (patch: Buffer) => void;
}

function build({ ops, target, opCount = ops.length, payload = deflateSync, compression = 1, edit }: PatchParts): Buffer {
  const body = payload(Buffer.concat(ops));
  const patch = Buffer.concat([
    encodeG2dtHeader({ compression, baseSha256: digest(BASE), baseSize: BASE.length, targetSha256: digest(target), targetSize: target.length, opCount, payloadLen: body.length }),
    body,
  ]);
  edit?.(patch);
  return patch;
}

/** Applies `patch` with matching pins; answers the rebuilt bytes and checks that a failure leaves no file. */
async function apply(patch: Buffer, target: Buffer, limits: Partial<G2dtLimits> = {}, prepare?: (dir: string) => Promise<void>): Promise<Buffer> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-g2dt-"));
  try {
    const [basePath, patchPath, outPath] = [join(dir, "base"), join(dir, "patch"), join(dir, "out")];
    await writeFile(basePath, BASE);
    await writeFile(patchPath, patch);
    await prepare?.(dir);
    try {
      const done = await applyG2dtPatch({
        basePath, patchPath, outPath, limits: { ...DEFAULT_G2DT_LIMITS, ...limits },
        pins: {
          patchSha256: digest(patch).toString("hex"), patchSize: patch.length, baseSha256: digest(BASE).toString("hex"),
          targetSha256: digest(target).toString("hex"), targetSize: target.length,
        },
      });
      const rebuilt = await readFile(outPath);
      assert.equal(done.sha512, createHash("sha512").update(rebuilt).digest("hex"));
      return rebuilt;
    } catch (error) {
      assert.ok(!(await readdir(dir)).includes("out"), "a failure leaves no output");
      throw error;
    }
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

const TARGET = Buffer.concat([BASE.subarray(4, 8), Buffer.from("new"), BASE.subarray(0, 3).map((byte) => byte + 200)]);
const OPS = [op(G2DT_OP_COPY, [4, 4]), op(G2DT_OP_INSERT, [3], Buffer.from("new")), op(G2DT_OP_ADD, [0, 3], Buffer.alloc(3, 200))];

test("copy, insert and add rebuild the target, compressed or not", async () => {
  assert.deepEqual(await apply(build({ ops: OPS, target: TARGET }), TARGET), TARGET);
  assert.deepEqual(await apply(build({ ops: OPS, target: TARGET, compression: 0, payload: (raw) => raw }), TARGET), TARGET);
  assert.deepEqual(await apply(build({ ops: [], target: Buffer.alloc(0) }), Buffer.alloc(0)), Buffer.alloc(0));
});

test("every malformed or oversized patch is a fallback and leaves nothing behind", async () => {
  const bad: ReadonlyArray<readonly [string, RegExp, Buffer, Partial<G2dtLimits>?]> = [
    ["magic", /magic/u, build({ ops: OPS, target: TARGET, edit: (patch) => patch.fill(0x58, 0, 1) })],
    ["version", /format version: 2/u, build({ ops: OPS, target: TARGET, edit: (patch) => { patch.writeUInt16LE(2, 4); } })],
    ["compression", /compression kind/u, build({ ops: OPS, target: TARGET, compression: 7 })],
    ["flags", /flags/u, build({ ops: OPS, target: TARGET, edit: (patch) => { patch[7] = 1; } })],
    ["header size beyond 2^53", /out of range/u, build({ ops: OPS, target: TARGET, edit: (patch) => { patch.writeBigUInt64LE(1n << 60n, 40); } })],
    ["payload length", /payload length/u, build({ ops: OPS, target: TARGET, edit: (patch) => { patch.writeBigUInt64LE(1n, 96); } })],
    ["unknown op", /opcode/u, build({ ops: [op(9, [1])], target: TARGET })],
    ["empty op", /zero-length/u, build({ ops: [op(G2DT_OP_COPY, [0, 0])], target: TARGET })],
    ["copy past the base", /past the base/u, build({ ops: [op(G2DT_OP_COPY, [BASE.length - 1, 2])], target: TARGET })],
    ["write past the target", /past the target/u, build({ ops: [op(G2DT_OP_COPY, [0, TARGET.length + 1])], target: TARGET })],
    ["overlong varint", /non-canonical/u, build({ ops: [Buffer.from([G2DT_OP_COPY, 0x80, 0x00, 1])], target: TARGET })],
    ["varint over 64 bits", /varint/u, build({ ops: [Buffer.from([G2DT_OP_INSERT, ...Array<number>(10).fill(0xff)])], target: TARGET })],
    ["missing ops", /truncated/u, build({ ops: OPS, target: TARGET, opCount: 4 })],
    ["extra ops", /trailing bytes/u, build({ ops: OPS, target: TARGET, opCount: 2 })],
    ["truncated literal", /truncated/u, build({ ops: [op(G2DT_OP_INSERT, [5], Buffer.from("ab"))], target: TARGET })],
    ["wrong bytes", /does not match the delta target/u, build({ ops: [op(G2DT_OP_INSERT, [TARGET.length], Buffer.alloc(TARGET.length))], target: TARGET })],
    ["bytes after the zlib stream", /trailing compressed/u, build({ ops: OPS, target: TARGET, payload: (raw) => Buffer.concat([deflateSync(raw), Buffer.from("tail")]) })],
    ["zlib checksum", /corrupt delta payload/u, build({ ops: OPS, target: TARGET, edit: (patch) => { patch[patch.length - 1] = (patch[patch.length - 1] ?? 0) ^ 1; } })],
    ["cut zlib stream", /corrupt delta payload/u, build({ ops: OPS, target: TARGET, payload: (raw) => deflateSync(raw).subarray(0, -6) })],
    ["op limit", /resource limit/u, build({ ops: OPS, target: TARGET }), { maxOps: 2 }],
    ["output limit", /resource limit/u, build({ ops: OPS, target: TARGET }), { maxOutputBytes: 5 }],
    ["decompressed limit", /decompressed limit/u, build({ ops: OPS, target: TARGET }), { maxDecompressedBytes: 6 }],
    ["patch limit", /size limit/u, build({ ops: OPS, target: TARGET }), { maxPatchBytes: 50 }],
  ];
  for (const [name, message, patch, limits] of bad) {
    await assert.rejects(apply(patch, TARGET, limits), (error: unknown) => {
      assert.ok(error instanceof DeltaFallback, `${name}: ${String(error)}`);
      assert.match(error.message, message, name);
      return true;
    });
  }
});

test("a changed or linked base and a changed patch are refused before anything is written", async () => {
  const patch = build({ ops: OPS, target: TARGET });
  await assert.rejects(apply(patch, TARGET, {}, (dir) => writeFile(join(dir, "base"), Buffer.from(BASE).fill(0, 0, 1))), /base file does not match/u);
  await assert.rejects(apply(patch, TARGET, {}, (dir) => writeFile(join(dir, "patch"), Buffer.from(patch).fill(0, 0, 1))), /patch digest/u);
  if (process.platform === "win32") return;
  await assert.rejects(apply(patch, TARGET, {}, async (dir) => {
    await writeFile(join(dir, "real"), BASE);
    await rm(join(dir, "base"));
    await symlink(join(dir, "real"), join(dir, "base"));
  }), /not a regular file/u);
});
