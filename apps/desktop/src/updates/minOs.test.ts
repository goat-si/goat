import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { createElectronUpdaterAdapter } from "./ElectronUpdaterAdapter.ts";
import { compareOsVersions, isOsVersionCompatible, parseManifestMinOs } from "./minOs.ts";
import { createCanonicalManifestPayload } from "./updateIntegrity.ts";

const tempDirs: string[] = [];

async function makeTempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-min-os-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(async () => {
  for (const dir of tempDirs.splice(0)) await rm(dir, { recursive: true, force: true });
});

function sha256Hex(data: Buffer): string {
  return createHash("sha256").update(data).digest("hex");
}

describe("update feed minOs / minimumSystemVersion enforcement", () => {
  it("parses and compares dotted OS version tuples cleanly and rejects malformed values", () => {
    assert.equal(parseManifestMinOs(undefined), null);
    assert.equal(parseManifestMinOs("13.5"), "13.5");
    assert.equal(parseManifestMinOs("13.5.0"), "13.5.0");
    assert.equal(parseManifestMinOs(" 14.2.1 "), "14.2.1");
    for (const bad of ["", "   ", "13", "13.5-beta", "v13.5", "13..5", 13.5, null, {}]) {
      assert.throws(() => parseManifestMinOs(bad));
    }

    assert.equal(compareOsVersions("13.0", "13.5"), -1);
    assert.equal(compareOsVersions("13.4", "13.5"), -1);
    assert.equal(compareOsVersions("13.4.9", "13.5"), -1);
    assert.equal(compareOsVersions("13.5", "13.5"), 0);
    assert.equal(compareOsVersions("13.5", "13.5.0"), 0);
    assert.equal(compareOsVersions("13.5.1", "13.5"), 1);
    assert.equal(compareOsVersions("14.0", "13.5"), 1);
    assert.equal(compareOsVersions("27.2", "13.5"), 1);

    assert.equal(isOsVersionCompatible("13.4", "13.5"), false);
    assert.equal(isOsVersionCompatible("13.5", "13.5"), true);
    assert.equal(isOsVersionCompatible(null, "13.5"), false);
    assert.equal(isOsVersionCompatible("unparseable", "13.5"), false);
  });

  it("prevents macOS 13.0-13.4 clients from auto-updating into a 13.5-only bundle while allowing 13.5+ and unaffected platforms", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("signed-macos-13-5-bundle");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const artifactSig = sign(null, payload, privateKey).toString("base64");
    const now = Date.parse("2026-12-11T00:00:00Z");

    const signFeed = (fields: Record<string, unknown>) => ({
      ...fields,
      manifestSignature: sign(null, createCanonicalManifestPayload(fields), privateKey).toString("base64"),
      manifestSignatureAlgorithm: "ed25519",
    });

    const multiPlatformFeed = signFeed({
      version: "1.3.0",
      channel: "latest",
      serial: 1_796_950_100,
      expiresAt: "2027-01-11T00:00:00Z",
      platforms: {
        "darwin-arm64": {
          url: "https://updates.example.com/files/goat2-1.3.0-arm64.dmg",
          sha256: sha256Hex(payload),
          signature: artifactSig,
          size: payload.byteLength,
          minOs: "13.5",
        },
        "win32-x64": {
          url: "https://updates.example.com/files/goat2-1.3.0-x64.exe",
          sha256: sha256Hex(payload),
          signature: artifactSig,
          size: payload.byteLength,
        },
      },
    });

    const makeAdapter = (opts: {
      platform: NodeJS.Platform;
      arch: string;
      osVersion: string | null;
      manifest: Record<string, unknown>;
    }) =>
      createElectronUpdaterAdapter({
        currentVersion: "1.0.0",
        cacheDir: join(dir, `${opts.platform}-${opts.arch}-${opts.osVersion ?? "unknown"}`),
        feedBaseUrl: "https://updates.example.com/desktop",
        platform: opts.platform,
        arch: opts.arch,
        osVersion: opts.osVersion,
        trustedPublicKeysPem: [pubPem],
        requireSignature: true,
        requireSignedManifest: true,
        now: () => now,
        fetch: async () => new Response(JSON.stringify(opts.manifest), { status: 200 }),
      });

    // 1. macOS 13.4 on darwin-arm64: MUST NOT emit update-available or stage pendingOffer.
    const mac134 = makeAdapter({ platform: "darwin", arch: "arm64", osVersion: "13.4", manifest: multiPlatformFeed });
    const events134: string[] = [];
    mac134.on("update-available", () => events134.push("available"));
    mac134.on("update-not-available", () => events134.push("not-available"));
    await mac134.checkForUpdates();
    assert.deepEqual(events134, ["not-available"]);
    await assert.rejects(() => mac134.downloadUpdate(), /no update/i);

    // 2. macOS 13.0 on darwin-arm64: also skipped cleanly.
    const mac130 = makeAdapter({ platform: "darwin", arch: "arm64", osVersion: "13.0", manifest: multiPlatformFeed });
    const events130: string[] = [];
    mac130.on("update-available", () => events130.push("available"));
    mac130.on("update-not-available", () => events130.push("not-available"));
    await mac130.checkForUpdates();
    assert.deepEqual(events130, ["not-available"]);

    // 3. Unknown OS version when minOs is set: fail safe (skip update).
    const macUnknown = makeAdapter({ platform: "darwin", arch: "arm64", osVersion: null, manifest: multiPlatformFeed });
    const eventsUnknown: string[] = [];
    macUnknown.on("update-available", () => eventsUnknown.push("available"));
    macUnknown.on("update-not-available", () => eventsUnknown.push("not-available"));
    await macUnknown.checkForUpdates();
    assert.deepEqual(eventsUnknown, ["not-available"]);

    // 4. macOS 13.5 on darwin-arm64: eligible and offered!
    const mac135 = makeAdapter({ platform: "darwin", arch: "arm64", osVersion: "13.5", manifest: multiPlatformFeed });
    const events135: string[] = [];
    mac135.on("update-available", () => events135.push("available"));
    await mac135.checkForUpdates();
    assert.deepEqual(events135, ["available"]);

    // 5. Windows 11 (10.0.22631) on win32-x64: unaffected by darwin-arm64.minOs!
    const win11 = makeAdapter({ platform: "win32", arch: "x64", osVersion: "10.0.22631", manifest: multiPlatformFeed });
    const eventsWin: string[] = [];
    win11.on("update-available", () => eventsWin.push("available"));
    await win11.checkForUpdates();
    assert.deepEqual(eventsWin, ["available"]);

    // 6. Top-level minimumSystemVersion alias is honored on flat manifests.
    const topLevelMinOsFeed = signFeed({
      version: "1.3.0",
      channel: "latest",
      serial: 1_796_950_101,
      expiresAt: "2027-01-11T00:00:00Z",
      minimumSystemVersion: "13.5",
      url: "https://updates.example.com/files/goat2-1.3.0-arm64.dmg",
      sha256: sha256Hex(payload),
      signature: artifactSig,
      size: payload.byteLength,
    });
    const mac134Flat = makeAdapter({ platform: "darwin", arch: "arm64", osVersion: "13.4", manifest: topLevelMinOsFeed });
    const eventsFlat: string[] = [];
    mac134Flat.on("update-available", () => eventsFlat.push("available"));
    mac134Flat.on("update-not-available", () => eventsFlat.push("not-available"));
    await mac134Flat.checkForUpdates();
    assert.deepEqual(eventsFlat, ["not-available"]);

    // 7. Malformed minOs in manifest fails closed.
    const badMinOsFeed = signFeed({
      version: "1.3.0",
      channel: "latest",
      serial: 1_796_950_102,
      expiresAt: "2027-01-11T00:00:00Z",
      minOs: "not-a-version",
      url: "https://updates.example.com/files/goat2-1.3.0-arm64.dmg",
      sha256: sha256Hex(payload),
      signature: artifactSig,
      size: payload.byteLength,
    });
    const macBad = makeAdapter({ platform: "darwin", arch: "arm64", osVersion: "14.0", manifest: badMinOsFeed });
    await assert.rejects(() => macBad.checkForUpdates());
  });
});
