import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { createBinaryDeltaV1 } from "../../../../scripts/release/binary-delta.ts";
import { applyVerifiedDelta, DeltaFallback, parseDeltaFromManifest, type DeltaOffer } from "./deltaOta.ts";

const policy = { allowLoopbackHttp: false };

function sha256(bytes: Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function body(bytes: Buffer): Response {
  return new Response(new Uint8Array(bytes));
}

async function withDir(fn: (dir: string) => Promise<void>): Promise<void> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-delta-"));
  try {
    await fn(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

function fixture() {
  const base = Buffer.from("hello-base-installer-v1");
  const target = Buffer.from("hello-base-installer-v2-more");
  const patch = createBinaryDeltaV1(base, target);
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const pem = publicKey.export({ type: "spki", format: "pem" }).toString();
  const delta: DeltaOffer = {
    url: "https://updates.example/app.delta",
    sha256: sha256(patch),
    sha512Hex: null,
    signature: sign(null, patch, privateKey),
    signatureAlgorithm: null,
    baseSha256: sha256(base),
    size: patch.length,
  };
  return { base, target, patch, pem, delta };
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

test("reconstruction writes a new scratch file and a leftover partial stays untouched", async () => {
  await withDir(async (dir) => {
    const { base, target, patch, pem, delta } = fixture();
    await writeFile(join(dir, "base.bin"), base);
    await writeFile(join(dir, "GOAT.dmg.part"), "resume-me");
    const out = await applyVerifiedDelta({
      delta, urlPolicy: policy, cacheDir: dir, basePath: join(dir, "base.bin"),
      expectedSha256: sha256(target), expectedSha512Hex: null, expectedSize: target.length,
      requirePatchSignature: true, trustedPublicKeysPem: [pem], maxBytes: 1024 * 1024,
      fetchValidated: async () => body(patch),
    });
    assert.deepEqual(await readFile(out), target);
    assert.equal(await readFile(join(dir, "GOAT.dmg.part"), "utf8"), "resume-me");
  });
});

test("a bad signature never inflates the patch and leaves no file behind", async () => {
  await withDir(async (dir) => {
    const { base, target, pem, delta } = fixture();
    await writeFile(join(dir, "base.bin"), base);
    const junk = Buffer.from("not-gzip");
    await assert.rejects(
      () => applyVerifiedDelta({
        delta: { ...delta, sha256: sha256(junk), size: junk.length },
        urlPolicy: policy, cacheDir: dir, basePath: join(dir, "base.bin"),
        expectedSha256: sha256(target), expectedSha512Hex: null, expectedSize: target.length,
        requirePatchSignature: true, trustedPublicKeysPem: [pem], maxBytes: 1024 * 1024,
        fetchValidated: async () => body(junk),
      }),
      (error: unknown) => error instanceof DeltaFallback && /signature/.test(error.message),
    );
    assert.deepEqual((await readdir(dir)).sort(), ["base.bin"]);
  });
});

test("a body longer than the declared size is cut off while it streams", async () => {
  await withDir(async (dir) => {
    const { base, target, patch, pem, delta } = fixture();
    await writeFile(join(dir, "base.bin"), base);
    await assert.rejects(
      () => applyVerifiedDelta({
        delta, urlPolicy: policy, cacheDir: dir, basePath: join(dir, "base.bin"),
        expectedSha256: sha256(target), expectedSha512Hex: null, expectedSize: target.length,
        requirePatchSignature: false, trustedPublicKeysPem: [pem], maxBytes: 1024 * 1024,
        fetchValidated: async () => body(Buffer.concat([patch, Buffer.alloc(4096)])),
      }),
      (error: unknown) => error instanceof DeltaFallback && /declared size/.test(error.message),
    );
  });
});

test("a container whose target size differs from the installer is refused before allocating", async () => {
  await withDir(async (dir) => {
    const { base, target, patch, pem, delta } = fixture();
    await writeFile(join(dir, "base.bin"), base);
    await assert.rejects(
      () => applyVerifiedDelta({
        delta, urlPolicy: policy, cacheDir: dir, basePath: join(dir, "base.bin"),
        expectedSha256: null, expectedSha512Hex: null, expectedSize: target.length + 1,
        requirePatchSignature: true, trustedPublicKeysPem: [pem], maxBytes: 1024 * 1024,
        fetchValidated: async () => body(patch),
      }),
      (error: unknown) => error instanceof DeltaFallback && /target size/.test(error.message),
    );
  });
});

test("an unsigned manifest does not fetch a delta that has no signature", async () => {
  await withDir(async (dir) => {
    let fetches = 0;
    await assert.rejects(
      () => applyVerifiedDelta({
        delta: { url: "https://updates.example/app.delta", sha256: "ab".repeat(32), sha512Hex: null, signature: null, signatureAlgorithm: null, baseSha256: "cd".repeat(32), size: 4 },
        urlPolicy: policy, cacheDir: dir, basePath: join(dir, "missing"),
        expectedSha256: null, expectedSha512Hex: null, expectedSize: 4,
        requirePatchSignature: true, trustedPublicKeysPem: [], maxBytes: 1024,
        fetchValidated: async () => {
          fetches += 1;
          return new Response("nope");
        },
      }),
      (error: unknown) => error instanceof DeltaFallback,
    );
    assert.equal(fetches, 0);
  });
});
