import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createBinaryDeltaV1 } from "../../../../scripts/release/binary-delta.ts";
import { applyVerifiedDelta, DeltaFallback, parseDeltaFromManifest } from "./deltaOta.ts";

const policy = { allowLoopbackHttp: false };

function sha256(bytes: Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

test("a private delta url is dropped instead of being fetched", () => {
  const manifestUrl = new URL("https://updates.example/latest.json");
  const dropped = parseDeltaFromManifest(
    {},
    { delta: { url: "http://127.0.0.1/patch", sha256: "a".repeat(64), baseSha256: "b".repeat(64), size: 4 } },
    manifestUrl,
    policy,
  );
  assert.equal(dropped, undefined);
  const kept = parseDeltaFromManifest(
    {},
    { delta: { url: "https://updates.example/patch", sha256: "ab".repeat(32), baseSha256: "cd".repeat(32), size: 8 } },
    manifestUrl,
    policy,
  );
  assert.equal(kept?.url, "https://updates.example/patch");
});

test("reconstruction matches the target and a bad signature never inflates the patch", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-delta-"));
  try {
    const base = Buffer.from("hello-base-installer-v1");
    const target = Buffer.from("hello-base-installer-v2-more");
    const patch = createBinaryDeltaV1(base, target);
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const signature = sign(null, patch, privateKey);
    await writeFile(join(dir, "base.bin"), base);
    const dest = join(dir, "out.bin");
    let fetches = 0;
    await applyVerifiedDelta({
      delta: {
        url: "https://updates.example/app.delta",
        sha256: sha256(patch),
        sha512Hex: null,
        signature,
        signatureAlgorithm: null,
        baseSha256: sha256(base),
        size: patch.length,
      },
      urlPolicy: policy,
      cacheDir: dir,
      destinationPath: dest,
      basePath: join(dir, "base.bin"),
      expectedSha256: sha256(target),
      expectedSha512Hex: null,
      expectedSize: target.length,
      requirePatchSignature: true,
      trustedPublicKeysPem: [pem],
      maxBytes: 1024 * 1024,
      fetchValidated: async () => {
        fetches += 1;
        return new Response(new Uint8Array(patch));
      },
    });
    assert.equal(fetches, 1);
    assert.deepEqual(await readFile(dest), target);

    const badDest = join(dir, "bad.bin");
    await assert.rejects(
      () => applyVerifiedDelta({
        delta: {
          url: "https://updates.example/app.delta",
          sha256: sha256(Buffer.from("not-gzip")),
          sha512Hex: null,
          signature,
          signatureAlgorithm: null,
          baseSha256: sha256(base),
          size: 8,
        },
        urlPolicy: policy,
        cacheDir: dir,
        destinationPath: badDest,
        basePath: join(dir, "base.bin"),
        expectedSha256: sha256(target),
        expectedSha512Hex: null,
        expectedSize: target.length,
        requirePatchSignature: true,
        trustedPublicKeysPem: [pem],
        maxBytes: 1024 * 1024,
        fetchValidated: async () => new Response(Buffer.from("not-gzip")),
      }),
      (error: unknown) => error instanceof DeltaFallback && /signature|digest/.test(error.message),
    );
    await assert.rejects(readFile(badDest));
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("an unsigned manifest does not fetch a delta that has no signature", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-delta-nosig-"));
  try {
    let fetches = 0;
    await assert.rejects(
      () => applyVerifiedDelta({
        delta: {
          url: "https://updates.example/app.delta",
          sha256: "ab".repeat(32),
          sha512Hex: null,
          signature: null,
          signatureAlgorithm: null,
          baseSha256: "cd".repeat(32),
          size: 4,
        },
        urlPolicy: policy,
        cacheDir: dir,
        destinationPath: join(dir, "out.bin"),
        basePath: join(dir, "missing"),
        expectedSha256: null,
        expectedSha512Hex: null,
        expectedSize: 4,
        requirePatchSignature: true,
        trustedPublicKeysPem: [],
        maxBytes: 1024,
        fetchValidated: async () => {
          fetches += 1;
          return new Response("nope");
        },
      }),
      (error: unknown) => error instanceof DeltaFallback,
    );
    assert.equal(fetches, 0);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
