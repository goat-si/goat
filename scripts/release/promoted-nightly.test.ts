import * as NodeAssert from "node:assert/strict";
import * as NodeFS from "node:fs/promises";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

import {
  buildMockReleaseBundle,
  generateReleaseKeypairs,
} from "./promotion-test-fixtures.ts";
import {
  resolvePromotedNightlyMetadata,
  verifyPromotedNightly,
  writeReusableNightlyArtifacts,
  type PromotedNightlyRelease,
} from "./promoted-nightly.ts";

const TEST_SHA = "d23021ae6611223344556677889900aabbccddee";
const TEST_TAG = "goat2-v0.1.0-nightly.20261226.1";

function makeRelease(bundle: ReturnType<typeof buildMockReleaseBundle>): PromotedNightlyRelease {
  return {
    id: 42,
    tagName: bundle.tag,
    name: bundle.releaseName,
    draft: false,
    prerelease: true,
    publishedAt: "2026-12-26T00:00:00.000Z",
    assets: [...bundle.files.entries()].map(([name, bytes], id) => ({
      id: id + 1,
      name,
      browserDownloadUrl: `https://github.com/goat-si/goat2-releases/releases/download/${bundle.tag}/${name}`,
      size: bytes.byteLength,
    })),
  };
}

function copyFiles(bundle: ReturnType<typeof buildMockReleaseBundle>): Map<string, Uint8Array> {
  return new Map([...bundle.files.entries()].map(([name, bytes]) => [name, new Uint8Array(bytes)]));
}

async function makeVerifiedFixture(includeChannelSafeWebDist = true) {
  const keys = generateReleaseKeypairs();
  const bundle = buildMockReleaseBundle({
    tag: TEST_TAG,
    version: "0.1.0-nightly.20261226.1",
    channel: "nightly",
    sha: TEST_SHA,
    builtAt: "2026-12-26T00:00:00.000Z",
    serial: 100,
    keys,
    includeMldsa65: false,
    includeChannelSafeWebDist,
  });
  const release = makeRelease(bundle);
  const files = copyFiles(bundle);
  const verified = await verifyPromotedNightly({
    release,
    trustedPublicKeyPem: keys.ed25519PublicPem,
    nowMs: Date.parse("2026-12-26T01:00:00.000Z"),
    downloadAsset: async (asset) => files.get(asset.name) ?? new Uint8Array(),
  });
  return { bundle, keys, release, files, verified };
}

NodeTest.test("resolvePromotedNightlyMetadata binds nightly_tag to the signed manifest commit", async () => {
  const fixture = await makeVerifiedFixture();
  const shortSha = TEST_SHA.slice(0, 12);
  const manifestName = `goat2-release-manifest-nightly-0.1.0-nightly.20261226.1-${shortSha}.json`;
  const resolved = resolvePromotedNightlyMetadata(fixture.release, fixture.keys.ed25519PublicPem, {
    manifest: fixture.files.get(manifestName) as Uint8Array,
    sums: fixture.files.get("SHA256SUMS") as Uint8Array,
    signature: fixture.files.get("SHA256SUMS.sig") as Uint8Array,
    releasePublicKey: fixture.files.get("release-public-key.pem") as Uint8Array,
  });
  NodeAssert.equal(resolved.commit, TEST_SHA);
  NodeAssert.equal(resolved.tagName, TEST_TAG);
  NodeAssert.equal(resolved.baseVersion, "0.1.0");
});
NodeTest.test("promoted Nightly verification rejects a tampered signature or checked asset", async () => {
  const fixture = await makeVerifiedFixture();
  const tamperedSignature = new Map(fixture.files);
  const originalSignature = tamperedSignature.get("SHA256SUMS.sig") as Uint8Array;
  const forgedSignature = new Uint8Array(originalSignature);
  forgedSignature[0] = forgedSignature[0] === 0 ? 1 : 0;
  tamperedSignature.set("SHA256SUMS.sig", forgedSignature);
  await NodeAssert.rejects(
    () => verifyPromotedNightly({
      release: fixture.release,
      trustedPublicKeyPem: fixture.keys.ed25519PublicPem,
      downloadAsset: async (asset) => tamperedSignature.get(asset.name) ?? new Uint8Array(),
    }),
    /SHA256SUMS\.sig failed Ed25519 verification/,
  );

  const tamperedAsset = new Map(fixture.files);
  const webAsset = `goat2-web-dist-${TEST_SHA.slice(0, 12)}.tar.gz`;
  const originalWeb = tamperedAsset.get(webAsset) as Uint8Array;
  const forgedWeb = new Uint8Array(originalWeb);
  forgedWeb[0] = forgedWeb[0] === 0 ? 1 : 0;
  tamperedAsset.set(webAsset, forgedWeb);
  await NodeAssert.rejects(
    () => verifyPromotedNightly({
      release: fixture.release,
      trustedPublicKeyPem: fixture.keys.ed25519PublicPem,
      downloadAsset: async (asset) => tamperedAsset.get(asset.name) ?? new Uint8Array(),
    }),
    /SHA-256 mismatch/,
  );
});

NodeTest.test("promoted Nightly metadata rejects manifest and release-key tampering", async () => {
  const fixture = await makeVerifiedFixture();
  const shortSha = TEST_SHA.slice(0, 12);
  const manifestName = `goat2-release-manifest-nightly-0.1.0-nightly.20261226.1-${shortSha}.json`;
  const metadata = {
    manifest: fixture.files.get(manifestName) as Uint8Array,
    sums: fixture.files.get("SHA256SUMS") as Uint8Array,
    signature: fixture.files.get("SHA256SUMS.sig") as Uint8Array,
    releasePublicKey: fixture.files.get("release-public-key.pem") as Uint8Array,
  };
  const forgedManifestValue = JSON.parse(Buffer.from(metadata.manifest).toString("utf8")) as Record<string, unknown>;
  forgedManifestValue.commit = "f".repeat(40);
  const forgedManifest = Buffer.from(`${JSON.stringify(forgedManifestValue, null, 2)}\n`, "utf8");
  await NodeAssert.throws(
    () => resolvePromotedNightlyMetadata(fixture.release, fixture.keys.ed25519PublicPem, { ...metadata, manifest: forgedManifest }),
    /does not match its SHA256SUMS digest/,
  );
  const otherKeys = generateReleaseKeypairs();
  await NodeAssert.throws(
    () => resolvePromotedNightlyMetadata(fixture.release, otherKeys.ed25519PublicPem, metadata),
    /SHA256SUMS\.sig failed|release-public-key\.pem differs/,
  );
});

NodeTest.test("verified channel-safe web dist is reusable, while an older Nightly without it falls back", async () => {
  const withWeb = await makeVerifiedFixture(true);
  NodeAssert.equal(withWeb.verified.webDistAssetName, `goat2-web-dist-${TEST_SHA.slice(0, 12)}.tar.gz`);
  const outDir = await NodeFS.mkdtemp(NodePath.join(NodeOS.tmpdir(), "goat2-promoted-nightly-"));
  try {
    const written = await writeReusableNightlyArtifacts(withWeb.verified, outDir);
    NodeAssert.equal(written.webDistAssetName, withWeb.verified.webDistAssetName);
    await NodeFS.stat(NodePath.join(outDir, withWeb.verified.webDistAssetName as string));
  } finally {
    await NodeFS.rm(outDir, { recursive: true, force: true });
  }

  const withoutWeb = await makeVerifiedFixture(false);
  NodeAssert.equal(withoutWeb.verified.webDistAssetName, undefined);
});

NodeTest.test("ML-DSA-65 signatures verify when the trusted key is present and are required when policy enables them", async () => {
  const keys = generateReleaseKeypairs();
  const bundle = buildMockReleaseBundle({
    tag: TEST_TAG,
    version: "0.1.0-nightly.20261226.1",
    channel: "nightly",
    sha: TEST_SHA,
    builtAt: "2026-12-26T00:00:00.000Z",
    serial: 101,
    keys,
    includeMldsa65: true,
    includeChannelSafeWebDist: true,
  });
  const release = makeRelease(bundle);
  const files = copyFiles(bundle);
  const base = {
    release,
    trustedPublicKeyPem: keys.ed25519PublicPem,
    trustedMldsa65PublicKeyPem: keys.mldsa65PublicPem,
    requireMldsa65: true,
    downloadAsset: async (asset: { readonly name: string }) => files.get(asset.name) as Uint8Array,
  };
  await NodeAssert.doesNotReject(() => verifyPromotedNightly(base));
  await NodeAssert.rejects(
    () => verifyPromotedNightly({ ...base, trustedMldsa65PublicKeyPem: undefined }),
    /ML-DSA-65 key|ML-DSA-65 verification/,
  );
});

