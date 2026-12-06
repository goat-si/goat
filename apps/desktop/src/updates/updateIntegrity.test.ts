import assert from "node:assert/strict";
import { createHash, createSign, generateKeyPairSync, sign } from "node:crypto";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import {
  createElectronUpdaterAdapter,
  type UpdateFeedManifest,
} from "./ElectronUpdaterAdapter.ts";
import {
  DEFAULT_MAX_IN_MEMORY_ED25519_BYTES,
  keysRequireInMemoryEd25519,
  verifyDetachedSignatureFile,
} from "./updateIntegrity.ts";

const tempDirs: string[] = [];

async function makeTempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-update-integrity-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(async () => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir !== undefined) {
      await rm(dir, { recursive: true, force: true });
    }
  }
});

describe("Ed25519 detached signature size cap", () => {
  it("allows real desktop release artifacts over 256 MiB up to the 1 GiB default cap", async () => {
    const dir = await makeTempDir();
    const artifactPath = join(dir, "small-fixture.dmg");
    const payload = Buffer.from("signed-release-fixture");
    await writeFile(artifactPath, payload);
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const signature = sign(null, payload, privateKey);

    // Default cap must be 1 GiB (covers 357 MiB macOS DMG and ~300 MiB Linux tarballs).
    assert.equal(DEFAULT_MAX_IN_MEMORY_ED25519_BYTES, 1024 * 1024 * 1024);
    assert.equal(keysRequireInMemoryEd25519([pubPem]), true);

    // Passing a 357 MiB reported artifact size (matching 0.1.0-nightly.20261205.6 macOS DMG)
    // must NOT trip the old 256 MiB cap.
    const verified = await verifyDetachedSignatureFile(
      artifactPath,
      374_366_121,
      signature,
      [pubPem],
      "ed25519",
    );
    assert.equal(verified, true);

    // Artifacts above the 1 GiB cap are still rejected fail-closed.
    await assert.rejects(
      () =>
        verifyDetachedSignatureFile(
          artifactPath,
          DEFAULT_MAX_IN_MEMORY_ED25519_BYTES + 1,
          signature,
          [pubPem],
          "ed25519",
        ),
      /exceeds maximum in-memory size for Ed25519 verification/i,
    );
  });

  it("enforces maxEd25519Bytes against actual on-disk file size even if reported fileSizeBytes is smaller", async () => {
    const dir = await makeTempDir();
    const artifactPath = join(dir, "oversized-on-disk.dmg");
    const payload = Buffer.alloc(1024, 0x41);
    await writeFile(artifactPath, payload);
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const signature = sign(null, payload, privateKey);

    // Spoofed small fileSizeBytes (64) must not bypass the 512-byte cap when the file on disk is 1024 bytes.
    await assert.rejects(
      () =>
        verifyDetachedSignatureFile(
          artifactPath,
          64,
          signature,
          [pubPem],
          "ed25519",
          512,
        ),
      /exceeds maximum in-memory size for Ed25519 verification/i,
    );
  });

  it("fails fast before downloading an oversized Ed25519-only artifact, while allowing streaming ECDSA artifacts", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.alloc(256, 0x5a);
    const sha256 = createHash("sha256").update(payload).digest("hex");

    const { publicKey: edPub, privateKey: edPriv } = generateKeyPairSync("ed25519");
    const edPubPem = edPub.export({ type: "spki", format: "pem" }).toString();
    const edSigB64 = sign(null, payload, edPriv).toString("base64");

    let artifactFetches = 0;
    const manifest: UpdateFeedManifest = {
      version: "1.6.0",
      url: "https://updates.example.com/files/goat2-1.6.0.dmg",
      sha256,
      size: payload.byteLength,
      signature: edSigB64,
      signatureAlgorithm: "ed25519",
    };

    const edAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "ed-oversized"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [edPubPem],
      requireSignature: true,
      maxEd25519Bytes: 128,
      fetch: async (input) => {
        if (String(input).endsWith(".json")) {
          return new Response(JSON.stringify(manifest), { status: 200 });
        }
        artifactFetches += 1;
        return new Response(payload, {
          status: 200,
          headers: { "content-length": String(payload.byteLength) },
        });
      },
    });
    await edAdapter.checkForUpdates();
    await assert.rejects(
      () => edAdapter.downloadUpdate(),
      /exceeds maximum in-memory size for Ed25519 verification/i,
    );
    assert.equal(artifactFetches, 0, "oversized Ed25519-only artifact must fail fast before downloading");

    // Same payload succeeds cleanly through downloadUpdate AND quitAndInstall when within maxEd25519Bytes.
    let installedFile: string | null = null;
    const edWithinCap = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "ed-ok"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [edPubPem],
      requireSignature: true,
      maxEd25519Bytes: 256,
      installUpdate: async (file) => {
        installedFile = file;
      },
      fetch: async (input) => {
        if (String(input).endsWith(".json")) {
          return new Response(JSON.stringify(manifest), { status: 200 });
        }
        return new Response(payload, {
          status: 200,
          headers: { "content-length": String(payload.byteLength) },
        });
      },
    });
    await edWithinCap.checkForUpdates();
    const downloaded = await edWithinCap.downloadUpdate();
    assert.equal(downloaded.length, 1);
    await edWithinCap.quitAndInstall();
    assert.equal(installedFile, downloaded[0]);

    // Streaming ECDSA key is NOT blocked by maxEd25519Bytes.
    const { publicKey: ecPub, privateKey: ecPriv } = generateKeyPairSync("ec", { namedCurve: "P-256" });
    const ecPubPem = ecPub.export({ type: "spki", format: "pem" }).toString();
    const ecSigner = createSign("sha256");
    ecSigner.update(payload);
    const ecSigB64 = ecSigner.sign(ecPriv).toString("base64");
    const ecManifest: UpdateFeedManifest = {
      version: "1.6.0",
      url: "https://updates.example.com/files/goat2-1.6.0.dmg",
      sha256,
      size: payload.byteLength,
      signature: ecSigB64,
      signatureAlgorithm: "sha256",
    };
    const ecAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "ec-ok"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [ecPubPem],
      requireSignature: true,
      maxEd25519Bytes: 128,
      fetch: async (input) => {
        if (String(input).endsWith(".json")) {
          return new Response(JSON.stringify(ecManifest), { status: 200 });
        }
        return new Response(payload, {
          status: 200,
          headers: { "content-length": String(payload.byteLength) },
        });
      },
    });
    await ecAdapter.checkForUpdates();
    const ecFiles = await ecAdapter.downloadUpdate();
    assert.equal(ecFiles.length, 1);
  });
});
