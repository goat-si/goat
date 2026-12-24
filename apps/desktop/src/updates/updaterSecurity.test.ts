import assert from "node:assert/strict";
import { createHash, createSign, generateKeyPairSync, sign } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import {
  createElectronUpdaterAdapter,
  type UpdateFeedManifest,
} from "./ElectronUpdaterAdapter.ts";
import {
  createCanonicalManifestPayload,
  MAX_UPDATE_MANIFEST_BYTES,
} from "./updateIntegrity.ts";

const tempDirs: string[] = [];

async function makeTempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-updater-sec-"));
  tempDirs.push(dir);
  return dir;
}

function sha256Hex(content: Buffer | string): string {
  return createHash("sha256").update(content).digest("hex");
}

type OfferInternals = Readonly<Record<string, unknown>> & { readonly version: string; readonly downgradeAuthorized: boolean };
type DownloadedInternals = Readonly<Record<string, unknown>> & {
  readonly info: { readonly version: string };
  readonly downgradeAuthorized: boolean;
};

/** Reaches the adapter's private offer state so a test can prove the download/install guards on their own. */
function internals(adapter: ReturnType<typeof createElectronUpdaterAdapter>): {
  pendingOffer: OfferInternals | null;
  lastDownloaded: DownloadedInternals | null;
} {
  return adapter as unknown as { pendingOffer: OfferInternals | null; lastDownloaded: DownloadedInternals | null };
}

afterEach(async () => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir !== undefined) await rm(dir, { recursive: true, force: true });
  }
});

describe("Desktop updater P1-1 & P2-2 security hardening", () => {
  it("blocks https -> http://127.0.0.1, localhost, [::1], link-local, and private-IP redirect/artifact pivots", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("signed-payload");
    const hash = sha256Hex(payload);

    const redirectTargets = [
      "http://127.0.0.1:9999/latest.json",
      "http://localhost:8080/latest.json",
      "http://[::1]:8080/latest.json",
      "https://127.0.0.1:9999/latest.json",
      "https://localhost:8443/latest.json",
      "https://[::1]:8443/latest.json",
      "https://169.254.169.254/latest/meta-data",
      "https://10.0.0.1/internal/latest.json",
      "https://172.16.0.1/internal/latest.json",
      "https://192.168.1.1/internal/latest.json",
      "https://[::ffff:127.0.0.1]/latest.json",
      "https://localhost./latest.json",
      "https://sub.localhost./latest.json",
      "https://metadata.google.internal./computeMetadata/v1/",
      "https://metadata.goog./computeMetadata/v1/",
      "https://[::127.0.0.1]/latest.json",
      "https://[::169.254.169.254]/latest.json",
      "https://[::ffff:0:127.0.0.1]/latest.json",
      "https://[64:ff9b::169.254.169.254]/latest.json",
      "https://[64:ff9b:1::10.0.0.1]/latest.json",
      "https://[ff02::1]/latest.json",
      "https://[2001:db8::1]/latest.json",
      "https://[2002:7f00:0001::1]/latest.json",
    ];

    for (const [idx, location] of redirectTargets.entries()) {
      const requested: string[] = [];
      const adapter = createElectronUpdaterAdapter({
        currentVersion: "1.0.0",
        cacheDir: join(dir, `redirect-${idx}`),
        feedBaseUrl: "https://updates.example.com/desktop",
        fetch: async (input) => {
          requested.push(String(input));
          return new Response(null, { status: 302, headers: { location } });
        },
      });
      await assert.rejects(
        () => adapter.checkForUpdates(),
        /(?:HTTPS|loopback|private|link-local|invalid)/i,
        `expected redirect to ${location} to be rejected`,
      );
      assert.deepEqual(
        requested,
        ["https://updates.example.com/desktop/latest.json"],
        `must reject ${location} BEFORE following redirect`,
      );
    }

    // HTTPS manifest pointing artifact.url to http://127.0.0.1 or IMDS link-local is rejected.
    for (const [idx, artifactUrl] of [
      "http://127.0.0.1:8080/goat2-1.2.0.dmg",
      "https://169.254.169.254/goat2-1.2.0.dmg",
      "https://10.0.0.5/goat2-1.2.0.dmg",
    ].entries()) {
      const adapter = createElectronUpdaterAdapter({
        currentVersion: "1.0.0",
        cacheDir: join(dir, `manifest-url-${idx}`),
        feedBaseUrl: "https://updates.example.com/desktop",
        fetch: async () =>
          new Response(
            JSON.stringify({
              version: "1.2.0",
              url: artifactUrl,
              sha256: hash,
              size: payload.byteLength,
            }),
            { status: 200 },
          ),
      });
      await assert.rejects(
        () => adapter.checkForUpdates(),
        /(?:HTTPS|loopback|private|link-local|invalid)/i,
        `expected manifest artifact url ${artifactUrl} to be rejected`,
      );
    }

    // Artifact download redirect https -> http://127.0.0.1 is rejected before following.
    const downloadRequested: string[] = [];
    const dlAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "dl-redirect"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async (input) => {
        const url = String(input);
        downloadRequested.push(url);
        if (url.endsWith(".json")) {
          return new Response(
            JSON.stringify({
              version: "1.2.0",
              url: "https://updates.example.com/files/goat2-1.2.0.dmg",
              sha256: hash,
              size: payload.byteLength,
            }),
            { status: 200 },
          );
        }
        return new Response(null, {
          status: 302,
          headers: { location: "http://127.0.0.1:9999/goat2-1.2.0.dmg" },
        });
      },
    });
    await dlAdapter.checkForUpdates();
    await assert.rejects(() => dlAdapter.downloadUpdate(), /HTTPS/i);
    assert.deepEqual(downloadRequested, [
      "https://updates.example.com/desktop/latest.json",
      "https://updates.example.com/files/delta-manifest-linux-x64.json",
      "https://updates.example.com/files/goat2-1.2.0.dmg",
    ]);

    // Legitimate global-unicast public IPv6 HTTPS target remains allowed.
    const publicIpv6Adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "public-ipv6"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async (input) => {
        const url = String(input);
        if (url === "https://updates.example.com/desktop/latest.json") {
          return new Response(null, {
            status: 302,
            headers: { location: "https://[2606:4700:4700::1111]/desktop/latest.json" },
          });
        }
        return new Response(
          JSON.stringify({
            version: "1.2.0",
            url: "https://[2606:4700:4700::1111]/files/goat2-1.2.0.dmg",
            sha256: hash,
            size: payload.byteLength,
          }),
          { status: 200 },
        );
      },
    });
    await publicIpv6Adapter.checkForUpdates();
  });

  it("enforces strict semver monotonic non-downgrade and rejects manifest-to-artifact version spoofing", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("older-signed-installer-bytes");
    const hash = sha256Hex(payload);
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const sigB64 = sign(null, payload, privateKey).toString("base64");

    // 1. Strictly older version (0.9.9 < 1.0.0) with allowDowngrade=false is never offered: the check reports
    //    "not available" (a CDN can serve a cached older feed right after a newer build is installed) and keeps no offer.
    const downgradeAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "downgrade"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignature: true,
      fetch: async (input) =>
        String(input).endsWith(".json")
          ? new Response(
              JSON.stringify({
                version: "0.9.9",
                url: "https://updates.example.com/files/goat2-0.9.9.dmg",
                sha256: hash,
                signature: sigB64,
                size: payload.byteLength,
              }),
              { status: 200 },
            )
          : new Response(payload, { status: 200, headers: { "content-length": String(payload.byteLength) } }),
      installUpdate: async () => {
        throw new Error("a downgrade must never reach installUpdate");
      },
    });
    const downgradeEvents: string[] = [];
    downgradeAdapter.on("update-available", () => downgradeEvents.push("available"));
    downgradeAdapter.on("update-not-available", () => downgradeEvents.push("not-available"));
    downgradeAdapter.on("error", () => downgradeEvents.push("error"));
    const olderResult = (await downgradeAdapter.checkForUpdates()) as { updateInfo?: { version?: string } };
    assert.equal(olderResult.updateInfo?.version, "0.9.9");
    assert.deepEqual(downgradeEvents, ["not-available"]);
    assert.equal(internals(downgradeAdapter).pendingOffer, null);
    await assert.rejects(() => downgradeAdapter.downloadUpdate(), /No update offer/i);

    // 2. Explicit allowDowngrade=true still permits intentional downgrade (e.g. nightly -> latest).
    downgradeAdapter.allowDowngrade = true;
    await downgradeAdapter.checkForUpdates();
    assert.deepEqual(downgradeEvents, ["not-available", "available"]);
    const authorizedOffer = internals(downgradeAdapter).pendingOffer;
    assert.ok(authorizedOffer !== null);
    assert.equal(authorizedOffer.version, "0.9.9");
    assert.equal(authorizedOffer.downgradeAuthorized, true);

    // 2a. downloadUpdate() itself still refuses an older offer that was not authorized as a downgrade.
    internals(downgradeAdapter).pendingOffer = { ...authorizedOffer, downgradeAuthorized: false };
    await assert.rejects(() => downgradeAdapter.downloadUpdate(), /invalid version/i);

    // 2b. quitAndInstall() itself still refuses an older download that was not authorized as a downgrade.
    internals(downgradeAdapter).pendingOffer = authorizedOffer;
    await downgradeAdapter.downloadUpdate();
    const downloaded = internals(downgradeAdapter).lastDownloaded;
    assert.ok(downloaded !== null);
    assert.equal(downloaded.info.version, "0.9.9");
    internals(downgradeAdapter).lastDownloaded = { ...downloaded, downgradeAuthorized: false };
    await assert.rejects(() => downgradeAdapter.quitAndInstall(), /invalid version/i);
    assert.equal(internals(downgradeAdapter).lastDownloaded, null);

    // 3. Equal version (1.0.0 === 1.0.0) never offers a download.
    const sameAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "same"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "1.0.0",
            url: "https://updates.example.com/files/goat2-1.0.0.dmg",
            sha256: hash,
            size: payload.byteLength,
          }),
          { status: 200 },
        ),
    });
    await sameAdapter.checkForUpdates();
    await assert.rejects(() => sameAdapter.downloadUpdate(), /No update offer/i);

    // 4. Spoofed high manifest version ("9.9.9") pointing to an older signed artifact ("goat2-0.9.0-arm64.dmg") is rejected.
    const spoofedArtifactAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "spoofed"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignature: true,
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "9.9.9",
            url: "https://updates.example.com/releases/download/v0.9.0/goat2-0.9.0-arm64.dmg",
            sha256: hash,
            signature: sigB64,
            size: payload.byteLength,
            fileName: "goat2-0.9.0-arm64.dmg",
          }),
          { status: 200 },
        ),
    });
    await assert.rejects(() => spoofedArtifactAdapter.checkForUpdates(), /version|mismatch/i);
  });

  it("rejects cross-channel manifests and cross-channel installer artifacts", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("cross-channel-artifact");
    const hash = sha256Hex(payload);

    // 1. Explicit channel:"nightly" on a "latest" adapter is rejected.
    const nightlyOnLatest = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "nightly-on-latest"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "1.2.0",
            channel: "nightly",
            url: "https://updates.example.com/files/goat2-1.2.0.dmg",
            sha256: hash,
            size: payload.byteLength,
          }),
          { status: 200 },
        ),
    });
    await assert.rejects(() => nightlyOnLatest.checkForUpdates(), /channel/i);

    // 2. Stable version on a "nightly" channel adapter is rejected.
    const stableOnNightly = createElectronUpdaterAdapter({
      currentVersion: "1.0.0-nightly.20261201.1",
      cacheDir: join(dir, "stable-on-nightly"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "1.2.0",
            url: "https://updates.example.com/files/goat2-1.2.0.dmg",
            sha256: hash,
            size: payload.byteLength,
          }),
          { status: 200 },
        ),
    });
    stableOnNightly.channel = "nightly";
    stableOnNightly.allowPrerelease = true;
    await assert.rejects(() => stableOnNightly.checkForUpdates(), /channel/i);

    // 3. Stable manifest on "latest" channel pointing to a nightly installer artifact is rejected.
    const nightlyArtifactOnLatest = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "nightly-artifact"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "1.2.0",
            url: "https://updates.example.com/nightly/goat2-1.2.0-nightly.20261205.1.dmg",
            sha256: hash,
            size: payload.byteLength,
          }),
          { status: 200 },
        ),
    });
    await assert.rejects(() => nightlyArtifactOnLatest.checkForUpdates(), /channel|version|mismatch/i);
  });

  it("caps manifest response size at 256 KiB before JSON.parse", async () => {
    const dir = await makeTempDir();
    const hugeBody = `{"version":"1.2.0","padding":"${"x".repeat(300 * 1024)}"}`;
    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "oversized-manifest"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(hugeBody, {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    });
    await assert.rejects(() => adapter.checkForUpdates(), /maximum allowed download size/i);
  });

  it("rejects oversized manifests via Content-Length pre-check (including >MAX_SAFE_INTEGER and duplicate headers) and bounded chunked streaming without buffering full payload", async () => {
    const dir = await makeTempDir();

    // 1. Content-Length pre-check must reject and cancel body BEFORE pulling any chunk.
    for (const [idx, contentLength] of [
      String(MAX_UPDATE_MANIFEST_BYTES + 1),
      "99999999999999999999",
      "9".repeat(400),
      `128, ${MAX_UPDATE_MANIFEST_BYTES + 1024}`,
    ].entries()) {
      let pulls = 0;
      let canceled = false;
      const body = new ReadableStream<Uint8Array>(
        {
          pull(controller) {
            pulls += 1;
            controller.enqueue(new Uint8Array(64 * 1024));
          },
          cancel() {
            canceled = true;
          },
        },
        { highWaterMark: 0 },
      );
      const adapter = createElectronUpdaterAdapter({
        currentVersion: "1.0.0",
        cacheDir: join(dir, `cl-precheck-${idx}`),
        feedBaseUrl: "https://updates.example.com/desktop",
        fetch: async () =>
          new Response(body, {
            status: 200,
            headers: {
              "content-type": "application/json",
              "content-length": contentLength,
            },
          }),
      });
      await assert.rejects(
        () => adapter.checkForUpdates(),
        /maximum allowed download size/i,
        `expected Content-Length "${contentLength}" to be rejected`,
      );
      assert.equal(pulls, 0, `Content-Length "${contentLength}" must reject before pulling stream chunks`);
      assert.equal(canceled, true, `Content-Length "${contentLength}" must cancel response body`);
    }

    // 2. Chunked stream without Content-Length stops & cancels mid-stream as soon as cumulative bytes exceed cap.
    const chunkSize = 64 * 1024;
    const totalChunks = 160; // 10 MiB total if unbuffered/uncapped
    let streamedPulls = 0;
    let streamedCanceled = false;
    const chunkedBody = new ReadableStream<Uint8Array>(
      {
        pull(controller) {
          streamedPulls += 1;
          if (streamedPulls > totalChunks) {
            controller.close();
            return;
          }
          controller.enqueue(new Uint8Array(chunkSize));
        },
        cancel() {
          streamedCanceled = true;
        },
      },
      { highWaterMark: 0 },
    );
    const chunkedAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "chunked-oversized"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(chunkedBody, {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    });
    await assert.rejects(() => chunkedAdapter.checkForUpdates(), /maximum allowed download size/i);
    assert.equal(streamedCanceled, true, "oversized chunked manifest stream must be canceled");
    // 4 * 64 KiB = 256 KiB (exact limit), 5th chunk pushes cumulative bytes to 320 KiB > 256 KiB and aborts immediately.
    assert.equal(
      streamedPulls,
      5,
      `expected streaming abort on 5th 64 KiB chunk (got ${streamedPulls} pulls of ${totalChunks})`,
    );

    // 3. Normal valid manifest within the cap continues parsing cleanly.
    const payload = Buffer.from("normal-manifest-artifact");
    const hash = sha256Hex(payload);
    const validManifestJson = JSON.stringify({
      version: "1.2.0",
      url: "https://updates.example.com/files/goat2-1.2.0.dmg",
      sha256: hash,
      size: payload.byteLength,
      releaseNotes: "Bounded manifest OK",
    });
    const normalAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "normal-manifest"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(validManifestJson, {
          status: 200,
          headers: {
            "content-type": "application/json",
            "content-length": String(Buffer.byteLength(validManifestJson, "utf8")),
          },
        }),
    });
    const result = (await normalAdapter.checkForUpdates()) as { updateInfo?: { version?: string } };
    assert.equal(result.updateInfo?.version, "1.2.0");

    // 4. Exact-boundary manifest (byteLength === MAX_UPDATE_MANIFEST_BYTES) is accepted cleanly.
    const prefix = `{"version":"1.2.0","url":"https://updates.example.com/files/goat2-1.2.0.dmg","sha256":"${hash}","size":${payload.byteLength},"releaseNotes":"`;
    const suffix = `"}`;
    const padLen = MAX_UPDATE_MANIFEST_BYTES - Buffer.byteLength(prefix + suffix, "utf8");
    const exactLimitJson = `${prefix}${"a".repeat(padLen)}${suffix}`;
    assert.equal(Buffer.byteLength(exactLimitJson, "utf8"), MAX_UPDATE_MANIFEST_BYTES);
    const exactAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "exact-limit-manifest"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(exactLimitJson, {
          status: 200,
          headers: {
            "content-type": "application/json",
            "content-length": String(MAX_UPDATE_MANIFEST_BYTES),
          },
        }),
    });
    const exactResult = (await exactAdapter.checkForUpdates()) as { updateInfo?: { version?: string } };
    assert.equal(exactResult.updateInfo?.version, "1.2.0");
  });

  it("blocks loopback HTTP in packaged builds and blocks https://127.0.0.1 -> http://127.0.0.1 downgrade", async () => {
    const dir = await makeTempDir();
    let fetchCalls = 0;
    const packagedAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "packaged-http"),
      feedBaseUrl: "http://127.0.0.1:41234/feed",
      isPackaged: true,
      fetch: async () => {
        fetchCalls += 1;
        return new Response("{}", { status: 200 });
      },
    });
    await assert.rejects(() => packagedAdapter.checkForUpdates(), /HTTPS/i);
    assert.equal(fetchCalls, 0);

    // Even when an unpackaged local test feed starts on https://127.0.0.1, downgrading to http://127.0.0.1 is rejected.
    const downgradeCalls: string[] = [];
    const localHttpsAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "local-https-downgrade"),
      feedBaseUrl: "https://127.0.0.1:8443/feed",
      isPackaged: false,
      fetch: async (input) => {
        downgradeCalls.push(String(input));
        return new Response(null, {
          status: 302,
          headers: { location: "http://127.0.0.1:8080/latest.json" },
        });
      },
    });
    await assert.rejects(() => localHttpsAdapter.checkForUpdates(), /HTTPS/i);
    assert.deepEqual(downgradeCalls, ["https://127.0.0.1:8443/feed/latest.json"]);
  });

  it("verifies signed manifest envelopes, expiresAt freshness, invalid currentVersion, and channel aliases", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("signed-envelope-artifact");
    const hash = sha256Hex(payload);
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const artifactSig = sign(null, payload, privateKey).toString("base64");

    const baseManifest: Record<string, unknown> = {
      version: "1.2.0",
      channel: "stable",
      expiresAt: "2026-12-10T00:00:00Z",
      url: "https://updates.example.com/files/goat2-1.2.0.dmg",
      sha256: hash,
      signature: artifactSig,
      size: payload.byteLength,
    };
    const manifestSig = sign(null, createCanonicalManifestPayload(baseManifest), privateKey).toString("base64");
    const signedManifest: UpdateFeedManifest = {
      ...(baseManifest as unknown as UpdateFeedManifest),
      manifestSignature: manifestSig,
    };

    const fixedNow = Date.parse("2026-12-06T00:00:00Z");

    // 1. Valid signed manifest + channel:"stable" alias on "latest" + unexpired expiresAt passes.
    const validAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "signed-ok"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignature: true,
      requireSignedManifest: true,
      now: () => fixedNow,
      fetch: async () => new Response(JSON.stringify(signedManifest), { status: 200 }),
    });
    await validAdapter.checkForUpdates();

    // 2. Tampering version after signing fails manifest signature verification.
    const tamperedAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "signed-tampered"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignature: true,
      requireSignedManifest: true,
      now: () => fixedNow,
      fetch: async () =>
        new Response(JSON.stringify({ ...signedManifest, version: "9.9.9" }), { status: 200 }),
    });
    await assert.rejects(() => tamperedAdapter.checkForUpdates(), /signature verification failed/i);

    // 3. Missing manifestSignature when requireSignedManifest=true fails closed.
    const unsignedManifestAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "unsigned-manifest"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignedManifest: true,
      now: () => fixedNow,
      fetch: async () => new Response(JSON.stringify(baseManifest), { status: 200 }),
    });
    await assert.rejects(() => unsignedManifestAdapter.checkForUpdates(), /missing a required cryptographic signature/i);

    // 4. Expired expiresAt is rejected.
    const expiredAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "expired-manifest"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignedManifest: true,
      now: () => Date.parse("2026-12-11T00:00:00Z"),
      fetch: async () => new Response(JSON.stringify(signedManifest), { status: 200 }),
    });
    await assert.rejects(() => expiredAdapter.checkForUpdates(), /signature verification failed/i);

    // 5. Invalid currentVersion fails closed instead of falling back to localeCompare.
    const badCurrentVerAdapter = createElectronUpdaterAdapter({
      currentVersion: "not-a-semver",
      cacheDir: join(dir, "bad-current"),
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () => new Response(JSON.stringify(baseManifest), { status: 200 }),
    });
    await assert.rejects(() => badCurrentVerAdapter.checkForUpdates(), /invalid semver version/i);

    // 6. Platform artifact-level cross-channel mismatch is rejected.
    const artifactChannelMismatch = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "artifact-channel"),
      feedBaseUrl: "https://updates.example.com/desktop",
      platform: "darwin",
      arch: "arm64",
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "1.2.0",
            platforms: {
              "darwin-arm64": {
                channel: "nightly",
                url: "https://updates.example.com/files/goat2-1.2.0.dmg",
                sha256: hash,
                size: payload.byteLength,
              },
            },
          }),
          { status: 200 },
        ),
    });
    await assert.rejects(() => artifactChannelMismatch.checkForUpdates(), /channel/i);

    // 7. Weak / disallowed manifestSignatureAlgorithm (e.g. md5/sha1) is rejected for streaming ECDSA keys.
    const ecPair = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
    const ecPubPem = ecPair.publicKey.export({ type: "spki", format: "pem" }).toString();
    const ecBaseManifest: Record<string, unknown> = {
      version: "1.2.0",
      url: "https://updates.example.com/files/goat2-1.2.0.dmg",
      sha256: hash,
      size: payload.byteLength,
    };
    const sha1Signer = createSign("sha1");
    sha1Signer.update(createCanonicalManifestPayload(ecBaseManifest));
    const weakSig = sha1Signer.sign(ecPair.privateKey).toString("base64");
    const weakAlgAdapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "weak-alg"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [ecPubPem],
      requireSignedManifest: true,
      fetch: async () =>
        new Response(
          JSON.stringify({
            ...ecBaseManifest,
            manifestSignature: weakSig,
            manifestSignatureAlgorithm: "sha1",
          }),
          { status: 200 },
        ),
    });
    await assert.rejects(() => weakAlgAdapter.checkForUpdates(), /signature verification failed/i);
  });
});

describe("signed feed requirements of packaged builds (issue #4762)", () => {
  it("refuses a signed feed without expiresAt or channel, and one that claims to stay valid too long", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("signed-envelope-artifact");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const now = Date.parse("2026-12-06T00:00:00Z");
    const signed = (fields: Record<string, unknown>): Record<string, unknown> => ({
      ...fields,
      manifestSignature: sign(null, createCanonicalManifestPayload(fields), privateKey).toString("base64"),
      manifestSignatureAlgorithm: "ed25519",
    });
    const base: Record<string, unknown> = {
      version: "1.2.0",
      channel: "latest",
      expiresAt: "2027-01-06T00:00:00Z",
      url: "https://updates.example.com/files/goat2-1.2.0.dmg",
      sha256: sha256Hex(payload),
      signature: sign(null, payload, privateKey).toString("base64"),
      size: payload.byteLength,
    };
    const check = (manifest: Record<string, unknown>, requireSignedManifest: boolean, label: string) =>
      createElectronUpdaterAdapter({
        currentVersion: "1.0.0",
        cacheDir: join(dir, label),
        feedBaseUrl: "https://updates.example.com/desktop",
        trustedPublicKeysPem: [pubPem],
        requireSignature: true,
        requireSignedManifest,
        now: () => now,
        fetch: async () => new Response(JSON.stringify(manifest), { status: 200 }),
      }).checkForUpdates();

    await check(signed(base), true, "ok");
    const { expiresAt: _expires, ...noExpiry } = base;
    await assert.rejects(() => check(signed(noExpiry), true, "no-expiry"), /signature verification failed/i);
    const { channel: _channel, ...noChannel } = base;
    await assert.rejects(() => check(signed(noChannel), true, "no-channel"), /channel/i);
    await assert.rejects(
      () => check(signed({ ...base, channel: "nightly" }), true, "other-channel"),
      /channel/i,
    );
    await assert.rejects(
      () => check(signed({ ...base, expiresAt: "2028-12-06T00:00:00Z" }), true, "too-long"),
      /signature verification failed/i,
    );
    await assert.rejects(
      () => check(signed({ ...base, expiresAt: "2026-12-05T00:00:00Z" }), true, "expired"),
      /signature verification failed/i,
    );
    // An unsigned feed is refused; stripping the signature does not downgrade the check.
    const { manifestSignature: _sig, ...stripped } = signed(base);
    await assert.rejects(() => check(stripped, true, "stripped"), /missing a required cryptographic signature/i);
    // Unpackaged (dev) runs keep accepting a plain feed.
    await check(noExpiry, false, "dev");
  });
});
