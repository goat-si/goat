import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { describe, it } from "node:test";
import { createCanonicalManifestPayload, verifyDetachedSignatureBytes } from "../../apps/desktop/src/updates/updateIntegrity.ts";
import { canonicalDesktopFeedPayload, desktopFeedExpiresAt, signDesktopFeed } from "./desktop-feed.ts";
import type { UpdateFeedManifest } from "./release-types.ts";

describe("desktop feed signature (issue #4762)", () => {
  it("signs what the Desktop client verifies, channel and expiry included", () => {
    const { privateKey, publicKey } = generateKeyPairSync("ed25519");
    const privatePem = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
    const publicPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const feed: UpdateFeedManifest = {
      version: "0.2.0", releaseDate: "2026-12-03T08:00:00.000Z", releaseName: "GOAT 2 0.2.0", releaseNotes: "notes",
      platforms: { "darwin-arm64": { url: "https://example.com/a.dmg", sha256: "a".repeat(64), sha512: "b".repeat(128), size: 1, fileName: "a.dmg" } },
      channel: "latest", expiresAt: desktopFeedExpiresAt("2026-12-03T08:00:00.000Z"),
    };
    assert.equal(feed.expiresAt, "2027-12-03T08:00:00.000Z");
    // Written and read back as the release writes it, then checked with the client's own code.
    const written = JSON.parse(JSON.stringify(signDesktopFeed(feed, privatePem, [publicPem]), null, 2)) as Record<string, unknown>;
    assert.equal(written["manifestSignatureAlgorithm"], "ed25519");
    assert.deepEqual(createCanonicalManifestPayload(written), canonicalDesktopFeedPayload(written));
    const signature = Buffer.from(String(written["manifestSignature"]), "base64");
    assert.equal(verifyDetachedSignatureBytes(createCanonicalManifestPayload(written), signature, [publicPem], "ed25519"), true);
    for (const tampered of [{ expiresAt: "2099-01-01T00:00:00.000Z" }, { channel: "nightly" }, { version: "0.1.0" }]) {
      const payload = createCanonicalManifestPayload({ ...written, ...tampered });
      assert.equal(verifyDetachedSignatureBytes(payload, signature, [publicPem], "ed25519"), false);
    }
    // A bundled key that does not match the signing key stops the release.
    const stranger = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();
    assert.throws(() => signDesktopFeed(feed, privatePem, [publicPem, stranger]), /does not verify/u);
  });
});
