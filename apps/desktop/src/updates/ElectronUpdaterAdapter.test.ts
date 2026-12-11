import assert from "node:assert/strict";
import { createHash, createSign, generateKeyPairSync, sign } from "node:crypto";
import { existsSync, readdirSync, renameSync, statSync, writeFileSync } from "node:fs";
import { mkdir, mkdtemp, readdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { DesktopUpdates } from "./DesktopUpdates.ts";
import {
  createElectronUpdaterAdapter,
  validateFeedUrl,
  type UpdateFeedManifest,
} from "./ElectronUpdaterAdapter.ts";
import { createFileUpdateStorage } from "./FileUpdateStorage.ts";

const tempDirs: string[] = [];

async function makeTempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-electron-updater-"));
  tempDirs.push(dir);
  return dir;
}

function sha256Hex(content: Buffer | string): string {
  return createHash("sha256").update(content).digest("hex");
}

function chunkedResponse(chunks: readonly Uint8Array[], headers: Record<string, string> = {}): Response {
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(chunk);
      controller.close();
    },
  });
  return new Response(stream, { status: 200, headers });
}

afterEach(async () => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir !== undefined) await rm(dir, { recursive: true, force: true });
  }
});

describe("validateFeedUrl", () => {
  it("allows HTTPS and loopback HTTP, rejecting remote HTTP, credentials, and non-HTTP schemes", () => {
    assert.equal(validateFeedUrl("https://updates.example.com/desktop").protocol, "https:");
    assert.equal(validateFeedUrl("http://127.0.0.1:8080/feed").protocol, "http:");
    assert.equal(validateFeedUrl("http://localhost:3000/feed").protocol, "http:");
    assert.equal(validateFeedUrl("http://[::1]:3000/feed").protocol, "http:");

    assert.throws(() => validateFeedUrl("http://updates.example.com/feed"), /HTTPS/i);
    assert.throws(() => validateFeedUrl("file:///etc/passwd"), /HTTPS/i);
    assert.throws(() => validateFeedUrl("https://user:pass@updates.example.com/feed"), /credentials/i);
    assert.throws(() => validateFeedUrl("not-a-url"), /malformed/i);
  });
});

describe("ElectronUpdaterAdapter", () => {
  it("checks, streams download with monotonic progress, verifies SHA-256, and invokes quitAndInstall hooks", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const payload = Buffer.from("goat2-signed-release-archive-payload-bytes");
    const expectedHash = sha256Hex(payload);
    const manifest: UpdateFeedManifest = {
      version: "1.2.0",
      releaseName: "v1.2.0",
      releaseDate: "2026-12-01T00:00:00Z",
      releaseNotes: "- fix: updater wiring",
      platforms: {
        "darwin-arm64": {
          url: "https://updates.example.com/files/goat2-1.2.0-arm64.zip",
          sha256: expectedHash,
          size: payload.byteLength,
          fileName: "goat2-1.2.0-arm64.zip",
        },
      },
    };

    const requests: string[] = [];
    const fakeFetch: typeof globalThis.fetch = async (input) => {
      const url = String(input);
      requests.push(url);
      if (url === "https://updates.example.com/desktop/latest.json") {
        return new Response(JSON.stringify(manifest), {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }
      if (url === "https://updates.example.com/files/goat2-1.2.0-arm64.zip") {
        const part1 = payload.subarray(0, 10);
        const part2 = payload.subarray(10, 25);
        const part3 = payload.subarray(25);
        return chunkedResponse([part1, part2, part3], {
          "content-length": String(payload.byteLength),
        });
      }
      return new Response("not found", { status: 404 });
    };

    const hookOrder: string[] = [];
    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      platform: "darwin",
      arch: "arm64",
      fetch: fakeFetch,
      verifyDownloadedArtifact: async (file, info) => {
        hookOrder.push(`verify:${info.version}:${file}`);
      },
      onBeforeQuitAndInstall: async (file, info) => {
        hookOrder.push(`before:${info.version}:${file}`);
      },
      installUpdate: async (file, info) => {
        hookOrder.push(`install:${info.version}:${file}`);
      },
    });

    const events: string[] = [];
    const percents: number[] = [];
    adapter.on("checking-for-update", () => events.push("checking"));
    adapter.on("update-available", (info) =>
      events.push(`available:${(info as { version: string }).version}`),
    );
    adapter.on("download-progress", (p) => percents.push((p as { percent: number }).percent));
    adapter.on("update-downloaded", (info) =>
      events.push(`downloaded:${(info as { version: string }).version}`),
    );

    await adapter.checkForUpdates();
    assert.deepEqual(events, ["checking", "available:1.2.0"]);

    const files = await adapter.downloadUpdate();
    assert.equal(files.length, 1);
    const downloadedFile = files[0] ?? "";
    assert.equal(downloadedFile, join(cacheDir, "goat2-1.2.0-arm64.zip"));
    assert.deepEqual(await readFile(downloadedFile), payload);
    assert.ok(percents.length >= 2);
    assert.equal(percents[percents.length - 1], 100);
    for (let i = 1; i < percents.length; i += 1) {
      assert.ok((percents[i] ?? 0) >= (percents[i - 1] ?? 0), "progress must be monotonic");
    }
    assert.deepEqual(events, ["checking", "available:1.2.0", "downloaded:1.2.0"]);

    await adapter.quitAndInstall();
    assert.deepEqual(hookOrder, [
      `verify:1.2.0:${downloadedFile}`,
      `before:1.2.0:${downloadedFile}`,
      `install:1.2.0:${downloadedFile}`,
    ]);
    assert.deepEqual(requests, [
      "https://updates.example.com/desktop/latest.json",
      "https://updates.example.com/files/goat2-1.2.0-arm64.zip",
    ]);
  });

  it("refuses SHA-256 mismatch and deletes corrupt partial file without emitting update-downloaded", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const payload = Buffer.from("corrupted-bytes");
    const manifest: UpdateFeedManifest = {
      version: "1.2.0",
      url: "https://updates.example.com/files/goat2-1.2.0.zip",
      sha256: "a".repeat(64),
      size: payload.byteLength,
      fileName: "goat2-1.2.0.zip",
    };

    const fakeFetch: typeof globalThis.fetch = async (input) => {
      if (String(input).endsWith(".json")) {
        return new Response(JSON.stringify(manifest), { status: 200 });
      }
      return chunkedResponse([payload]);
    };

    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: fakeFetch,
    });

    let downloadedEmitted = false;
    adapter.on("update-downloaded", () => {
      downloadedEmitted = true;
    });

    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate(), /checksum mismatch/i);
    assert.equal(downloadedEmitted, false);
    const remaining = await readdir(cacheDir);
    assert.deepEqual(remaining, []);
    assert.equal(existsSync(join(cacheDir, "goat2-1.2.0.zip")), false);
  });

  it("rejects insecure remote HTTP, invalid JSON, HTTP errors, and path traversal in filenames/versions", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");

    // Insecure remote HTTP feed URL
    const insecure = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "http://evil.example.com/feed",
      fetch: async () => new Response("{}", { status: 200 }),
    });
    await assert.rejects(() => insecure.checkForUpdates(), /HTTPS/i);

    // Unconfigured feed URL
    const unconfigured = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: null,
    });
    await assert.rejects(() => unconfigured.checkForUpdates(), /not configured/i);

    // HTTP 503 error
    const serverErr = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () => new Response("unavailable", { status: 503 }),
    });
    await assert.rejects(() => serverErr.checkForUpdates(), /HTTP 503/);

    // Invalid JSON manifest
    const badJson = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () => new Response("not-json", { status: 200 }),
    });
    await assert.rejects(() => badJson.checkForUpdates(), /valid JSON/i);

    // Path traversal in manifest fileName
    const traversal = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "1.2.0",
            url: "https://updates.example.com/files/a.zip",
            sha256: "b".repeat(64),
            size: 16,
            fileName: "../escape.zip",
          }),
          { status: 200 },
        ),
    });
    await assert.rejects(() => traversal.checkForUpdates(), /unsafe/i);

    // Missing required sha256 or size in manifest
    const missingSha = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "1.2.0",
            url: "https://updates.example.com/files/a.zip",
            size: 16,
          }),
          { status: 200 },
        ),
    });
    await assert.rejects(() => missingSha.checkForUpdates(), /sha256/i);

    const missingSize = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "1.2.0",
            url: "https://updates.example.com/files/a.zip",
            sha256: "b".repeat(64),
          }),
          { status: 200 },
        ),
    });
    await assert.rejects(() => missingSize.checkForUpdates(), /size/i);

    // Manifest artifact pointing to file:// or remote http://
    const badArtifactUrl = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () =>
        new Response(
          JSON.stringify({
            version: "1.2.0",
            url: "http://insecure.example.com/evil.zip",
            sha256: "b".repeat(64),
            size: 16,
          }),
          { status: 200 },
        ),
    });
    await assert.rejects(() => badArtifactUrl.checkForUpdates(), /HTTPS/i);

    // Manual 302 redirect to an insecure remote HTTP URL is rejected BEFORE following
    const followedUrls: string[] = [];
    const downgradedRedirect = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async (input, init) => {
        assert.equal(init?.redirect, "manual");
        followedUrls.push(String(input));
        return new Response(null, {
          status: 302,
          headers: { location: "http://evil.example.com/latest.json" },
        });
      },
    });
    await assert.rejects(() => downgradedRedirect.checkForUpdates(), /HTTPS/i);
    assert.deepEqual(followedUrls, ["https://updates.example.com/desktop/latest.json"]);
  });

  it("emits update-not-available for same/older versions and prereleases when allowPrerelease is false", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    let manifest: UpdateFeedManifest = {
      version: "1.0.0",
      url: "https://updates.example.com/files/goat2-1.0.0.zip",
      sha256: "c".repeat(64),
      size: 64,
    };

    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () => new Response(JSON.stringify(manifest), { status: 200 }),
    });

    const events: string[] = [];
    adapter.on("update-available", () => events.push("available"));
    adapter.on("update-not-available", () => events.push("not-available"));

    await adapter.checkForUpdates();
    manifest = {
      version: "1.1.0-nightly.20261201.1",
      url: "https://updates.example.com/files/goat2-nightly.zip",
      sha256: "d".repeat(64),
      size: 64,
    };
    await adapter.checkForUpdates();
    assert.deepEqual(events, ["not-available", "not-available"]);

    adapter.allowPrerelease = true;
    await adapter.checkForUpdates();
    assert.deepEqual(events, ["not-available", "not-available", "available"]);
  });

  it("reports up-to-date without an error when a cached nightly feed still names the previous build", async () => {
    const dir = await makeTempDir();
    const currentVersion = "0.1.0-nightly.20261208.1";
    const requests: { url: string; cache: RequestCache | undefined }[] = [];
    const adapter = createElectronUpdaterAdapter({
      currentVersion,
      cacheDir: join(dir, "cache"),
      feedBaseUrl: "https://updates.example.com/feeds",
      fetch: async (input, init) => {
        requests.push({ url: String(input), cache: init?.cache });
        return new Response(
          JSON.stringify({
            version: "0.1.0-nightly.20261207.5",
            url: "https://updates.example.com/files/goat2-0.1.0-nightly.20261207.5.zip",
            sha256: "a".repeat(64),
            size: 64,
          }),
          { status: 200 },
        );
      },
    });
    const errors: unknown[] = [];
    adapter.on("error", (error) => errors.push(error));

    const updates = new DesktopUpdates({
      currentVersion,
      channel: "nightly",
      updater: adapter,
      storage: createFileUpdateStorage(join(dir, "state"), currentVersion),
      runningWork: { count: () => 0, subscribe: () => () => undefined },
      askInstall: async () => "now",
      autoDownload: true,
    });
    updates.configure();
    try {
      const res = await updates.check();
      assert.equal(res.checked, true);
      assert.equal(res.state.status, "up-to-date");
      assert.equal(res.state.message, null);
      assert.equal(res.state.availableVersion, null);
      assert.deepEqual(errors, []);
      assert.deepEqual(requests, [{ url: "https://updates.example.com/feeds/nightly.json", cache: "no-store" }]);
      await assert.rejects(() => adapter.downloadUpdate(), /No update offer/i);
    } finally {
      updates.dispose();
    }
  });

  it("rejects concurrent checkForUpdates and downloadUpdate calls cleanly", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    let releaseFetch: (() => void) | undefined;

    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: async () => {
        await new Promise<void>((resolve) => {
          releaseFetch = resolve;
        });
        return new Response(
          JSON.stringify({
            version: "1.2.0",
            url: "https://updates.example.com/a.zip",
            sha256: "e".repeat(64),
            size: 16,
          }),
          { status: 200 },
        );
      },
    });

    const first = adapter.checkForUpdates();
    await assert.rejects(() => adapter.checkForUpdates(), /already in progress/i);
    await assert.rejects(() => adapter.downloadUpdate(), /check is in progress/i);
    releaseFetch?.();
    await first;
  });

  it("enforces maxDownloadBytes and cleans up partial files", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      maxDownloadBytes: 10,
      fetch: async (input) => {
        if (String(input).endsWith(".json")) {
          return new Response(
            JSON.stringify({
              version: "1.2.0",
              url: "https://updates.example.com/files/big.zip",
              sha256: "f".repeat(64),
              size: 10,
            }),
            { status: 200 },
          );
        }
        return chunkedResponse([Buffer.alloc(6, 1), Buffer.alloc(6, 2)]);
      },
    });

    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate(), /maximum allowed download size/i);
    assert.deepEqual(await readdir(cacheDir), []);
  });

  it("fails closed at construction without signature verification and allows install when trustedPublicKeysPem verified", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const payload = Buffer.from("signed-or-unsigned-payload");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const signatureB64 = sign(null, payload, privateKey).toString("base64");
    const manifest: UpdateFeedManifest = {
      version: "1.2.0",
      url: "https://updates.example.com/files/goat2-1.2.0.zip",
      sha256: sha256Hex(payload),
      signature: signatureB64,
      size: payload.byteLength,
    };
    const fakeFetch: typeof globalThis.fetch = async (input) =>
      String(input).endsWith(".json")
        ? new Response(JSON.stringify(manifest), { status: 200 })
        : chunkedResponse([payload], { "content-length": String(payload.byteLength) });

    let beforeCalled = false;
    let installCalled = false;
    // Fail closed at construction when installUpdate has neither verifyDownloadedArtifact nor trustedPublicKeysPem.
    assert.throws(
      () =>
        createElectronUpdaterAdapter({
          currentVersion: "1.0.0",
          cacheDir,
          feedBaseUrl: "https://updates.example.com/desktop",
          fetch: fakeFetch,
          onBeforeQuitAndInstall: () => {
            beforeCalled = true;
          },
          installUpdate: () => {
            installCalled = true;
          },
        }),
      /signature verification/i,
    );
    assert.equal(beforeCalled, false);
    assert.equal(installCalled, false);

    // When trustedPublicKeysPem is configured and verifies the download, installUpdate succeeds without verifyDownloadedArtifact.
    const verifiedByKey = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "verified-by-key"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      fetch: fakeFetch,
      onBeforeQuitAndInstall: () => {
        beforeCalled = true;
      },
      installUpdate: () => {
        installCalled = true;
      },
    });
    await verifiedByKey.checkForUpdates();
    await verifiedByKey.downloadUpdate();
    await verifiedByKey.quitAndInstall();
    assert.equal(beforeCalled, true);
    assert.equal(installCalled, true);

    beforeCalled = false;
    installCalled = false;
    const rejected = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "rejected"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      fetch: fakeFetch,
      verifyDownloadedArtifact: async () => {
        throw new Error("Team ID U9ATA49N28 mismatch");
      },
      onBeforeQuitAndInstall: () => {
        beforeCalled = true;
      },
      installUpdate: () => {
        installCalled = true;
      },
    });
    await rejected.checkForUpdates();
    await rejected.downloadUpdate();
    await assert.rejects(() => rejected.quitAndInstall(), /U9ATA49N28 mismatch/);
    assert.equal(beforeCalled, false);
    assert.equal(installCalled, false);
  });

  it("integrates end-to-end with DesktopUpdates and FileUpdateStorage", async () => {
    const dir = await makeTempDir();
    const storage = createFileUpdateStorage(join(dir, "state"), "1.0.0");
    const payload = Buffer.from("verified-desktop-update-bundle");
    const manifest: UpdateFeedManifest = {
      version: "1.1.0",
      url: "http://127.0.0.1:41234/goat2-1.1.0.zip",
      sha256: sha256Hex(payload),
      size: payload.byteLength,
      releaseNotes: "- feat: end-to-end updater",
    };

    let installedFile: string | null = null;
    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "cache"),
      feedBaseUrl: "http://127.0.0.1:41234/feed",
      fetch: async (input) => {
        if (String(input).endsWith(".json")) {
          return new Response(JSON.stringify(manifest), { status: 200 });
        }
        return chunkedResponse([payload], { "content-length": String(payload.byteLength) });
      },
      verifyDownloadedArtifact: async () => undefined,
      installUpdate: async (file) => {
        installedFile = file;
      },
    });

    const updates = new DesktopUpdates({
      currentVersion: "1.0.0",
      channel: "latest",
      updater: adapter,
      storage,
      runningWork: { count: () => 0, subscribe: () => () => undefined },
      askInstall: async () => "now",
      autoDownload: false,
    });
    updates.configure();
    try {
      const checkRes = await updates.check();
      assert.equal(checkRes.checked, true);
      assert.equal(checkRes.state.status, "available");
      assert.equal(checkRes.state.availableVersion, "1.1.0");

      const dlRes = await updates.download();
      assert.equal(dlRes.completed, true);
      assert.equal(dlRes.state.status, "downloaded");
      assert.equal((await storage.readPendingUpdate())?.version, "1.1.0");

      const installRes = await updates.install();
      assert.equal(installRes.completed, true);
      assert.equal(installedFile, join(dir, "cache", "goat2-1.1.0.zip"));
      assert.equal(await storage.readNotAppliedInstallVersion(), "1.1.0");
    } finally {
      updates.dispose();
    }
  });

  it("resumes interrupted downloads with HTTP Range/206 and verifies full-file SHA-256 + SHA-512", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const payload = Buffer.from("0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ");
    const expectedSha256 = sha256Hex(payload);
    const expectedSha512Base64 = createHash("sha512").update(payload).digest("base64");
    const manifest: UpdateFeedManifest = {
      version: "1.3.0",
      url: "https://updates.example.com/files/goat2-1.3.0.zip",
      sha256: expectedSha256,
      sha512: expectedSha512Base64,
      size: payload.byteLength,
      fileName: "goat2-1.3.0.zip",
    };

    let downloadAttempt = 0;
    const seenRangeHeaders: Array<string | null> = [];
    const seenIfRangeHeaders: Array<string | null> = [];
    const fakeFetch: typeof globalThis.fetch = async (input, init) => {
      if (String(input).endsWith(".json")) {
        return new Response(JSON.stringify(manifest), { status: 200 });
      }
      downloadAttempt += 1;
      const headers = new Headers(init?.headers);
      seenRangeHeaders.push(headers.get("range"));
      seenIfRangeHeaders.push(headers.get("if-range"));
      if (downloadAttempt === 1) {
        // Emit first 20 bytes then fail mid-stream on the subsequent pull.
        let sentFirstChunk = false;
        const stream = new ReadableStream<Uint8Array>({
          pull(controller) {
            if (!sentFirstChunk) {
              sentFirstChunk = true;
              controller.enqueue(payload.subarray(0, 20));
              return;
            }
            controller.error(new Error("simulated network reset"));
          },
        });
        return new Response(stream, {
          status: 200,
          headers: {
            "content-length": String(payload.byteLength),
            etag: '"etag-130"',
          },
        });
      }
      if (downloadAttempt === 2) throw new Error("offline");
      // The next attempt resumes from byte 20 with 206 Partial Content.
      assert.equal(headers.get("range"), "bytes=20-");
      assert.equal(headers.get("if-range"), '"etag-130"');
      const remainder = payload.subarray(20);
      return new Response(remainder, {
        status: 206,
        headers: {
          "content-length": String(remainder.byteLength),
          "content-range": `bytes 20-${payload.byteLength - 1}/${payload.byteLength}`,
          etag: '"etag-130"',
        },
      });
    };

    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
      fetch: fakeFetch,
    });

    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate(), /network reset/i);
    // Partial file is retained for resume after transient stream interruption.
    const partialEntries = await readdir(cacheDir);
    assert.ok(partialEntries.some((f) => f.endsWith(".part")));

    await assert.rejects(() => adapter.downloadUpdate(), /offline/i);
    const files = await adapter.downloadUpdate();
    assert.equal(files.length, 1);
    assert.deepEqual(await readFile(files[0] ?? ""), payload);
    assert.deepEqual(seenRangeHeaders, [null, "bytes=20-", "bytes=20-"]);
    assert.deepEqual(seenIfRangeHeaders, [null, '"etag-130"', '"etag-130"']);
    // Partial metadata cleaned up after verified completion.
    const finalEntries = await readdir(cacheDir);
    assert.deepEqual(finalEntries, ["goat2-1.3.0.zip"]);
  });

  it("never writes beyond the signed feed size", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const payload = Buffer.from("abcdefgh");
    const manifest = { version: "1.3.0", url: "https://updates.example.com/a.zip", sha256: sha256Hex(payload), size: payload.length, fileName: "a.zip" };
    const adapter = createElectronUpdaterAdapter({ currentVersion: "1.0.0", cacheDir, feedBaseUrl: "https://updates.example.com/desktop", fetch: async (input) => String(input).endsWith(".json") ? new Response(JSON.stringify(manifest)) : chunkedResponse([Buffer.from("abcdefghEXCESS")]) });
    let largest = 0;
    adapter.on("download-progress", () => {
      const part = requirePart();
      largest = Math.max(largest, statSync(join(cacheDir, part)).size);
    });
    function requirePart(): string { return requireEntries().find((name) => name.endsWith(".part")) ?? "missing"; }
    function requireEntries(): string[] { return readdirSync(cacheDir); }
    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate());
    assert.ok(largest <= payload.length, `partial reached ${largest} bytes`);
  });

  it("stops writing if the partial path is replaced between chunks", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const payload = Buffer.from("abcdefgh");
    const manifest = { version: "1.3.0", url: "https://updates.example.com/a.zip", sha256: sha256Hex(payload), size: payload.length, fileName: "a.zip" };
    const adapter = createElectronUpdaterAdapter({ currentVersion: "1.0.0", cacheDir, feedBaseUrl: "https://updates.example.com/desktop", fetch: async (input) => String(input).endsWith(".json") ? new Response(JSON.stringify(manifest)) : chunkedResponse([payload.subarray(0, 4), payload.subarray(4)]) });
    const oldPath = join(dir, "original");
    let swapped = false;
    adapter.on("download-progress", () => {
      if (swapped) return;
      const part = readdirSync(cacheDir).find((name) => name.endsWith(".part"));
      assert.ok(part);
      renameSync(join(cacheDir, part), oldPath);
      writeFileSync(join(cacheDir, part), "replacement");
      swapped = true;
    });
    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate());
    assert.equal(statSync(oldPath).size, 4);
  });

  it("does not follow a substituted partial symlink when resuming", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const target = join(dir, "target");
    const payload = Buffer.from("abcdefgh");
    await writeFile(target, "untouched");
    const manifest = { version: "1.3.0", url: "https://updates.example.com/a.zip", sha256: sha256Hex(payload), size: payload.length, fileName: "a.zip" };
    let attempt = 0;
    const adapter = createElectronUpdaterAdapter({ currentVersion: "1.0.0", cacheDir, feedBaseUrl: "https://updates.example.com/desktop", fetch: async (input) => {
      if (String(input).endsWith(".json")) return new Response(JSON.stringify(manifest));
      if (++attempt === 1) {
        let sent = false;
        return new Response(new ReadableStream({ pull(controller) { if (!sent) { sent = true; controller.enqueue(payload.subarray(0, 4)); } else controller.error(new Error("offline")); } }));
      }
      const part = (await readdir(cacheDir)).find((name) => name.endsWith(".part"));
      assert.ok(part);
      await rm(join(cacheDir, part));
      await symlink(target, join(cacheDir, part));
      return new Response(payload.subarray(4), { status: 206, headers: { "content-range": "bytes 4-7/8" } });
    } });
    await adapter.checkForUpdates();
    await assert.rejects(() => adapter.downloadUpdate(), /offline/);
    await assert.rejects(() => adapter.downloadUpdate());
    assert.equal(await readFile(target, "utf8"), "untouched");
  });

  it("verifies SHA-512 and Ed25519 detached signatures and rejects tampered or missing signatures", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("cryptographically-signed-desktop-update-artifact");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const { publicKey: wrongPublicKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const wrongPubPem = wrongPublicKey.export({ type: "spki", format: "pem" }).toString();
    const signatureB64 = sign(null, payload, privateKey).toString("base64");
    const sha512Hex = createHash("sha512").update(payload).digest("hex");

    const buildAdapter = (manifest: UpdateFeedManifest, keys: readonly string[], subdir: string) =>
      createElectronUpdaterAdapter({
        currentVersion: "1.0.0",
        cacheDir: join(dir, subdir),
        feedBaseUrl: "https://updates.example.com/desktop",
        trustedPublicKeysPem: keys,
        requireSignature: true,
        fetch: async (input) =>
          String(input).endsWith(".json")
            ? new Response(JSON.stringify(manifest), { status: 200 })
            : chunkedResponse([payload], { "content-length": String(payload.byteLength) }),
      });

    // Valid SHA-512 + Ed25519 signature succeeds.
    const valid = buildAdapter(
      {
        version: "1.4.0",
        url: "https://updates.example.com/files/goat2-1.4.0.zip",
        sha512: sha512Hex,
        signature: signatureB64,
        size: payload.byteLength,
      },
      [pubPem],
      "valid",
    );
    await valid.checkForUpdates();
    const files = await valid.downloadUpdate();
    assert.equal(files.length, 1);

    // Wrong public key is rejected.
    const wrongKey = buildAdapter(
      {
        version: "1.4.0",
        url: "https://updates.example.com/files/goat2-1.4.0.zip",
        sha512: sha512Hex,
        signature: signatureB64,
        size: payload.byteLength,
      },
      [wrongPubPem],
      "wrong-key",
    );
    await wrongKey.checkForUpdates();
    await assert.rejects(() => wrongKey.downloadUpdate(), /signature verification failed/i);
    assert.deepEqual(await readdir(join(dir, "wrong-key")), []);

    // Missing signature when requireSignature=true is rejected.
    const unsigned = buildAdapter(
      {
        version: "1.4.0",
        url: "https://updates.example.com/files/goat2-1.4.0.zip",
        sha512: sha512Hex,
        size: payload.byteLength,
      },
      [pubPem],
      "unsigned",
    );
    await unsigned.checkForUpdates();
    await assert.rejects(() => unsigned.downloadUpdate(), /missing a required cryptographic signature/i);
    assert.deepEqual(await readdir(join(dir, "unsigned")), []);
  });

  it("detects downloaded artifact tampering and running bundle swap before quitAndInstall", async () => {
    const dir = await makeTempDir();
    const bundlePath = join(dir, "GOAT.app");
    await writeFile(bundlePath, "original-bundle");
    const payload = Buffer.from("verified-update-bytes");
    const manifest: UpdateFeedManifest = {
      version: "1.5.0",
      url: "https://updates.example.com/files/goat2-1.5.0.zip",
      sha256: sha256Hex(payload),
      size: payload.byteLength,
    };

    let installCalls = 0;
    const makeAdapter = (subdir: string) =>
      createElectronUpdaterAdapter({
        currentVersion: "1.0.0",
        cacheDir: join(dir, subdir),
        feedBaseUrl: "https://updates.example.com/desktop",
        bundlePath,
        fetch: async (input) =>
          String(input).endsWith(".json")
            ? new Response(JSON.stringify(manifest), { status: 200 })
            : chunkedResponse([payload], { "content-length": String(payload.byteLength) }),
        verifyDownloadedArtifact: async () => undefined,
        installUpdate: async () => {
          installCalls += 1;
        },
      });

    // Case 1: Tamper with cached downloaded file after download completes.
    const adapter1 = makeAdapter("swap-artifact");
    await adapter1.checkForUpdates();
    const [downloadedPath] = await adapter1.downloadUpdate();
    await writeFile(downloadedPath ?? "", "tampered-update-bytes");
    assert.equal(await adapter1.detectBundleSwap(), true);
    await assert.rejects(() => adapter1.quitAndInstall(), /bundle or update artifact swap/i);
    assert.equal(installCalls, 0);

    // Case 2: Swap the running bundle inode on disk between download and install.
    const adapter2 = makeAdapter("swap-bundle");
    await adapter2.checkForUpdates();
    await adapter2.downloadUpdate();
    await rm(bundlePath);
    await writeFile(bundlePath, "swapped-bundle-with-new-inode");
    assert.equal(await adapter2.detectBundleSwap(), true);
    await assert.rejects(() => adapter2.quitAndInstall(), /bundle or update artifact swap/i);
    assert.equal(installCalls, 0);
  });

  it("streams ECDSA P-256 signature verification and detects .app directory bundle interior swaps", async () => {
    const dir = await makeTempDir();
    const appDir = join(dir, "GOAT.app");
    const contentsDir = join(appDir, "Contents");
    const macOsDir = join(contentsDir, "MacOS");
    await mkdir(macOsDir, { recursive: true });
    await writeFile(join(contentsDir, "Info.plist"), "<plist>1.0.0</plist>");
    await writeFile(join(macOsDir, "GOAT"), "original-main-binary");

    const payload = Buffer.from("ecdsa-streamed-update-payload-".repeat(128));
    const { publicKey, privateKey } = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const signer = createSign("sha256");
    signer.update(payload);
    const sigB64 = signer.sign(privateKey).toString("base64");

    const manifest: UpdateFeedManifest = {
      version: "1.6.0",
      url: "https://updates.example.com/files/goat2-1.6.0.zip",
      sha256: sha256Hex(payload),
      signature: sigB64,
      size: payload.byteLength,
    };

    let installCalls = 0;
    const makeAppAdapter = (subdir: string) =>
      createElectronUpdaterAdapter({
        currentVersion: "1.0.0",
        cacheDir: join(dir, subdir),
        feedBaseUrl: "https://updates.example.com/desktop",
        bundlePath: appDir,
        trustedPublicKeysPem: [pubPem],
        fetch: async (input) =>
          String(input).endsWith(".json")
            ? new Response(JSON.stringify(manifest), { status: 200 })
            : chunkedResponse([payload], { "content-length": String(payload.byteLength) }),
        installUpdate: async () => {
          installCalls += 1;
        },
      });

    // Mutate Contents/Info.plist inside the .app directory bundle (root directory mtime/ino stays unchanged).
    const plistAdapter = makeAppAdapter("dir-plist");
    await plistAdapter.checkForUpdates();
    await plistAdapter.downloadUpdate();
    assert.equal(await plistAdapter.detectBundleSwap(), false);
    await writeFile(join(contentsDir, "Info.plist"), "<plist>tampered</plist>");
    assert.equal(await plistAdapter.detectBundleSwap(), true);
    await assert.rejects(() => plistAdapter.quitAndInstall(), /bundle or update artifact swap/i);
    assert.equal(installCalls, 0);

    // Mutate Contents/MacOS/GOAT inside the .app directory bundle.
    const binAdapter = makeAppAdapter("dir-bin");
    await binAdapter.checkForUpdates();
    await binAdapter.downloadUpdate();
    assert.equal(await binAdapter.detectBundleSwap(), false);
    await writeFile(join(macOsDir, "GOAT"), "tampered-main-binary");
    assert.equal(await binAdapter.detectBundleSwap(), true);
    await assert.rejects(() => binAdapter.quitAndInstall(), /bundle or update artifact swap/i);
    assert.equal(installCalls, 0);

    // Unmodified .app directory bundle passes and installs cleanly via streaming ECDSA signature.
    const cleanAdapter = makeAppAdapter("dir-clean");
    await cleanAdapter.checkForUpdates();
    await cleanAdapter.downloadUpdate();
    assert.equal(await cleanAdapter.detectBundleSwap(), false);
    await cleanAdapter.quitAndInstall();
    assert.equal(installCalls, 1);
  });

  it("installs a downloaded update on quit through ElectronUpdaterAdapter when installPolicy is install-on-quit", async () => {
    const dir = await makeTempDir();
    const storage = createFileUpdateStorage(join(dir, "state"), "1.0.0");
    const payload = Buffer.from("quit-install-payload");
    const manifest: UpdateFeedManifest = {
      version: "1.1.0",
      url: "http://127.0.0.1:41234/goat2-1.1.0.zip",
      sha256: sha256Hex(payload),
      size: payload.byteLength,
      releaseNotes: "- feat: install on quit",
    };

    let beforeQuitCalled = 0;
    let installedFile: string | null = null;
    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "cache"),
      feedBaseUrl: "http://127.0.0.1:41234/feed",
      fetch: async (input) => {
        if (String(input).endsWith(".json")) {
          return new Response(JSON.stringify(manifest), { status: 200 });
        }
        return chunkedResponse([payload], { "content-length": String(payload.byteLength) });
      },
      verifyDownloadedArtifact: async () => undefined,
      onBeforeQuitAndInstall: () => {
        beforeQuitCalled += 1;
      },
      installUpdate: async (file) => {
        installedFile = file;
      },
    });

    const updates = new DesktopUpdates({
      currentVersion: "1.0.0",
      channel: "latest",
      installPolicy: "install-on-quit",
      updater: adapter,
      storage,
      runningWork: { count: () => 0, subscribe: () => () => undefined },
      askInstall: async () => "now",
      autoDownload: false,
    });
    updates.configure();
    try {
      await updates.check();
      const dlRes = await updates.download();
      assert.equal(dlRes.completed, true);
      assert.equal(installedFile, null);

      const installedOnQuit = await updates.installOnQuit();
      assert.equal(installedOnQuit, true);
      assert.equal(beforeQuitCalled, 1);
      assert.equal(installedFile, join(dir, "cache", "goat2-1.1.0.zip"));
      assert.equal(await storage.readNotAppliedInstallVersion(), "1.1.0");
    } finally {
      updates.dispose();
    }
  });
});
