import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdtemp, readdir, readFile, rm } from "node:fs/promises";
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

  it("refuses quitAndInstall without code-signature verification and skips onBeforeQuitAndInstall on failure", async () => {
    const dir = await makeTempDir();
    const cacheDir = join(dir, "cache");
    const payload = Buffer.from("signed-or-unsigned-payload");
    const manifest: UpdateFeedManifest = {
      version: "1.2.0",
      url: "https://updates.example.com/files/goat2-1.2.0.zip",
      sha256: sha256Hex(payload),
      size: payload.byteLength,
    };
    const fakeFetch: typeof globalThis.fetch = async (input) =>
      String(input).endsWith(".json")
        ? new Response(JSON.stringify(manifest), { status: 200 })
        : chunkedResponse([payload], { "content-length": String(payload.byteLength) });

    let beforeCalled = false;
    let installCalled = false;
    const unverified = createElectronUpdaterAdapter({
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
    });
    await unverified.checkForUpdates();
    await unverified.downloadUpdate();
    await assert.rejects(() => unverified.quitAndInstall(), /signature verification/i);
    assert.equal(beforeCalled, false);
    assert.equal(installCalled, false);

    const rejected = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/desktop",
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
});
