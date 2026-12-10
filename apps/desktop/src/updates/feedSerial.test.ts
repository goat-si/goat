import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { mkdir, mkdtemp, rm, stat, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { createDesktopUpdaterBackend } from "./desktopUpdateBackend.ts";
import { createElectronUpdaterAdapter } from "./ElectronUpdaterAdapter.ts";
import {
  assertManifestSerialMonotonic,
  createFileFeedSerialStore,
  DESKTOP_UPDATE_FEED_SERIAL_FILE,
  parseManifestSerial,
} from "./feedSerial.ts";
import { createCanonicalManifestPayload } from "./updateIntegrity.ts";
import { FakeIpcMain, makeIdleWork, makeSignedFixture } from "../test-fixtures/updaterBackendTestkit.ts";

const tempDirs: string[] = [];

async function makeTempDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-feed-serial-"));
  tempDirs.push(dir);
  return dir;
}

afterEach(async () => {
  for (const dir of tempDirs.splice(0)) await rm(dir, { recursive: true, force: true });
});

function sha256Hex(data: Buffer): string {
  return createHash("sha256").update(data).digest("hex");
}

describe("signed feed monotonic serial (anti-rollback / anti-replay)", () => {
  it("parses positive safe integer serials and rejects malformed values", () => {
    assert.equal(parseManifestSerial(undefined), null);
    assert.equal(parseManifestSerial(1), 1);
    assert.equal(parseManifestSerial(1_796_950_000), 1_796_950_000);
    for (const bad of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, Number.MAX_SAFE_INTEGER + 1, "42", null, true, {}]) {
      assert.throws(() => parseManifestSerial(bad), /serial/i);
    }
  });

  it("enforces monotonic floor and blocks serial stripping once a floor is established", () => {
    assert.equal(assertManifestSerialMonotonic({ serial: undefined, lastSeenSerial: null }), null);
    assert.throws(
      () => assertManifestSerialMonotonic({ serial: undefined, lastSeenSerial: null, required: true }),
      /serial/i,
    );
    assert.equal(assertManifestSerialMonotonic({ serial: 100, lastSeenSerial: null }), 100);
    assert.equal(assertManifestSerialMonotonic({ serial: 100, lastSeenSerial: 100 }), 100);
    assert.equal(assertManifestSerialMonotonic({ serial: 101, lastSeenSerial: 100 }), 101);
    assert.throws(
      () => assertManifestSerialMonotonic({ serial: 99, lastSeenSerial: 100 }),
      /rollback|older/i,
    );
    assert.throws(
      () => assertManifestSerialMonotonic({ serial: undefined, lastSeenSerial: 100 }),
      /rollback|older|serial/i,
    );
  });

  it("persists per-channel serial floors atomically with mode 0600 and ignores regressions", async () => {
    const dir = await makeTempDir();
    const store = createFileFeedSerialStore(dir);
    assert.equal(await store.readFeedSerial("latest"), null);

    await store.writeFeedSerial("latest", 200);
    await store.writeFeedSerial("nightly", 50);
    assert.equal(await store.readFeedSerial("latest"), 200);
    assert.equal(await store.readFeedSerial("stable"), 200); // alias -> latest
    assert.equal(await store.readFeedSerial("nightly"), 50);

    // Writing a lower serial must never lower the stored floor.
    await store.writeFeedSerial("latest", 150);
    assert.equal(await store.readFeedSerial("latest"), 200);

    if (process.platform !== "win32") {
      const info = await stat(join(dir, DESKTOP_UPDATE_FEED_SERIAL_FILE));
      assert.equal(info.mode & 0o777, 0o600);
    }
  });

  it("rejects rolled-back or serial-stripped signed manifests and never advances floor on failed verification", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("signed-serial-artifact");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const artifactSig = sign(null, payload, privateKey).toString("base64");
    const now = Date.parse("2026-12-11T00:00:00Z");

    const signFeed = (fields: Record<string, unknown>) => ({
      ...fields,
      manifestSignature: sign(null, createCanonicalManifestPayload(fields), privateKey).toString("base64"),
      manifestSignatureAlgorithm: "ed25519",
    });

    const base = {
      version: "1.2.0",
      channel: "latest",
      expiresAt: "2027-01-11T00:00:00Z",
      url: "https://updates.example.com/files/goat2-1.2.0.dmg",
      sha256: sha256Hex(payload),
      signature: artifactSig,
      size: payload.byteLength,
    };

    const store = createFileFeedSerialStore(join(dir, "state"));
    let currentManifest: Record<string, unknown> = signFeed({ ...base, serial: 999_999, expiresAt: "2020-01-01T00:00:00Z" });

    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "cache"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignature: true,
      requireSignedManifest: true,
      now: () => now,
      readFeedSerial: (ch) => store.readFeedSerial(ch),
      writeFeedSerial: (ch, serial) => store.writeFeedSerial(ch, serial),
      fetch: async () => new Response(JSON.stringify(currentManifest), { status: 200 }),
    });

    // 1. Expired manifest with huge serial MUST fail and MUST NOT poison the persisted floor.
    await assert.rejects(() => adapter.checkForUpdates(), /signature verification failed/i);
    assert.equal(await store.readFeedSerial("latest"), null);

    // 2. Tampered serial breaks Ed25519 manifest signature and MUST NOT advance floor.
    currentManifest = { ...signFeed({ ...base, serial: 100 }), serial: 101 };
    await assert.rejects(() => adapter.checkForUpdates(), /signature verification failed/i);
    assert.equal(await store.readFeedSerial("latest"), null);

    // 3. Valid signed feed with serial 100 succeeds and persists floor 100.
    currentManifest = signFeed({ ...base, serial: 100 });
    await adapter.checkForUpdates();
    assert.equal(await store.readFeedSerial("latest"), 100);

    // 4. Re-checking the same serial 100 succeeds (idempotent).
    await adapter.checkForUpdates();
    assert.equal(await store.readFeedSerial("latest"), 100);

    // 5. Replaying an older validly signed feed with serial 99 is refused!
    currentManifest = signFeed({ ...base, serial: 99 });
    await assert.rejects(() => adapter.checkForUpdates(), /rollback|older/i);
    assert.equal(await store.readFeedSerial("latest"), 100);

    // 6. Stripping serial after floor 100 was established is refused!
    currentManifest = signFeed(base);
    await assert.rejects(() => adapter.checkForUpdates(), /rollback|older|serial/i);

    // 7. Advancing to serial 105 succeeds and updates floor to 105.
    currentManifest = signFeed({ ...base, serial: 105 });
    await adapter.checkForUpdates();
    assert.equal(await store.readFeedSerial("latest"), 105);
  });

  it("desktopUpdateBackend wires persistent per-channel serial anti-rollback across restarts", async () => {
    const dir = await makeTempDir();
    const resourcesDir = join(dir, "resources");
    const userDataDir = join(dir, "userData");
    await mkdir(resourcesDir, { recursive: true });
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    await writeFile(join(resourcesDir, "release-public-key.pem"), publicKey.export({ type: "spki", format: "pem" }).toString());
    const execPath = join(dir, "goat2-desktop");
    await writeFile(execPath, "binary-1.0.0");
    const fixture = makeSignedFixture(Buffer.from("signed-linux-release-payload"), {
      version: "1.2.0",
      fileName: "goat2-1.2.0-x64.AppImage",
      signWith: privateKey,
    });

    const buildSigned = (serial: number) => {
      const fields: Record<string, unknown> = {
        ...fixture.manifest,
        channel: "latest",
        serial,
        expiresAt: new Date(Date.now() + 30 * 24 * 60 * 60 * 1000).toISOString(),
      };
      return {
        ...fields,
        manifestSignature: sign(null, createCanonicalManifestPayload(fields), privateKey).toString("base64"),
        manifestSignatureAlgorithm: "ed25519",
      };
    };

    const makeBackend = (feed: Record<string, unknown>) =>
      createDesktopUpdaterBackend({
        appVersion: "1.0.0",
        isPackaged: true,
        isDevChannel: false,
        userDataDir,
        execPath,
        resourcesPath: resourcesDir,
        packagedFeedBaseUrl: "https://updates.example.com/desktop",
        platform: "linux",
        arch: "x64",
        env: {},
        fetch: async (input) =>
          String(input).endsWith(".json")
            ? new Response(JSON.stringify(feed), { status: 200 })
            : fixture.fetch(input),
        runningWork: makeIdleWork(),
        ipcMain: new FakeIpcMain(),
        isTrustedInvoke: () => true,
        getBroadcastTargets: () => [],
        askInstall: async () => "now",
        openVerifiedArtifact: async () => "",
        quitApp: () => undefined,
        autoDownload: false,
      });

    const first = makeBackend(buildSigned(500));
    try {
      await first.adapter.checkForUpdates();
    } finally {
      first.dispose();
    }

    // Second process instance against the same userDataDir refuses replay of serial 499.
    const second = makeBackend(buildSigned(499));
    try {
      await assert.rejects(() => second.adapter.checkForUpdates(), /rollback|older/i);
    } finally {
      second.dispose();
    }

    // Corrupting or truncating the persisted floor DB fails closed across restarts instead of accepting older feeds.
    const floorPath = join(userDataDir, "updates", DESKTOP_UPDATE_FEED_SERIAL_FILE);
    await writeFile(floorPath, "not-a-valid-sqlite-database", "utf8");
    const afterCorrupt = makeBackend(buildSigned(499));
    try {
      await assert.rejects(() => afterCorrupt.adapter.checkForUpdates(), /serial/i);
    } finally {
      afterCorrupt.dispose();
    }

    await writeFile(floorPath, "", "utf8");
    const afterTruncated = makeBackend(buildSigned(499));
    try {
      await assert.rejects(() => afterTruncated.adapter.checkForUpdates(), /serial/i);
    } finally {
      afterTruncated.dispose();
    }

    const decoyPath = join(dir, "decoy.sqlite");
    await writeFile(decoyPath, "decoy", "utf8");
    await rm(floorPath, { force: true });
    await symlink(decoyPath, floorPath);
    const afterSymlink = makeBackend(buildSigned(499));
    try {
      await assert.rejects(() => afterSymlink.adapter.checkForUpdates(), /serial/i);
    } finally {
      afterSymlink.dispose();
    }
  });

  it("serializes concurrent store instances without regressing floor and refuses missing artifact signature before advancing", async () => {
    const dir = await makeTempDir();
    const storeA = createFileFeedSerialStore(dir);
    const storeB = createFileFeedSerialStore(dir);

    // Concurrent multi-instance writes (simulating cross-process overlap) always retain the highest serial.
    await Promise.all([
      storeA.writeFeedSerial("latest", 300),
      storeB.writeFeedSerial("latest", 450),
      storeA.writeFeedSerial("latest", 250),
      storeB.writeFeedSerial("latest", 400),
    ]);
    assert.equal(await storeA.readFeedSerial("latest"), 450);
    assert.equal(await storeB.readFeedSerial("latest"), 450);

    // A signed manifest missing the required artifact signature fails before advancing the persisted floor.
    const payload = Buffer.from("unsigned-artifact-payload");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const now = Date.parse("2026-12-11T00:00:00Z");
    const unsignedArtifactFields: Record<string, unknown> = {
      version: "1.3.0",
      channel: "latest",
      serial: 999,
      expiresAt: "2027-01-11T00:00:00Z",
      url: "https://updates.example.com/files/goat2-1.3.0.dmg",
      sha256: sha256Hex(payload),
      size: payload.byteLength,
    };
    const signedManifestMissingArtifactSig = {
      ...unsignedArtifactFields,
      manifestSignature: sign(null, createCanonicalManifestPayload(unsignedArtifactFields), privateKey).toString("base64"),
      manifestSignatureAlgorithm: "ed25519",
    };
    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "cache"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignature: true,
      requireSignedManifest: true,
      requireFeedSerial: true,
      now: () => now,
      readFeedSerial: (ch) => storeA.readFeedSerial(ch),
      writeFeedSerial: (ch, serial) => storeA.writeFeedSerial(ch, serial),
      fetch: async (input) =>
        String(input).endsWith(".dmg")
          ? new Response(payload, { status: 200 })
          : new Response(JSON.stringify(signedManifestMissingArtifactSig), { status: 200 }),
    });
    await adapter.checkForUpdates();
    assert.equal(await storeA.readFeedSerial("latest"), 450, "broken manifest missing artifact signature must not poison serial floor");
    await assert.rejects(() => adapter.downloadUpdate(), /missing a required cryptographic signature/i);
    assert.equal(await storeA.readFeedSerial("latest"), 450);
  });

  it("rejects stale offer under lock when two adapters interleave concurrently (serial 200 commits before 100)", async () => {
    const dir = await makeTempDir();
    const payload = Buffer.from("interleaved-artifact");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const artifactSig = sign(null, payload, privateKey).toString("base64");
    const now = Date.parse("2026-12-11T00:00:00Z");

    const buildSigned = (version: string, serial: number) => {
      const fields: Record<string, unknown> = {
        version,
        channel: "latest",
        serial,
        expiresAt: "2027-01-11T00:00:00Z",
        url: `https://updates.example.com/files/goat2-${version}.dmg`,
        sha256: sha256Hex(payload),
        signature: artifactSig,
        size: payload.byteLength,
      };
      return {
        ...fields,
        manifestSignature: sign(null, createCanonicalManifestPayload(fields), privateKey).toString("base64"),
        manifestSignatureAlgorithm: "ed25519",
      };
    };

    const storeA = createFileFeedSerialStore(dir);
    const storeB = createFileFeedSerialStore(dir);
    let releaseA!: () => void;
    const gateA = new Promise<void>((resolve) => { releaseA = resolve; });
    let adapterAFetched!: () => void;
    const aFetched = new Promise<void>((resolve) => { adapterAFetched = resolve; });

    const emittedByA: string[] = [];
    const adapterA = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "cacheA"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignature: true,
      requireSignedManifest: true,
      requireFeedSerial: true,
      now: () => now,
      admitFeedSerial: (params) => storeA.admitFeedSerial(params),
      fetch: async () => {
        adapterAFetched();
        await gateA;
        return new Response(JSON.stringify(buildSigned("1.1.0", 100)), { status: 200 });
      },
    });
    adapterA.on("update-available", () => emittedByA.push("update-available"));

    const adapterB = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir: join(dir, "cacheB"),
      feedBaseUrl: "https://updates.example.com/desktop",
      trustedPublicKeysPem: [pubPem],
      requireSignature: true,
      requireSignedManifest: true,
      requireFeedSerial: true,
      now: () => now,
      admitFeedSerial: (params) => storeB.admitFeedSerial(params),
      fetch: async () => new Response(JSON.stringify(buildSigned("1.2.0", 200)), { status: 200 }),
    });

    // Both checks start while floor is still empty; B commits serial 200 before A reaches admission.
    const checkA = adapterA.checkForUpdates();
    await aFetched;
    await adapterB.checkForUpdates();
    assert.equal(await storeB.readFeedSerial("latest"), 200);
    releaseA();

    await assert.rejects(() => checkA, /rollback|older/i);
    assert.deepEqual(emittedByA, [], "stale interleaved adapter A must never emit update-available");
    assert.equal(await storeA.readFeedSerial("latest"), 200);
  });

  it("enforces OS kernel locking across processes: never preempts a suspended holder and auto-releases on crash", async () => {
    const dir = await makeTempDir();
    const store = createFileFeedSerialStore(dir, { lockWaitMs: 120 });
    await store.writeFeedSerial("latest", 50);
    const dbPath = join(dir, DESKTOP_UPDATE_FEED_SERIAL_FILE);

    const holderScript = [
      'import { DatabaseSync } from "node:sqlite";',
      "const db = new DatabaseSync(process.argv[1]);",
      "const serial = Number(process.argv[2]);",
      'db.exec("BEGIN IMMEDIATE");',
      'db.prepare("INSERT INTO feed_serials (channel, serial) VALUES (?, ?) ON CONFLICT(channel) DO UPDATE SET serial = excluded.serial WHERE excluded.serial > feed_serials.serial").run("latest", serial);',
      'process.stdout.write("READY\\n");',
      "process.stdin.setEncoding('utf8');",
      'process.stdin.on("data", (chunk) => {',
      '  if (String(chunk).includes("COMMIT")) {',
      '    db.exec("COMMIT");',
      "    db.close();",
      "    process.exit(0);",
      "  }",
      "});",
    ].join("\n");

    const spawnHolder = (serial: number): Promise<{ child: ChildProcess; exited: Promise<void> }> =>
      new Promise((resolve, reject) => {
        const child = spawn(process.execPath, ["--input-type=module", "-e", holderScript, dbPath, String(serial)], {
          stdio: ["pipe", "pipe", "pipe"],
          env: { PATH: process.env["PATH"] ?? "" },
        });
        const exited = new Promise<void>((res) => child.once("exit", () => res()));
        let stdout = "";
        let stderr = "";
        // discipline-allow: test-fixed-sleep bounded 10s readiness timeout waiting for child READY line
        const timer = setTimeout(() => {
          child.kill("SIGKILL");
          reject(new Error(`holder child timed out waiting for READY; stderr=${stderr}`));
        }, 10_000);
        child.stderr.on("data", (d) => { stderr += String(d); });
        child.stdout.on("data", (d) => {
          stdout += String(d);
          if (stdout.includes("READY\n")) {
            clearTimeout(timer);
            resolve({ child, exited });
          }
        });
        child.once("error", (err) => {
          clearTimeout(timer);
          reject(err);
        });
        child.once("exit", (code) => {
          if (!stdout.includes("READY\n")) {
            clearTimeout(timer);
            reject(new Error(`holder child exited early (${String(code)}); stderr=${stderr}`));
          }
        });
      });

    // 1. Live holder holds BEGIN IMMEDIATE across the entire lockWaitMs window; parent fails closed and never preempts it.
    const live = await spawnHolder(200);
    try {
      await assert.rejects(
        () => store.admitFeedSerial({ channel: "latest", serial: 100, required: true }),
        /serial/i,
      );
      live.child.stdin?.write("COMMIT\n");
      await live.exited;
    } finally {
      if (live.child.exitCode === null && live.child.signalCode === null) {
        live.child.kill("SIGKILL");
        await live.exited;
      }
    }
    assert.equal(await store.readFeedSerial("latest"), 200);
    await assert.rejects(
      () => store.admitFeedSerial({ channel: "latest", serial: 100, required: true }),
      /rollback|older/i,
    );

    // 2. Crashed holder (SIGKILL while holding BEGIN IMMEDIATE with uncommitted 999): OS kernel auto-releases lock and rolls back.
    const doomed = await spawnHolder(999);
    try {
      doomed.child.kill("SIGKILL");
      await doomed.exited;
    } finally {
      if (doomed.child.exitCode === null && doomed.child.signalCode === null) {
        doomed.child.kill("SIGKILL");
        await doomed.exited;
      }
    }
    const admitted = await store.admitFeedSerial({ channel: "latest", serial: 250, required: true });
    assert.equal(admitted, 250);
    assert.equal(await store.readFeedSerial("latest"), 250);
  });
});
