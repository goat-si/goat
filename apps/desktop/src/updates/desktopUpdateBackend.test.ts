import assert from "node:assert/strict";
import { generateKeyPairSync, sign } from "node:crypto";
import { lstat, mkdir, mkdtemp, readdir, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { desktopChannelIdentity, GOAT2_DESKTOP_UPDATE_FEED_BASE_URL } from "../app/desktopChannel.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import {
  BUNDLED_RELEASE_PUBLIC_KEY_FILENAME,
  createDesktopUpdaterBackend,
  decodeEd25519PublicKeysToPem,
  MAX_RELEASE_PUBLIC_KEY_BYTES,
  resolveDesktopBundlePath,
  resolveDesktopReleasePublicKeys,
  type DesktopUpdaterBackend,
} from "./desktopUpdateBackend.ts";
import type { UpdaterIpcEvent } from "./DesktopUpdaterIpc.ts";
import type { DesktopUpdateState } from "./updateMachine.ts";
import { SWAP_HELPER_SCRIPT } from "./applyVerifiedUpdate.ts";
import { AUTO_RESTART_AWAY_SECONDS } from "./updatePresence.ts";
import { makeFakeInPlaceDeps } from "../test-fixtures/fakeInPlaceUpdateDeps.ts";
import { FakeIpcMain, makeIdleWork, makeSignedFixture } from "../test-fixtures/updaterBackendTestkit.ts";

const tempDirs: string[] = [];

async function makeTempDir(): Promise<string> {
  // Resolved: on macOS tmpdir() is under /var, a link to /private/var, and the code under test resolves paths.
  const dir = await realpath(await mkdtemp(join(tmpdir(), "goat2-updater-backend-")));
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


describe("decodeEd25519PublicKeysToPem", () => {
  it("accepts Ed25519 SPKI PEM, escaped-newline PEM, multi-key PEM, 64-char hex, base64, and raw binary", () => {
    const first = generateKeyPairSync("ed25519");
    const second = generateKeyPairSync("ed25519");
    const pem1 = first.publicKey.export({ type: "spki", format: "pem" }).toString();
    const pem2 = second.publicKey.export({ type: "spki", format: "pem" }).toString();
    const der1 = first.publicKey.export({ type: "spki", format: "der" });
    const raw32 = der1.subarray(der1.byteLength - 32);

    assert.deepEqual(decodeEd25519PublicKeysToPem(pem1), [pem1]);
    assert.deepEqual(decodeEd25519PublicKeysToPem(pem1.replaceAll("\n", "\\n")), [pem1]);
    assert.deepEqual(decodeEd25519PublicKeysToPem(`${pem1}\n${pem2}`), [pem1, pem2]);
    assert.deepEqual(decodeEd25519PublicKeysToPem(raw32.toString("hex")), [pem1]);
    assert.deepEqual(decodeEd25519PublicKeysToPem(raw32.toString("base64")), [pem1]);
    assert.deepEqual(
      decodeEd25519PublicKeysToPem(der1.toString("base64").replace(/=+$/u, "")),
      [pem1],
    );
    assert.deepEqual(decodeEd25519PublicKeysToPem(raw32), [pem1]);
    assert.deepEqual(decodeEd25519PublicKeysToPem(der1), [pem1]);
  });

  it("rejects empty, whitespace, non-Ed25519, private, malformed, trailing-garbage, and oversized keys", () => {
    const ed = generateKeyPairSync("ed25519");
    const ec = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
    const edPem = ed.publicKey.export({ type: "spki", format: "pem" }).toString();
    const edPrivPem = ed.privateKey.export({ type: "pkcs8", format: "pem" }).toString();
    const ecPem = ec.publicKey.export({ type: "spki", format: "pem" }).toString();

    assert.throws(() => decodeEd25519PublicKeysToPem(""), /empty/i);
    assert.throws(() => decodeEd25519PublicKeysToPem("   \n\t  "), /empty/i);
    assert.throws(() => decodeEd25519PublicKeysToPem(Buffer.alloc(0)), /empty/i);
    assert.throws(() => decodeEd25519PublicKeysToPem("not-a-valid-key"), /Invalid Ed25519/i);
    assert.throws(() => decodeEd25519PublicKeysToPem("ab".repeat(31)), /Invalid Ed25519/i);
    assert.throws(() => decodeEd25519PublicKeysToPem(ecPem), /Ed25519/i);
    assert.throws(() => decodeEd25519PublicKeysToPem(edPrivPem), /public keys/i);
    assert.throws(() => decodeEd25519PublicKeysToPem(`${edPem}\nextra-garbage`), /unexpected content/i);
    assert.throws(
      () => decodeEd25519PublicKeysToPem("a".repeat(MAX_RELEASE_PUBLIC_KEY_BYTES + 1)),
      /maximum allowed size/i,
    );
  });
});

describe("resolveDesktopReleasePublicKeys", () => {
  it("fails closed when missing, whitespace-only, unreadable, empty, symlinked, or malformed", async () => {
    const dir = await makeTempDir();
    const { publicKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();

    // Missing env vars
    const missing = resolveDesktopReleasePublicKeys({ isPackaged: false, env: {} });
    assert.equal(missing.ok, false);
    if (!missing.ok) assert.match(missing.reason, /not configured/i);

    // Empty / whitespace-only env vars
    const whitespace = resolveDesktopReleasePublicKeys({
      isPackaged: false,
      env: {
        GOAT2_RELEASE_PUBLIC_KEY: "   \n  ",
        GOAT2_RELEASE_PUBLIC_KEY_PATH: "\t  ",
      },
    });
    assert.equal(whitespace.ok, false);

    // Missing key path MUST NOT fall back to inline key
    const missingPath = resolveDesktopReleasePublicKeys({
      isPackaged: false,
      env: {
        GOAT2_RELEASE_PUBLIC_KEY_PATH: join(dir, "does-not-exist.pem"),
        GOAT2_RELEASE_PUBLIC_KEY: pubPem,
      },
    });
    assert.equal(missingPath.ok, false);
    if (!missingPath.ok) assert.match(missingPath.reason, /missing/i);

    // Empty key file
    const emptyFile = join(dir, "empty.pem");
    await writeFile(emptyFile, "");
    const emptyRes = resolveDesktopReleasePublicKeys({
      isPackaged: false,
      env: { GOAT2_RELEASE_PUBLIC_KEY_PATH: emptyFile },
    });
    assert.equal(emptyRes.ok, false);
    if (!emptyRes.ok) assert.match(emptyRes.reason, /empty/i);

    // Symlink key file is refused
    const realFile = join(dir, "real.pem");
    const linkFile = join(dir, "link.pem");
    await writeFile(realFile, pubPem);
    await symlink(realFile, linkFile);
    const linkRes = resolveDesktopReleasePublicKeys({
      isPackaged: false,
      env: { GOAT2_RELEASE_PUBLIC_KEY_PATH: linkFile },
    });
    assert.equal(linkRes.ok, false);
    if (!linkRes.ok) assert.match(linkRes.reason, /non-symlink/i);

    // Directory path is refused
    const dirRes = resolveDesktopReleasePublicKeys({
      isPackaged: false,
      env: { GOAT2_RELEASE_PUBLIC_KEY_PATH: dir },
    });
    assert.equal(dirRes.ok, false);

    // Packaged bundled key wins over env vars and fails closed if corrupt
    const resourcesDir = join(dir, "resources");
    await mkdir(resourcesDir, { recursive: true });
    const bundledKeyPath = join(resourcesDir, BUNDLED_RELEASE_PUBLIC_KEY_FILENAME);
    await writeFile(bundledKeyPath, pubPem);
    const envOther = generateKeyPairSync("ed25519").publicKey
      .export({ type: "spki", format: "pem" })
      .toString();
    const bundledOk = resolveDesktopReleasePublicKeys({
      isPackaged: true,
      resourcesPath: resourcesDir,
      env: { GOAT2_RELEASE_PUBLIC_KEY: envOther },
    });
    assert.equal(bundledOk.ok, true);
    if (bundledOk.ok) {
      assert.equal(bundledOk.source, "bundled");
      assert.deepEqual(bundledOk.keysPem, [pubPem]);
    }

    await writeFile(bundledKeyPath, "corrupt-key");
    const bundledCorrupt = resolveDesktopReleasePublicKeys({
      isPackaged: true,
      resourcesPath: resourcesDir,
      env: { GOAT2_RELEASE_PUBLIC_KEY: envOther },
    });
    assert.equal(bundledCorrupt.ok, false);

    // Packaged build with missing bundled key MUST NOT fall back to env vars (F2)
    const emptyResourcesDir = join(dir, "empty-resources");
    await mkdir(emptyResourcesDir, { recursive: true });
    const packagedMissingBundled = resolveDesktopReleasePublicKeys({
      isPackaged: true,
      resourcesPath: emptyResourcesDir,
      env: {
        GOAT2_RELEASE_PUBLIC_KEY: envOther,
        GOAT2_RELEASE_PUBLIC_KEY_PATH: realFile,
      },
    });
    assert.equal(packagedMissingBundled.ok, false);
    if (!packagedMissingBundled.ok) {
      assert.match(packagedMissingBundled.reason, /bundled.*missing/i);
    }

    const packagedNoResourcesPath = resolveDesktopReleasePublicKeys({
      isPackaged: true,
      resourcesPath: "   ",
      env: { GOAT2_RELEASE_PUBLIC_KEY: envOther },
    });
    assert.equal(packagedNoResourcesPath.ok, false);
    if (!packagedNoResourcesPath.ok) {
      assert.match(packagedNoResourcesPath.reason, /bundled.*missing/i);
    }
  });
});

describe("resolveDesktopBundlePath", () => {
  it("resolves .app bundle paths on macOS and executable paths on other platforms", () => {
    assert.equal(
      resolveDesktopBundlePath({
        platform: "darwin",
        isPackaged: true,
        execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
      }),
      "/Applications/GOAT 2.app",
    );
    assert.equal(
      resolveDesktopBundlePath({
        platform: "darwin",
        isPackaged: false,
        execPath: "/usr/local/bin/node",
        appPath: "/Applications/Electron.app/Contents/Resources/app.asar",
      }),
      "/Applications/Electron.app",
    );
    assert.equal(
      resolveDesktopBundlePath({
        platform: "linux",
        isPackaged: true,
        execPath: "/opt/goat2/goat2-desktop",
      }),
      "/opt/goat2/goat2-desktop",
    );
    assert.equal(
      resolveDesktopBundlePath({
        platform: "win32",
        isPackaged: true,
        execPath: "C:\\Program Files\\GOAT 2\\GOAT 2.exe",
      }),
      "C:\\Program Files\\GOAT 2\\GOAT 2.exe",
    );
    assert.equal(resolveDesktopBundlePath({ platform: "linux", execPath: "   " }), undefined);
  });
});

describe("createDesktopUpdaterBackend", () => {
  const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };

  it("wires IPC, bundlePath, Ed25519 verification via GOAT2_RELEASE_PUBLIC_KEY, and verified install", async () => {
    const dir = await makeTempDir();
    const userDataDir = join(dir, "userData");
    const appDir = join(dir, "GOAT 2.app");
    const macOsDir = join(appDir, "Contents", "MacOS");
    await mkdir(macOsDir, { recursive: true });
    await writeFile(join(appDir, "Contents", "Info.plist"), "<plist>1.0.0</plist>");
    const execPath = join(macOsDir, "GOAT 2");
    await writeFile(execPath, "binary-1.0.0");

    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const payload = Buffer.from("signed-macos-dmg-release-payload");
    const fixture = makeSignedFixture(payload, {
      version: "1.2.0",
      fileName: "goat2-1.2.0-arm64.dmg",
      signWith: privateKey,
    });

    const ipcMain = new FakeIpcMain();
    const work = makeIdleWork();
    const broadcastStatuses: string[] = [];
    const openedFiles: string[] = [];
    let quitCalls = 0;
    const inPlace = makeFakeInPlaceDeps({ appName: "GOAT 2.app" });

    const backend: DesktopUpdaterBackend = createDesktopUpdaterBackend({
      inPlaceUpdateDeps: inPlace,
      processId: 4242,
      appVersion: "1.0.0",
      isPackaged: false,
      isDevChannel: false,
      userDataDir,
      execPath,
      platform: "darwin",
      arch: "arm64",
      env: {
        GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
        GOAT2_RELEASE_PUBLIC_KEY: pubPem,
      },
      fetch: fixture.fetch,
      runningWork: work,
      ipcMain,
      isTrustedInvoke: (event) => event === trustedEvent,
      getBroadcastTargets: () => [
        {
          isDestroyed: () => false,
          send: (_channel, state) => broadcastStatuses.push(state.status),
        },
      ],
      askInstall: async () => "now",
      openVerifiedArtifact: async (filePath) => {
        openedFiles.push(filePath);
        return "";
      },
      quitApp: () => {
        quitCalls += 1;
      },
      autoDownload: false,
    });

    assert.equal(backend.bundlePath, appDir);
    assert.equal(backend.releaseKeyResolution.ok, true);
    backend.configure();

    try {
      const initial = (await ipcMain.invoke(
        IPC_CHANNELS.UPDATE_GET_STATE,
        trustedEvent,
      )) as DesktopUpdateState;
      assert.equal(initial.status, "idle");
      assert.equal(initial.channel, "latest");

      const check = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent)) as {
        checked: boolean;
        state: DesktopUpdateState;
      };
      assert.equal(check.checked, true);
      assert.equal(check.state.status, "available");
      assert.equal(check.state.availableVersion, "1.2.0");

      const dl = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent)) as {
        accepted: boolean;
        completed: boolean;
        state: DesktopUpdateState;
      };
      assert.equal(dl.completed, true);
      assert.equal(dl.state.status, "downloaded");

      const install = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent)) as {
        accepted: boolean;
        completed: boolean;
        state: DesktopUpdateState;
      };
      assert.equal(install.completed, true);
      // The .dmg is never handed to Finder: it is mounted privately, the app is staged and a detached helper
      // swaps /Applications/<app> after this process exits and relaunches it.
      assert.deepEqual(openedFiles, []);
      const dmg = join(userDataDir, "updates", "cache", "goat2-1.2.0-arm64.dmg");
      assert.ok(inPlace.calls.some((c) => c.file === "hdiutil" && c.args[0] === "attach" && c.args.at(-1) === dmg));
      assert.ok(inPlace.calls.some((c) => c.file === "hdiutil" && c.args[0] === "detach"));
      assert.equal(inPlace.spawns.length, 1);
      assert.deepEqual(inPlace.spawns[0]!.args.slice(0, 5), ["-c", SWAP_HELPER_SCRIPT, "goat2-update-helper", "4242", appDir]);
      assert.equal(backend.isQuittingForUpdate(), true);
      assert.equal(quitCalls, 1);
      // The quit is cancelled after all: the waiting helper is told to leave the app alone, and the update can be
      // handed off again instead of being locked out behind a helper that will never swap.
      const cancelMarker = inPlace.spawns[0]!.args[15]!;
      await backend.cancelHandOff();
      assert.equal(backend.isQuittingForUpdate(), false);
      assert.equal((await lstat(cancelMarker)).isFile(), true);
      assert.equal(await backend.adapter.quitAndInstall(), undefined);
      assert.equal(inPlace.spawns.length, 2, "a new hand-off after the cancelled one");
      assert.ok(broadcastStatuses.includes("checking"));
      assert.ok(broadcastStatuses.includes("available"));
      assert.ok(broadcastStatuses.includes("downloading"));
      assert.ok(broadcastStatuses.includes("downloaded"));
    } finally {
      backend.dispose();
    }
    assert.equal(work.disposed, true);
    assert.equal(ipcMain.handlers.size, 0);
  });

  it("an automatic install gives way to a person who comes back while it stages: no helper, no quit", async () => {
    const dir = await makeTempDir();
    const appDir = join(dir, "GOAT 2.app");
    const macOsDir = join(appDir, "Contents", "MacOS");
    await mkdir(macOsDir, { recursive: true });
    await writeFile(join(appDir, "Contents", "Info.plist"), "<plist>1.0.0</plist>");
    const execPath = join(macOsDir, "GOAT 2");
    await writeFile(execPath, "binary-1.0.0");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const fixture = makeSignedFixture(Buffer.from("signed-macos-dmg-release-payload"), {
      version: "1.2.0",
      fileName: "goat2-1.2.0-arm64.dmg",
      signWith: privateKey,
    });
    // The backend asks before staging and again right before the handoff. First attempt: away, then back at the
    // computer by the time staging is done. Second attempt: away, but installs were paused meanwhile. Third: away
    // both times.
    const awayAnswers = [AUTO_RESTART_AWAY_SECONDS, 0, AUTO_RESTART_AWAY_SECONDS, AUTO_RESTART_AWAY_SECONDS, AUTO_RESTART_AWAY_SECONDS];
    let quitCalls = 0;
    const inPlace = makeFakeInPlaceDeps({ appName: "GOAT 2.app" });
    const backend = createDesktopUpdaterBackend({
      inPlaceUpdateDeps: inPlace,
      processId: 4242,
      appVersion: "1.0.0",
      isPackaged: false,
      isDevChannel: false,
      userDataDir: join(dir, "userData"),
      execPath,
      platform: "darwin",
      arch: "arm64",
      env: {
        GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
        GOAT2_RELEASE_PUBLIC_KEY: publicKey.export({ type: "spki", format: "pem" }).toString(),
      },
      fetch: fixture.fetch,
      runningWork: makeIdleWork(),
      ipcMain: new FakeIpcMain(),
      isTrustedInvoke: () => true,
      getBroadcastTargets: () => [],
      askInstall: async () => "now",
      openVerifiedArtifact: async () => "",
      quitApp: () => {
        quitCalls += 1;
      },
      autoDownload: false,
      presence: { awaySeconds: () => awayAnswers.shift() ?? 0 },
    });
    try {
      await backend.adapter.checkForUpdates();
      await backend.adapter.downloadUpdate();
      const outcome = await backend.adapter.quitAndInstall({ automatic: true });
      assert.equal(outcome, "deferred");
      assert.ok(inPlace.calls.some((c) => c.file === "hdiutil" && c.args[0] === "attach"), "it staged first");
      assert.equal(inPlace.spawns.length, 0, "no helper was started");
      assert.equal(quitCalls, 0);
      assert.equal(backend.isQuittingForUpdate(), false);
      backend.updates.setInstallPolicy("paused");
      assert.equal(await backend.adapter.quitAndInstall({ automatic: true }), "deferred", "a paused policy stops it at the handoff");
      assert.equal(inPlace.spawns.length, 0);
      backend.updates.setInstallPolicy("restart-when-idle");
      // Away again: the next automatic attempt hands off and relaunches in the background.
      const next = await backend.adapter.quitAndInstall({ automatic: true });
      assert.equal(next, undefined);
      assert.equal(inPlace.spawns.length, 1);
      // $12 relaunch activation (applyVerifiedUpdate.ts SWAP_HELPER_SCRIPT), before the cancel marker and journal.
      assert.equal(inPlace.spawns[0]!.args[14], "background");
      assert.equal(quitCalls, 1);
    } finally {
      backend.dispose();
    }
  });


  it("verifies via GOAT2_RELEASE_PUBLIC_KEY_PATH and runs installOnQuit without recursive quitApp", async () => {
    const dir = await makeTempDir();
    const userDataDir = join(dir, "userData");
    const execPath = join(dir, "goat2-desktop");
    await writeFile(execPath, "linux-binary-1.0.0");

    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const keyFile = join(dir, "release-key.pub");
    await writeFile(keyFile, publicKey.export({ type: "spki", format: "pem" }).toString());

    const payload = Buffer.from("signed-linux-appimage-payload");
    const fixture = makeSignedFixture(payload, {
      version: "1.3.0",
      fileName: "goat2-1.3.0-x86_64.AppImage",
      signWith: privateKey,
    });

    const ipcMain = new FakeIpcMain();
    const openedFiles: string[] = [];
    let quitCalls = 0;
    const inPlace = makeFakeInPlaceDeps();

    const backend = createDesktopUpdaterBackend({
      inPlaceUpdateDeps: inPlace,
      appVersion: "1.0.0",
      isPackaged: false,
      isDevChannel: false,
      userDataDir,
      execPath,
      platform: "linux",
      arch: "x64",
      env: {
        GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
        GOAT2_RELEASE_PUBLIC_KEY_PATH: keyFile,
        APPIMAGE: execPath,
      },
      fetch: fixture.fetch,
      runningWork: makeIdleWork(),
      ipcMain,
      isTrustedInvoke: (event) => event === trustedEvent,
      getBroadcastTargets: () => [],
      askInstall: async () => "now",
      openVerifiedArtifact: async (filePath) => {
        openedFiles.push(filePath);
        return "";
      },
      quitApp: () => {
        quitCalls += 1;
      },
      autoDownload: false,
    });
    backend.configure();
    try {
      await ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY, trustedEvent, "install-on-quit");
      await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);
      const dl = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent)) as {
        completed: boolean;
      };
      assert.equal(dl.completed, true);

      const installed = await backend.installOnQuit();
      assert.equal(installed, true);
      assert.deepEqual(openedFiles, []);
      assert.equal(inPlace.spawns.length, 1);
      assert.equal(inPlace.spawns[0]!.args[4], execPath);
      assert.equal(quitCalls, 0);
    } finally {
      backend.dispose();
    }
  });

  it("fails closed on missing key, invalid key, empty key file, missing signature, wrong key, and tampered payload", async () => {
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const wrongPair = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const payload = Buffer.from("authentic-release-binary-bytes");

    const dir = await makeTempDir();
    const emptyKeyFile = join(dir, "empty-key.pem");
    await writeFile(emptyKeyFile, "");

    const cases: ReadonlyArray<{
      readonly name: string;
      readonly env: Readonly<Record<string, string | undefined>>;
      readonly fixture: ReturnType<typeof makeSignedFixture>;
      readonly expectedMessage: RegExp;
    }> = [
      {
        name: "missing release public key",
        env: { GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop" },
        fixture: makeSignedFixture(payload, { signWith: privateKey }),
        expectedMessage: /release public key is not configured/i,
      },
      {
        name: "whitespace-only release public key",
        env: {
          GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
          GOAT2_RELEASE_PUBLIC_KEY: "   \t\n ",
        },
        fixture: makeSignedFixture(payload, { signWith: privateKey }),
        expectedMessage: /release public key is not configured/i,
      },
      {
        name: "invalid release public key format",
        env: {
          GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
          GOAT2_RELEASE_PUBLIC_KEY: "definitely-not-an-ed25519-key",
        },
        fixture: makeSignedFixture(payload, { signWith: privateKey }),
        expectedMessage: /Invalid Ed25519 release public key/i,
      },
      {
        name: "empty key file at GOAT2_RELEASE_PUBLIC_KEY_PATH",
        env: {
          GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
          GOAT2_RELEASE_PUBLIC_KEY_PATH: emptyKeyFile,
        },
        fixture: makeSignedFixture(payload, { signWith: privateKey }),
        expectedMessage: /empty/i,
      },
      {
        name: "missing signature in manifest",
        env: {
          GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
          GOAT2_RELEASE_PUBLIC_KEY: pubPem,
        },
        fixture: makeSignedFixture(payload, { signWith: null }),
        expectedMessage: /missing a required cryptographic signature/i,
      },
      {
        name: "signature signed by wrong Ed25519 key",
        env: {
          GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
          GOAT2_RELEASE_PUBLIC_KEY: pubPem,
        },
        fixture: makeSignedFixture(payload, { signWith: wrongPair.privateKey }),
        expectedMessage: /signature verification failed/i,
      },
      {
        name: "tampered payload with attacker-updated sha256 and original signature",
        env: {
          GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
          GOAT2_RELEASE_PUBLIC_KEY: pubPem,
        },
        fixture: makeSignedFixture(Buffer.from("tampered-release-binary-bytes"), {
          signatureOverride: sign(null, payload, privateKey).toString("base64"),
        }),
        expectedMessage: /signature verification failed/i,
      },
    ];

    for (const [index, testCase] of cases.entries()) {
      const caseDir = join(dir, `case-${index}`);
      const userDataDir = join(caseDir, "userData");
      const execPath = join(caseDir, "goat2-desktop");
      await mkdir(caseDir, { recursive: true });
      await writeFile(execPath, "binary-1.0.0");

      const ipcMain = new FakeIpcMain();
      let openedCount = 0;
      let quitCount = 0;

      const backend = createDesktopUpdaterBackend({
        appVersion: "1.0.0",
        isPackaged: false,
        isDevChannel: false,
        userDataDir,
        execPath,
        platform: "darwin",
        arch: "arm64",
        env: testCase.env,
        fetch: testCase.fixture.fetch,
        runningWork: makeIdleWork(),
        ipcMain,
        isTrustedInvoke: (event) => event === trustedEvent,
        getBroadcastTargets: () => [],
        askInstall: async () => "now",
        openVerifiedArtifact: async () => {
          openedCount += 1;
          return "";
        },
        quitApp: () => {
          quitCount += 1;
        },
        autoDownload: false,
      });
      backend.configure();
      try {
        const check = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent)) as {
          checked: boolean;
          state: DesktopUpdateState;
        };
        assert.equal(check.checked, true, testCase.name);
        assert.equal(check.state.status, "available", testCase.name);

        const dl = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent)) as {
          accepted: boolean;
          completed: boolean;
          state: DesktopUpdateState;
        };
        assert.equal(dl.completed, false, testCase.name);
        assert.notEqual(dl.state.status, "downloaded", testCase.name);
        assert.equal(dl.state.errorContext, "download", testCase.name);
        assert.match(dl.state.message ?? "", testCase.expectedMessage, testCase.name);

        const cacheEntries = await readdir(join(userDataDir, "updates", "cache"));
        assert.deepEqual(cacheEntries, [], `${testCase.name}: cache must stay clean`);

        const install = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent)) as {
          accepted: boolean;
          completed: boolean;
        };
        assert.equal(install.accepted, false, testCase.name);
        assert.equal(openedCount, 0, testCase.name);
        assert.equal(quitCount, 0, testCase.name);
      } finally {
        backend.dispose();
      }
    }
  });

  it("aborts install on bundlePath swap, unsupported artifact extension, or installer launch error", async () => {
    const dir = await makeTempDir();
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();

    // 1. Running bundle swapped before install
    {
      const caseDir = join(dir, "bundle-swap");
      const userDataDir = join(caseDir, "userData");
      const execPath = join(caseDir, "goat2-desktop");
      await mkdir(caseDir, { recursive: true });
      await writeFile(execPath, "original-binary");

      const payload = Buffer.from("signed-appimage");
      const fixture = makeSignedFixture(payload, {
        version: "1.2.0",
        fileName: "goat2-1.2.0.AppImage",
        signWith: privateKey,
      });

      const ipcMain = new FakeIpcMain();
      let opened = 0;
      let quits = 0;
      const backend = createDesktopUpdaterBackend({
        appVersion: "1.0.0",
        isPackaged: false,
        isDevChannel: false,
        userDataDir,
        execPath,
        platform: "linux",
        arch: "x64",
        env: {
          GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
          GOAT2_RELEASE_PUBLIC_KEY: pubPem,
        },
        fetch: fixture.fetch,
        runningWork: makeIdleWork(),
        ipcMain,
        isTrustedInvoke: (event) => event === trustedEvent,
        getBroadcastTargets: () => [],
        askInstall: async () => "now",
        openVerifiedArtifact: async () => {
          opened += 1;
          return "";
        },
        quitApp: () => {
          quits += 1;
        },
        autoDownload: false,
      });
      backend.configure();
      try {
        await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);
        await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent);
        await writeFile(execPath, "swapped-binary");

        const res = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent)) as {
          completed: boolean;
          state: DesktopUpdateState;
        };
        assert.equal(res.completed, false);
        assert.equal(res.state.errorContext, "install");
        assert.match(res.state.message ?? "", /bundle or artifact swap/i);
        assert.equal(opened, 0);
        assert.equal(quits, 0);
      } finally {
        backend.dispose();
      }
    }

    // 2. Unsupported artifact extensions refused even with a valid Ed25519 signature; a darwin .zip is an in-place
    //    update now, and outside an .app bundle it refuses before opening or quitting anything.
    for (const [label, fileName, payload, expected] of [
      ["bad-ext-sh", "goat2-1.2.0.sh", Buffer.from("#!/bin/sh\necho nope\n"), /unsupported desktop update artifact type/i],
      ["zip-outside-app", "goat2-1.2.0.zip", Buffer.from("PK\x03\x04dummy-zip"), /cannot replace itself/i],
    ] as const) {
      const caseDir = join(dir, label);
      const userDataDir = join(caseDir, "userData");
      const execPath = join(caseDir, "goat2-desktop");
      await mkdir(caseDir, { recursive: true });
      await writeFile(execPath, "original-binary");

      const fixture = makeSignedFixture(payload, {
        version: "1.2.0",
        fileName,
        signWith: privateKey,
      });

      const ipcMain = new FakeIpcMain();
      let opened = 0;
      let quits = 0;
      const backend = createDesktopUpdaterBackend({
        appVersion: "1.0.0",
        isPackaged: false,
        isDevChannel: false,
        userDataDir,
        execPath,
        platform: "darwin",
        arch: "arm64",
        env: {
          GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
          GOAT2_RELEASE_PUBLIC_KEY: pubPem,
        },
        fetch: fixture.fetch,
        runningWork: makeIdleWork(),
        ipcMain,
        isTrustedInvoke: (event) => event === trustedEvent,
        getBroadcastTargets: () => [],
        askInstall: async () => "now",
        openVerifiedArtifact: async () => {
          opened += 1;
          return "";
        },
        quitApp: () => {
          quits += 1;
        },
        autoDownload: false,
      });
      backend.configure();
      try {
        await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);
        await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent);

        const res = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent)) as {
          completed: boolean;
          state: DesktopUpdateState;
        };
        assert.equal(res.completed, false);
        assert.equal(res.state.errorContext, "install");
        assert.match(res.state.message ?? "", expected);
        assert.equal(opened, 0);
        assert.equal(quits, 0);
        assert.equal(backend.isQuittingForUpdate(), false);
      } finally {
        backend.dispose();
      }
    }

    // 3. openVerifiedArtifact error resets isQuittingForUpdate and skips quitApp
    {
      const caseDir = join(dir, "open-error");
      const userDataDir = join(caseDir, "userData");
      const execPath = join(caseDir, "goat2-desktop");
      await mkdir(caseDir, { recursive: true });
      await writeFile(execPath, "original-binary");

      const payload = Buffer.from("signed-pkg");
      const fixture = makeSignedFixture(payload, {
        version: "1.2.0",
        fileName: "goat2-1.2.0.pkg",
        signWith: privateKey,
      });

      const ipcMain = new FakeIpcMain();
      let quits = 0;
      const backend = createDesktopUpdaterBackend({
        appVersion: "1.0.0",
        isPackaged: false,
        isDevChannel: false,
        userDataDir,
        execPath,
        platform: "darwin",
        arch: "arm64",
        env: {
          GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
          GOAT2_RELEASE_PUBLIC_KEY: pubPem,
        },
        fetch: fixture.fetch,
        runningWork: makeIdleWork(),
        ipcMain,
        isTrustedInvoke: (event) => event === trustedEvent,
        getBroadcastTargets: () => [],
        askInstall: async () => "now",
        openVerifiedArtifact: async () => "LaunchServices refused",
        quitApp: () => {
          quits += 1;
        },
        autoDownload: false,
      });
      backend.configure();
      try {
        await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);
        await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent);

        const res = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent)) as {
          completed: boolean;
          state: DesktopUpdateState;
        };
        assert.equal(res.completed, false);
        assert.equal(res.state.errorContext, "install");
        assert.match(res.state.message ?? "", /LaunchServices refused/);
        assert.equal(backend.isQuittingForUpdate(), false);
        assert.equal(quits, 0);
      } finally {
        backend.dispose();
      }
    }
  });

  it("ignores GOAT2_UPDATE_FEED_URL overrides in packaged builds", async () => {
    const dir = await makeTempDir();
    const userDataDir = join(dir, "userData");
    const execPath = join(dir, "goat2-desktop");
    await writeFile(execPath, "binary-1.0.0");

    const ipcMain = new FakeIpcMain();
    let fetchCalls = 0;
    const backend = createDesktopUpdaterBackend({
      appVersion: "1.0.0",
      isPackaged: true,
      isDevChannel: false,
      userDataDir,
      execPath,
      platform: "linux",
      arch: "x64",
      env: {
        GOAT2_UPDATE_FEED_URL: "https://attacker.example.com/feed",
      },
      fetch: async () => {
        fetchCalls += 1;
        return new Response("{}", { status: 200 });
      },
      runningWork: makeIdleWork(),
      ipcMain,
      isTrustedInvoke: (event) => event === trustedEvent,
      getBroadcastTargets: () => [],
      askInstall: async () => "now",
      openVerifiedArtifact: async () => "",
      quitApp: () => undefined,
      autoDownload: false,
    });
    backend.configure();
    try {
      const check = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent)) as {
        checked: boolean;
        state: DesktopUpdateState;
      };
      assert.equal(check.checked, true);
      assert.equal(check.state.status, "error");
      assert.match(check.state.message ?? "", /not configured/i);
      assert.equal(fetchCalls, 0);
    } finally {
      backend.dispose();
    }
  });

  it("GOAT 2 (Nightly) without a feed stays on nightly and never checks or downloads", async () => {
    const dir = await makeTempDir();
    const ipcMain = new FakeIpcMain();
    let fetchCalls = 0;
    const logs: string[] = [];
    const backend = createDesktopUpdaterBackend({
      appVersion: "0.0.2100",
      isPackaged: true,
      isDevChannel: false,
      bundleId: "si.goat.goat2.nightly",
      userDataDir: join(dir, "userData"),
      execPath: join(dir, "GOAT 2 (Nightly).app", "Contents", "MacOS", "GOAT 2 (Nightly)"),
      resourcesPath: join(dir, "missing-resources"),
      platform: "darwin",
      arch: "arm64",
      env: { GOAT2_UPDATE_FEED_URL: "https://attacker.example.com/feed" },
      fetch: async () => {
        fetchCalls += 1;
        return new Response("{}", { status: 200 });
      },
      runningWork: makeIdleWork(),
      ipcMain,
      isTrustedInvoke: (event) => event === trustedEvent,
      getBroadcastTargets: () => [],
      askInstall: async () => "now",
      openVerifiedArtifact: async () => "",
      quitApp: () => undefined,
      log: (line) => logs.push(line),
    });
    try {
      assert.equal(backend.buildDefaultChannel, "nightly");
      assert.equal(backend.environment.channel, "nightly");
      assert.equal(backend.hasUpdateFeed, false);
      backend.configure();
      assert.ok(logs.some((line) => line.includes("automatic checks are off")));
      const check = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent)) as { checked: boolean };
      assert.equal(check.checked, false);
      await assert.rejects(
        () => ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, "latest"),
        /Nightly build/,
      );
      assert.equal(fetchCalls, 0);
    } finally {
      backend.dispose();
    }
  });

  it("packaged Dev has no feed while Nightly and Stable wire goat2-releases feeds and channel locks", async () => {
    const dir = await makeTempDir();
    const expectedFeed = "https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds";
    assert.equal(GOAT2_DESKTOP_UPDATE_FEED_BASE_URL, expectedFeed);
    const makePackaged = (channel: "dev" | "nightly" | "stable", appVersion: string) => {
      const identity = desktopChannelIdentity(channel);
      const ipcMain = new FakeIpcMain();
      const requestedUrls: string[] = [];
      const backend = createDesktopUpdaterBackend({
        appVersion, isPackaged: true, isDevChannel: channel === "dev",
        bundleId: identity.bundleId, packagedFeedBaseUrl: identity.updateFeedBaseUrl,
        userDataDir: join(dir, `${channel}-userData`),
        execPath: join(dir, `${identity.displayName}.app`, "Contents", "MacOS", identity.displayName),
        resourcesPath: join(dir, `${channel}-resources`), platform: "darwin", arch: "arm64", env: {}, autoDownload: false,
        fetch: async (input) => {
          requestedUrls.push(String(input));
          return new Response(JSON.stringify({ version: appVersion, url: "https://github.com/goat-si/goat2-releases/releases/download/v1/goat2.dmg" }), { status: 200, headers: { "content-type": "application/json" } });
        },
        runningWork: makeIdleWork(), ipcMain, isTrustedInvoke: (e) => e === trustedEvent,
        getBroadcastTargets: () => [], askInstall: async () => "now", openVerifiedArtifact: async () => "", quitApp: () => undefined,
      });
      return { identity, ipcMain, requestedUrls, backend };
    };

    const dev = makePackaged("dev", "0.0.2100");
    try {
      assert.deepEqual([dev.identity.updateFeedBaseUrl, dev.backend.buildDefaultChannel, dev.backend.hasUpdateFeed], [null, "dev", false]);
    } finally { dev.backend.dispose(); }

    const nightly = makePackaged("nightly", "0.1.0-nightly.20261203.1");
    nightly.backend.configure();
    try {
      assert.deepEqual([nightly.identity.updateFeedBaseUrl, nightly.backend.buildDefaultChannel, nightly.backend.environment.channel, nightly.backend.hasUpdateFeed], [expectedFeed, "nightly", "nightly", true]);
      assert.equal(((await nightly.ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent)) as { checked: boolean }).checked, true);
      assert.deepEqual(nightly.requestedUrls, [`${expectedFeed}/nightly.json`]);
      await assert.rejects(() => nightly.ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, "latest"), /Nightly build/);
      await assert.rejects(() => nightly.ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, "dev"), /Nightly build/);
    } finally { nightly.backend.dispose(); }

    const stable = makePackaged("stable", "1.0.0");
    stable.backend.configure();
    try {
      assert.deepEqual([stable.identity.updateFeedBaseUrl, stable.backend.buildDefaultChannel, stable.backend.environment.channel, stable.backend.hasUpdateFeed], [expectedFeed, "latest", "latest", true]);
      const check = (await stable.ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent)) as { checked: boolean; state: DesktopUpdateState };
      assert.deepEqual([check.checked, check.state.channel], [true, "latest"]);
      const switched = (await stable.ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, "nightly")) as DesktopUpdateState;
      assert.equal(switched.channel, "nightly");
      assert.deepEqual(stable.requestedUrls, [`${expectedFeed}/latest.json`, `${expectedFeed}/nightly.json`]);
      await assert.rejects(() => stable.ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, "dev"), /dev update channel/i);
    } finally { stable.backend.dispose(); }
  });
});
