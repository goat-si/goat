import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { describe, it } from "node:test";
import { createCanonicalManifestPayload, verifyDetachedSignatureBytes } from "../../apps/desktop/src/updates/updateIntegrity.ts";
import { canonicalDesktopFeedPayload, desktopFeedExpiresAt, desktopFeedRollout, desktopFeedSerial, signDesktopFeed, validateDesktopFeedMinOs } from "./desktop-feed.ts";
import type { UpdateFeedManifest } from "./release-types.ts";

describe("desktop feed signature (issue #4762)", () => {
  it("signs what the Desktop client verifies, channel, serial, minOs and expiry included", () => {
    const { privateKey, publicKey } = generateKeyPairSync("ed25519");
    const privatePem = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
    const publicPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const serial = desktopFeedSerial("2026-12-03T08:00:00.000Z");
    assert.equal(serial, Math.floor(Date.parse("2026-12-03T08:00:00.000Z") / 1000));
    assert.ok(desktopFeedSerial("2026-12-03T08:00:01.000Z") > serial);
    assert.equal(validateDesktopFeedMinOs("13.5"), "13.5");
    assert.throws(() => validateDesktopFeedMinOs("invalid"), /Invalid minOs/u);
    const feed: UpdateFeedManifest = {
      version: "0.2.0", releaseDate: "2026-12-03T08:00:00.000Z", releaseName: "GOAT 2 0.2.0", releaseNotes: "notes",
      platforms: { "darwin-arm64": { url: "https://example.com/a.dmg", sha256: "a".repeat(64), sha512: "b".repeat(128), size: 1, fileName: "a.dmg", minOs: "13.5" } },
      channel: "latest", serial, expiresAt: desktopFeedExpiresAt("2026-12-03T08:00:00.000Z"),
    };
    assert.equal(feed.expiresAt, "2027-12-03T08:00:00.000Z");
    // Written and read back as the release writes it, then checked with the client's own code.
    const written = JSON.parse(JSON.stringify(signDesktopFeed(feed, privatePem, [publicPem]), null, 2)) as Record<string, unknown>;
    assert.equal(written["manifestSignatureAlgorithm"], "ed25519");
    assert.equal(written["serial"], serial);
    assert.deepEqual(createCanonicalManifestPayload(written), canonicalDesktopFeedPayload(written));
    const signature = Buffer.from(String(written["manifestSignature"]), "base64");
    assert.equal(verifyDetachedSignatureBytes(createCanonicalManifestPayload(written), signature, [publicPem], "ed25519"), true);
    for (const tampered of [
      { expiresAt: "2099-01-01T00:00:00.000Z" },
      { channel: "nightly" },
      { version: "0.1.0" },
      { serial: serial - 1 },
      { platforms: { "darwin-arm64": { ...feed.platforms["darwin-arm64"], minOs: "13.0" } } },
    ]) {
      const payload = createCanonicalManifestPayload({ ...written, ...tampered });
      assert.equal(verifyDetachedSignatureBytes(payload, signature, [publicPem], "ed25519"), false);
    }
    assert.throws(
      () => signDesktopFeed({ ...feed, minOs: "not-a-version" }, privatePem, [publicPem]),
      /Invalid minOs/u,
    );
    // Rotation accepts either trusted key and rejects an unrelated key set.
    const stranger = generateKeyPairSync("ed25519").publicKey.export({ type: "spki", format: "pem" }).toString();
    assert.doesNotThrow(() => signDesktopFeed(feed, privatePem, [stranger, publicPem]));
    assert.doesNotThrow(() => signDesktopFeed(feed, privatePem, [publicPem, stranger]));
    assert.throws(() => signDesktopFeed(feed, privatePem, [stranger]), /does not verify/u);
    assert.throws(() => signDesktopFeed(feed, privatePem, []), /does not verify/u);
  });

  it("signs a rollout window and refuses one the client would refuse", () => {
    const builtAt = "2026-12-25T00:00:00.000Z";
    const { privateKey, publicKey } = generateKeyPairSync("ed25519");
    const privatePem = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
    const publicPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const feed = {
      version: "0.3.0", releaseDate: builtAt, releaseName: "GOAT 2 0.3.0", releaseNotes: "notes", platforms: {},
      channel: "latest" as const, serial: desktopFeedSerial(builtAt), expiresAt: desktopFeedExpiresAt(builtAt),
    };
    assert.deepEqual(desktopFeedRollout(builtAt, "48"), { rollout: { from: builtAt, until: "2026-12-27T00:00:00.000Z" } });
    for (const none of [undefined, "", "  ", "0"]) assert.deepEqual(desktopFeedRollout(builtAt, none), {});
    for (const bad of ["-1", "1.5", "a day", "721", "048", "1e2"]) assert.throws(() => desktopFeedRollout(builtAt, bad), /GOAT2_DESKTOP_ROLLOUT_HOURS/u, bad);
    const signed = signDesktopFeed({ ...feed, ...desktopFeedRollout(builtAt, "48") }, privatePem, [publicPem]);
    const signature = Buffer.from(String(signed.manifestSignature), "base64");
    const written = JSON.parse(JSON.stringify(signed)) as Record<string, unknown>;
    assert.equal(verifyDetachedSignatureBytes(createCanonicalManifestPayload(written), signature, [publicPem], "ed25519"), true);
    const { rollout: _dropped, ...withoutWindow } = written;
    assert.equal(verifyDetachedSignatureBytes(createCanonicalManifestPayload(withoutWindow), signature, [publicPem], "ed25519"), false);
    for (const rollout of [
      { from: "2026-12-27T00:00:00.000Z", until: builtAt }, { from: builtAt, until: "later" }, { from: "2026-12-25", until: "2026-12-26" },
      { from: builtAt, until: "2027-02-25T00:00:00.000Z" }, { from: "2027-12-20T00:00:00.000Z", until: "2027-12-26T00:00:00.000Z" },
    ]) assert.throws(() => signDesktopFeed({ ...feed, rollout }, privatePem, [publicPem]), /rollout/iu, JSON.stringify(rollout));
    assert.throws(() => signDesktopFeed({ ...feed, rollout: null as never }, privatePem, [publicPem]), /rollout/iu);
  });
});
