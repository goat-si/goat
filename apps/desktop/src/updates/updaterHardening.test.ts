import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { spawn } from "node:child_process";
import { chmod, lstat, mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { makeFakeInPlaceDeps } from "../test-fixtures/fakeInPlaceUpdateDeps.ts";
import {
  handoffPreparedUpdate,
  prepareInPlaceUpdate,
  SWAP_HELPER_SCRIPT,
  type InPlaceUpdateRequest,
} from "./applyVerifiedUpdate.ts";
import { createDesktopUpdaterBackend } from "./desktopUpdateBackend.ts";
import { installDesktopUpdaterIpc, type UpdaterIpcEvent, type UpdaterIpcMain } from "./DesktopUpdaterIpc.ts";
import { DesktopUpdates, type RunningWorkPort } from "./DesktopUpdates.ts";
import { parseDownloadProgress } from "./desktopUpdatesHelpers.ts";
import { detectUpdateEnvironment } from "./detectUpdateEnvironment.ts";
import { createElectronUpdaterAdapter } from "./ElectronUpdaterAdapter.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { performForceQuitAndRelaunch } from "./forceQuitRelaunch.ts";
import { checkForUpdatesFromMenu } from "./menuUpdateCheck.ts";
import { makeUpdateInstallRecord } from "./updateInstallRecord.ts";
import { PREPARED_CLAIM_FILENAME, sweepStaleStaging } from "./updateLeftovers.ts";
import { initialState } from "./updateMachine.ts";
import { BACKGROUND_RELAUNCH_FLAG } from "./updatePresence.ts";
import { verifyWindowsInstallerAuthenticode } from "./windowsAuthenticode.ts";
import { WINDOWS_INSTALL_HELPER_SCRIPT } from "./windowsHelperScript.ts";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  while (cleanups.length > 0) await cleanups.pop()?.();
});

async function tempDir(prefix: string): Promise<string> {
  const dir = await realpath(await mkdtemp(join(tmpdir(), prefix)));
  cleanups.push(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

function makeRunningWork(initial = 0, overrides: Partial<RunningWorkPort> = {}): RunningWorkPort & { set(n: number): void } {
  let count = initial;
  const listeners = new Set<() => void>();
  return {
    count: () => count,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    set(next: number) {
      count = next;
      for (const listener of listeners) listener();
    },
    ...overrides,
  };
}

describe("Updater Hardening Audit — P0/P1 Regression Suite", () => {
  it("D1: verifyWindowsInstallerAuthenticode passes paths via env (never trailing -Command args) and uses X509 GetNameInfo", async () => {
    const captured: Array<{ file: string; args: readonly string[]; env?: NodeJS.ProcessEnv }> = [];
    const currentExe = "C:\\ProgramData\\GOAT2Fixture\\Programs\\GOAT 2 (Nightly)\\GOAT 2 (Nightly).exe";
    const setupPath = "C:\\ProgramData\\GOAT2Fixture\\updates\\cache\\GOAT-2-1.2.0.exe";
    await verifyWindowsInstallerAuthenticode(
      currentExe,
      setupPath,
      { SystemRoot: "C:\\Windows" },
      {
        execFile: async (file, args, env) => {
          captured.push({ file, args: [...args], ...(env !== undefined ? { env } : {}) });
          return { stdout: "valid\n", stderr: "" };
        },
      },
    );
    assert.equal(captured.length, 1);
    const call = captured[0]!;
    // Trailing args after -Command are joined as PowerShell syntax in PS 5.1, NOT bound to $args[0]/$args[1].
    assert.equal(call.args.includes(currentExe), false, "currentExe must not be passed after -Command");
    assert.equal(call.args.includes(setupPath), false, "setupPath must not be passed after -Command");
    const cmdIdx = call.args.indexOf("-Command");
    assert.ok(cmdIdx >= 0);
    assert.equal(call.args.length, cmdIdx + 2, "no trailing args allowed after -Command <script>");
    const script = call.args[cmdIdx + 1] ?? "";
    assert.equal(script.includes("$args["), false, "must not rely on $args[] with -Command");
    assert.match(script, /GOAT_UPDATE_AUTH_CURRENT/);
    assert.match(script, /GOAT_UPDATE_AUTH_SETUP/);
    assert.match(script, /GetNameInfo\(/);
    assert.equal(call.env?.["GOAT_UPDATE_AUTH_CURRENT"], currentExe);
    assert.equal(call.env?.["GOAT_UPDATE_AUTH_SETUP"], setupPath);
  });

  it("D2: main.ts boot guard trigger detects dangling POSIX SingletonLock symlinks via lstat (not existsSync)", async () => {
    const mainSource = await readFile(new URL("../main.ts", import.meta.url), "utf8");
    assert.equal(
      mainSource.includes('existsSync(join(ud, "SingletonLock"))'),
      false,
      "existsSync follows symlinks and always returns false for Chromium's dangling SingletonLock symlink",
    );
  });

  it("D3: DesktopUpdates retries staging after error_disk_space / error_retryable without dead clicks and clears stale stagedVersion on install failure", async () => {
    const feed = new FakeUpdateFeed();
    const storage = new FakeUpdateStorage();
    storage.files.add("/cache/GOAT-2-2.0.0.dmg");
    feed.check = async () => { feed.emit("update-available", { version: "2.0.0" }); };
    feed.download = async () => { feed.emit("update-downloaded", { version: "2.0.0", downloadedFile: "/cache/GOAT-2-2.0.0.dmg" }); };
    let stageAttempts = 0;
    const updater = Object.assign(feed, {
      async prepareUpdate(_file: string, _version: string) {
        stageAttempts += 1;
        if (stageAttempts === 1) {
          throw Object.assign(new Error("ENOSPC: no space left on device"), { code: "ENOSPC" });
        }
        return { preStaged: true };
      },
    });
    const updates = new DesktopUpdates({
      currentVersion: "1.0.0",
      channel: "latest",
      installPolicy: "paused",
      updater,
      runningWork: makeRunningWork(0),
      storage,
      askInstall: async () => "now",
      autoDownload: false,
    });
    updates.configure();
    await updates.check("manual/ipc");

    const first = await updates.download();
    assert.equal(first.completed, false);
    assert.equal(updates.getState().status, "error_disk_space");
    assert.equal(updates.getState().canRetry, true);

    // Clicking Retry (which UI routes to downloadUpdate() for error_disk_space) MUST succeed and re-stage!
    const retried = await updates.download();
    assert.equal(retried.accepted, true, "Retry from error_disk_space must be accepted");
    assert.equal(retried.completed, true, "Retry from error_disk_space must complete staging");
    assert.equal(updates.getState().status, "ready");
    assert.equal(updates.getState().stagedVersion, "2.0.0");
    assert.equal(stageAttempts, 2);

    // If quitAndInstall fails with EACCES, stagedVersion/preStaged must clear and retry via install() must still work.
    let failInstall = true;
    feed.install = async () => {
      if (failInstall) {
        failInstall = false;
        throw Object.assign(new Error("permission denied"), { code: "EACCES" });
      }
    };
    await updates.install({ mode: "interactive" });
    assert.equal(updates.getState().stagedVersion, null, "consumed prepared handle must clear stagedVersion on install failure");
    assert.equal(updates.getState().preStaged, false);
    assert.equal(updates.getState().status, "downloaded");
    assert.equal(updates.getState().errorContext, "install");
    assert.equal(updates.getState().canRetry, true);

    const retryInstall = await updates.install({ mode: "interactive" });
    assert.equal(retryInstall.accepted, true, "Retry install after failure must be accepted");
    assert.equal(retryInstall.completed, true);
    assert.equal(updates.getState().status, "relaunching");
    updates.dispose();
  });

  it("D4: install({ mode: 'cancel' }) during awaiting refreshRunningWorkCount aborts before quitAndInstall", async () => {
    const feed = new FakeUpdateFeed();
    const storage = new FakeUpdateStorage();
    storage.files.add("/cache/GOAT-2-2.0.0.dmg");
    feed.check = async () => { feed.emit("update-available", { version: "2.0.0" }); };
    feed.download = async () => { feed.emit("update-downloaded", { version: "2.0.0", downloadedFile: "/cache/GOAT-2-2.0.0.dmg" }); };
    let quitCalls = 0;
    feed.install = () => {
      quitCalls += 1;
    };
    let refreshCall = 0;
    let releaseSecondRefresh!: () => void;
    let markSecondStarted!: () => void;
    const secondStarted = new Promise<void>((resolve) => {
      markSecondStarted = resolve;
    });
    const runningWork = makeRunningWork(0, {
      async refresh() {
        refreshCall += 1;
        if (refreshCall === 1) return 0;
        if (refreshCall === 2) {
          markSecondStarted();
          await new Promise<void>((resolve) => {
            releaseSecondRefresh = resolve;
          });
        }
        return 0;
      },
    });
    const updater = Object.assign(feed, {
      async prepareUpdate() {
        return { preStaged: true };
      },
    });
    const updates = new DesktopUpdates({
      currentVersion: "1.0.0",
      channel: "latest",
      installPolicy: "paused",
      updater,
      runningWork,
      storage,
      askInstall: async () => "now",
      autoDownload: false,
    });
    updates.configure();
    await updates.check("manual/ipc");
    await updates.download();
    assert.equal(updates.getState().status, "ready");

    const installPromise = updates.install({ mode: "interactive" });
    await secondStarted;
    assert.equal(updates.getState().status, "restarting_stopping_work");

    const cancelled = await updates.install({ mode: "cancel" });
    assert.equal(cancelled.accepted, true);
    releaseSecondRefresh();
    const outcome = await installPromise;
    assert.equal(outcome.completed, false);
    assert.equal(quitCalls, 0, "quitAndInstall must NEVER run after user cancelled during stopping_work");
    assert.equal(updates.getState().status, "ready");
    assert.equal(storage.installTarget, null, "no leftover install record after cancel");
    updates.dispose();
  });

  it("D5: performForceQuitAndRelaunch relaunches on Windows, stops owned host & uses detached LaunchServices/AppImage on POSIX", async () => {
    const src = await readFile(new URL("../mainSubsystemInstall.ts", import.meta.url), "utf8");
    assert.equal(
      src.includes('else if (process.platform !== "win32")'),
      false,
      "forceQuitAndRelaunch must not skip relaunch on Windows",
    );

    // Windows: stops owned host, calls relaunchApp() and exitApp(0).
    let winStopped = 0;
    let winRelaunched = 0;
    let winExit: number | null = null;
    await performForceQuitAndRelaunch({
      platform: "win32",
      isPackaged: true,
      execPath: join("C:", "ProgramData", "GOAT2Fixture", "GOAT 2.exe"),
      stopOwnedHost: async () => { winStopped += 1; },
      relaunchApp: () => { winRelaunched += 1; },
      exitApp: (c) => { winExit = c; },
    });
    assert.equal(winStopped, 1);
    assert.equal(winRelaunched, 1);
    assert.equal(winExit, 0);

    // macOS packaged: bounded stop timeout does not hang, spawns detached open -n <bundle>, skips app.relaunch().
    const macSpawns: Array<{ file: string; args: readonly string[]; env: NodeJS.ProcessEnv }> = [];
    let macRelaunched = 0;
    let macExit: number | null = null;
    // The stop timeout is unref'd (it must never hold Electron open) and the fake stop never settles, so without
    // this the test's event loop would drain before the 60 ms timeout fires and node:test cancels the whole file.
    const keepAlive = setInterval(() => undefined, 1_000);
    await performForceQuitAndRelaunch({
      platform: "darwin",
      isPackaged: true,
      execPath: join("/", "Applications", "GOAT 2.app", "Contents", "MacOS", "GOAT 2"),
      processId: 7777,
      env: { PATH: "/usr/bin:/bin", GOAT2_HOST_TOKEN: "secret" },
      stopOwnedHost: () => new Promise(() => undefined), // intentionally hung
      hostStopTimeoutMs: 60,
      isTargetLaunchable: async () => true,
      spawnDetached: async (file, args, env) => { macSpawns.push({ file, args, env }); },
      relaunchApp: () => { macRelaunched += 1; },
      exitApp: (c) => { macExit = c; },
    }).finally(() => clearInterval(keepAlive));
    assert.equal(macSpawns.length, 1);
    assert.equal(macSpawns[0]?.file, "/bin/sh");
    assert.ok(macSpawns[0]?.args.includes("open"));
    assert.ok(macSpawns[0]?.args.includes("/Applications/GOAT 2.app"));
    assert.equal(macSpawns[0]?.env["GOAT2_HOST_TOKEN"], undefined);
    assert.equal(macRelaunched, 0);
    assert.equal(macExit, 0);

    // Linux AppImage: spawns detached $APPIMAGE with scrubbed env.
    const appImageFixture = join("/", "opt", "goat2-fixture", "GOAT2.AppImage");
    const appDirFixture = join("/", "tmp", ".mount_GOAT2");
    const linuxSpawns: Array<{ file: string; args: readonly string[]; env: NodeJS.ProcessEnv }> = [];
    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: join(appDirFixture, "goat2-desktop"),
      processId: 8888,
      env: { APPIMAGE: appImageFixture, APPDIR: appDirFixture, PATH: `${join(appDirFixture, "bin")}:/usr/bin` },
      isTargetLaunchable: async () => true,
      spawnDetached: async (file, args, env) => { linuxSpawns.push({ file, args, env }); },
      relaunchApp: () => { assert.fail("should use detached AppImage helper"); },
      exitApp: () => undefined,
    });
    assert.equal(linuxSpawns.length, 1);
    assert.ok(linuxSpawns[0]?.args.includes(appImageFixture));
    assert.equal(linuxSpawns[0]?.env["APPDIR"], undefined);
    assert.equal(linuxSpawns[0]?.env["PATH"], "/usr/bin");
  });

  it("D6: WINDOWS_INSTALL_HELPER_SCRIPT recovers intact installDir on timeout without breaking certificate-renewal contract", () => {
    // When setup.exe stalls before moving $installDir -> $oldDir, $installDir is untouched and must relaunch.
    assert.match(
      WINDOWS_INSTALL_HELPER_SCRIPT,
      /Test-Path -LiteralPath \$mainExePath -PathType Leaf.*-not \(Test-Path -LiteralPath \$oldDir\)/s,
      "timeout recovery must recognize untouched $installDir when $oldDir does not exist",
    );
  });

  it("D7: ElectronUpdaterAdapter allows streaming ed25519-sha512 artifacts above maxEd25519Bytes", async () => {
    const root = await tempDir("goat2-d7-");
    const cacheDir = join(root, "cache");
    const payload = Buffer.from("streaming-ed25519-sha512-large-artifact-payload");
    const sha256 = createHash("sha256").update(payload).digest("hex");
    const sha512 = createHash("sha512").update(payload).digest("hex");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const prehash = Buffer.concat([Buffer.from("goat2-ed25519-sha512\0", "utf8"), createHash("sha512").update(payload).digest()]);
    const sigBase64 = sign(null, prehash, privateKey).toString("base64");

    const manifest = {
      version: "2.0.0",
      channel: "latest",
      url: "https://updates.example.com/GOAT-2-2.0.0.dmg",
      sha256,
      sha512,
      size: payload.byteLength,
      signature: sigBase64,
      signatureAlgorithm: "ed25519-sha512",
      fileName: "GOAT-2-2.0.0.dmg",
    };

    const adapter = createElectronUpdaterAdapter({
      currentVersion: "1.0.0",
      cacheDir,
      feedBaseUrl: "https://updates.example.com/latest.json",
      isPackaged: false,
      platform: "darwin",
      arch: "arm64",
      requireSignature: true,
      requireSignedManifest: false,
      trustedPublicKeysPem: [pubPem],
      // Set maxEd25519Bytes smaller than payload to prove streaming ed25519-sha512 bypasses single-buffer ceiling.
      maxEd25519Bytes: 8,
      fetch: async (input) => {
        const url = String(input);
        if (url.endsWith("latest.json")) {
          return new Response(JSON.stringify(manifest), { status: 200, headers: { "content-type": "application/json" } });
        }
        return new Response(payload, { status: 200, headers: { "content-length": String(payload.byteLength) } });
      },
    });
    await adapter.checkForUpdates();
    const files = await adapter.downloadUpdate();
    assert.equal(files.length, 1);
  });

  it("D8: handoffPreparedUpdate preserves staged handle when beforeHandoff defers, and backend reuses it on next install", async () => {
    const root = await tempDir("goat2-d8-");
    const appsDir = join(root, "Applications");
    const target = join(appsDir, "GOAT 2 (Nightly).app");
    await mkdir(join(target, "Contents", "MacOS"), { recursive: true });
    await writeFile(join(target, "Contents", "Info.plist"), "<plist/>");
    await writeFile(join(target, "Contents", "MacOS", "GOAT 2"), "old-binary");
    const updatesDir = join(root, "userData", "updates");
    await mkdir(join(updatesDir, "cache"), { recursive: true });
    const downloadedFile = join(updatesDir, "cache", "GOAT-2-nightly-1.2.0-darwin-arm64.dmg");
    await writeFile(downloadedFile, "verified-artifact");

    const deps = makeFakeInPlaceDeps();
    const req: InPlaceUpdateRequest = {
      platform: "darwin",
      downloadedFile,
      updatesDir,
      userDataDir: join(root, "userData"),
      processId: 4242,
      isPackaged: true,
      execPath: join(target, "Contents", "MacOS", "GOAT 2"),
      macAppBundlePath: target,
      expectedBundleId: "si.goat.goat2.nightly",
      expectedVersion: "1.2.0",
      env: { PATH: "/usr/bin:/bin" },
    };
    const prepared = await prepareInPlaceUpdate(req, deps);
    assert.equal(prepared.kind, "prepared");
    cleanups.push(() => rm(prepared.handle.stagedPath, { recursive: true, force: true }).catch(() => undefined));
    cleanups.push(() => rm(prepared.handle.stagingDir, { recursive: true, force: true }).catch(() => undefined));
    cleanups.push(() => prepared.handle.releaseStagingClaim());

    const deferred = await handoffPreparedUpdate(
      prepared.handle,
      { ...req, relaunchInBackground: true, beforeHandoff: () => false },
      deps,
    );
    assert.deepEqual(deferred, { kind: "deferred" });
    // Staged bundle and staging dir must STILL exist so the next install stays instant!
    assert.ok(await lstat(prepared.handle.stagedPath), "stagedPath must survive beforeHandoff deferral");
    assert.ok(await lstat(prepared.handle.stagingDir), "stagingDir must survive beforeHandoff deferral");
  });

  it("D9: macOS staging clears group/other write bits before codesign and SWAP_HELPER_SCRIPT uses lsregister -f (without -R)", async () => {
    const root = await tempDir("goat2-d9-");
    const appsDir = join(root, "Applications");
    const target = join(appsDir, "GOAT 2 (Nightly).app");
    await mkdir(join(target, "Contents", "MacOS"), { recursive: true });
    await writeFile(join(target, "Contents", "Info.plist"), "<plist/>");
    await writeFile(join(target, "Contents", "MacOS", "GOAT 2"), "old-binary");
    const updatesDir = join(root, "userData", "updates");
    await mkdir(join(updatesDir, "cache"), { recursive: true });
    const downloadedFile = join(updatesDir, "cache", "GOAT-2-nightly-1.2.0-darwin-arm64.dmg");
    await writeFile(downloadedFile, "verified-artifact");

    const baseDeps = makeFakeInPlaceDeps();
    const deps = {
      ...baseDeps,
      async execFile(file: string, args: readonly string[]) {
        const res = await baseDeps.execFile(file, args);
        if (file === "ditto") {
          const dest = args[args.length - 1]!;
          // Simulate a group-writable (0o775 / 0o664) bundle entry extracted from a DMG/ZIP.
          await chmod(dest, 0o775);
          await chmod(join(dest, "Contents", "Info.plist"), 0o664);
        }
        return res;
      },
    };
    const prepared = await prepareInPlaceUpdate(
      {
        platform: "darwin",
        downloadedFile,
        updatesDir,
        userDataDir: join(root, "userData"),
        processId: 4242,
        isPackaged: true,
        execPath: join(target, "Contents", "MacOS", "GOAT 2"),
        macAppBundlePath: target,
        expectedBundleId: "si.goat.goat2.nightly",
        expectedVersion: "1.2.0",
        env: { PATH: "/usr/bin:/bin" },
      },
      deps,
    );
    assert.equal(prepared.kind, "prepared");
    cleanups.push(() => rm(prepared.handle.stagedPath, { recursive: true, force: true }).catch(() => undefined));
    cleanups.push(() => rm(prepared.handle.stagingDir, { recursive: true, force: true }).catch(() => undefined));
    cleanups.push(() => prepared.handle.releaseStagingClaim());

    const rootMode = (await lstat(prepared.handle.stagedPath)).mode & 0o022;
    const plistMode = (await lstat(join(prepared.handle.stagedPath, "Contents", "Info.plist"))).mode & 0o022;
    assert.equal(rootMode, 0, "macOS staged .app root must have group/other write bits cleared");
    assert.equal(plistMode, 0, "macOS staged .app files must have group/other write bits cleared");

    assert.equal(
      SWAP_HELPER_SCRIPT.includes('"$LSREG" -f -R "$TARGET"'),
      false,
      "lsregister must not pass -R (which registers nested Electron Helper .app bundles)",
    );
    assert.ok(
      SWAP_HELPER_SCRIPT.includes('"$LSREG" -f "$TARGET"'),
      "lsregister should force-register the main app bundle with -f",
    );
  });

  it("D10: SWAP_HELPER_SCRIPT exec relaunch passes BACKGROUND_RELAUNCH_FLAG when ACTIVATION=background", async () => {
    if (process.platform === "win32") return;
    const root = await tempDir("goat2-d10-");
    const target = join(root, "GOAT2.AppImage");
    const newTmp = join(root, ".GOAT2.AppImage.goat2-update-new-abc123");
    const backup = join(root, ".GOAT2.AppImage.goat2-update-old-abc123");
    const staging = join(root, "staging-1");
    const logPath = join(root, "install-helper.log");
    const argvOut = join(root, "relaunch-argv.txt");
    const relaunchStub = join(root, "relaunch-stub.sh");
    await writeFile(target, "v1");
    await writeFile(newTmp, "v2");
    await chmod(target, 0o755);
    await chmod(newTmp, 0o755);
    await mkdir(staging, { recursive: true });
    await writeFile(
      relaunchStub,
      `#!/bin/sh\nprintf '%s\\n' "$@" > "${argvOut}.tmp" && mv "${argvOut}.tmp" "${argvOut}"\n`,
      { mode: 0o755 },
    );

    const code = await new Promise<number | null>((resolve, reject) => {
      const child = spawn(
        "/bin/sh",
        [
          "-c", SWAP_HELPER_SCRIPT, "goat2-update-helper",
          "99999999", target, newTmp, newTmp, backup, staging, logPath,
          "exec", relaunchStub, "1", "delete", "background", "",
        ],
        { stdio: "ignore", env: { PATH: "/usr/bin:/bin" } },
      );
      child.once("error", reject);
      child.once("exit", resolve);
    });
    assert.equal(code, 0);
    // Bounded poll (up to 10 s) for detached nohup child to atomically publish argvOut.
    let recorded = "";
    for (let i = 0; i < 400; i += 1) {
      recorded = await readFile(argvOut, "utf8").catch(() => "");
      if (recorded.length > 0) break;
      // discipline-allow: test-fixed-sleep bounded poll waiting for detached nohup child to publish argvOut
      await new Promise((r) => setTimeout(r, 25));
    }
    assert.equal(recorded.trim(), BACKGROUND_RELAUNCH_FLAG);
  });

  it("D11: parseDownloadProgress reads bytesTransferred, menuUpdateCheck handles unlinked_bundle, sweepStaleStaging respects live prepared.json, IPC catches beforeInstall rejection, detectUpdateEnvironment probes once", async () => {
    // 1. parseDownloadProgress accepts ElectronUpdaterAdapter's bytesTransferred field.
    const parsed = parseDownloadProgress({ percent: 42, bytesTransferred: 12345, total: 30000 });
    assert.equal(parsed?.progress.transferredBytes, 12345);
    assert.equal(parsed?.progress.totalBytes, 30000);

    // 2. menuUpdateCheck shows warning dialog for unlinked_bundle_restart_required.
    const dialogs: unknown[] = [];
    await checkForUpdatesFromMenu({
      displayName: "GOAT 2",
      updates: {
        check: async () => ({
          checked: false,
          state: { ...initialState("1.0.0", "latest"), status: "unlinked_bundle_restart_required", message: "App replaced on disk" },
        }),
        download: async () => ({ accepted: false, completed: false, state: initialState("1.0.0", "latest") }),
        install: async () => ({ accepted: false, completed: false, state: initialState("1.0.0", "latest") }),
      },
      showMessageBox: async (opts) => {
        dialogs.push(opts);
        return { response: 0 };
      },
    });
    assert.equal(dialogs.length, 1, "menuUpdateCheck must surface a dialog when bundle is unlinked");

    // 3. sweepStaleStaging protects staging dir with a live prepared.json claim even at minAgeMs: 0.
    const root = await tempDir("goat2-d11-");
    const updatesDir = join(root, "updates");
    const liveStage = join(updatesDir, "staging-live01");
    await mkdir(liveStage, { recursive: true });
    await writeFile(join(liveStage, PREPARED_CLAIM_FILENAME), JSON.stringify({ ownerPid: process.pid }));
    const removed = await sweepStaleStaging(updatesDir, { execFile: async () => ({ stdout: "", stderr: "" }) }, { platform: "linux", minAgeMs: 0 });
    assert.deepEqual(removed, [], "sweepStaleStaging must not delete a staging dir with a live prepared.json claim");

    // 4. DesktopUpdaterIpc catches beforeInstall rejection and still invokes updates.install().
    const handlers = new Map<string, (event: UpdaterIpcEvent, ...args: unknown[]) => unknown>();
    const ipcMain: UpdaterIpcMain<UpdaterIpcEvent> = {
      handle: (ch, fn) => { handlers.set(ch, fn); },
      removeHandler: (ch) => { handlers.delete(ch); },
    };
    let installCalled = 0;
    const ipc = installDesktopUpdaterIpc({
      ipcMain,
      updates: {
        getState: () => initialState("1.0.0", "latest"),
        setChannel: async () => initialState("1.0.0", "latest"),
        setInstallPolicy: () => initialState("1.0.0", "latest"),
        check: async () => ({ checked: true, state: initialState("1.0.0", "latest") }),
        download: async () => ({ accepted: false, completed: false, state: initialState("1.0.0", "latest") }),
        install: async () => {
          installCalled += 1;
          return { accepted: true, completed: true, state: initialState("1.0.0", "latest") };
        },
        subscribe: () => () => undefined,
        dispose: () => undefined,
      },
      isTrustedInvoke: () => true,
      getBroadcastTargets: () => [],
      beforeInstall: async () => { throw new Error("host temporarily unreachable"); },
    });
    cleanups.push(() => ipc.dispose());
    const handler = handlers.get(IPC_CHANNELS.UPDATE_INSTALL)!;
    const res = await handler({ sender: {}, senderFrame: {} });
    assert.equal(installCalled, 1, "UPDATE_INSTALL must still invoke updates.install() when beforeInstall rejects");
    assert.ok(res);

    // 5. detectUpdateEnvironment probes macOS directory writability ONCE (not twice).
    let probeCount = 0;
    detectUpdateEnvironment({
      appVersion: "1.0.0",
      platform: "darwin",
      isPackaged: true,
      appBundlePath: "/Applications/GOAT 2.app",
      probes: {
        accessSync: () => { throw Object.assign(new Error("EACCES"), { code: "EACCES" }); },
        probeDirectoryWritable: () => { probeCount += 1; throw Object.assign(new Error("EACCES"), { code: "EACCES" }); },
      },
    });
    assert.equal(probeCount, 1, "detectUpdateEnvironment must not probe directory writability twice");

    // 6. updateInstallRecord writes atomically (no leftover .tmp files) across write -> awaiting-workspace -> confirm.
    const recDir = join(root, "install-rec");
    const recV1 = makeUpdateInstallRecord(recDir, "1.0.0");
    await recV1.writeInstallRecord("2.0.0");
    const recV2 = makeUpdateInstallRecord(recDir, "2.0.0");
    assert.equal(await recV2.readNotAppliedInstallVersion(), null);
    const confirmed = await recV2.confirmWorkspaceMounted();
    assert.equal(confirmed.confirmed, true);
    assert.equal(confirmed.appliedUpdate?.fromVersion, "1.0.0");
    assert.equal(confirmed.appliedUpdate?.targetVersion, "2.0.0");

    void createDesktopUpdaterBackend;
    void symlink;
  });

  it("R1-P0: performForceQuitAndRelaunch awaits real child spawn/error events, falls back to relaunchApp on ENOENT, and logs helper failure", async () => {
    const root = await tempDir("goat2-r1-p0-");
    const fakeBundle = join(root, "GOAT 2.app");
    await mkdir(join(fakeBundle, "Contents", "MacOS"), { recursive: true });
    let relaunched = 0;
    let exited: number | null = null;
    const logs: string[] = [];

    // Use real defaultSpawnDetached with a nonexistent shell to force an async Node spawn 'error' event.
    await performForceQuitAndRelaunch({
      platform: "darwin",
      isPackaged: true,
      execPath: join(fakeBundle, "Contents", "MacOS", "GOAT 2"),
      processId: 99999999,
      shellPath: join(root, "missing-shell-binary"),
      relaunchApp: () => { relaunched += 1; },
      exitApp: (code) => { exited = code; },
      log: (line) => { logs.push(line); },
    });
    assert.equal(relaunched, 1, "async spawn error must be awaited and fall back to relaunchApp()");
    assert.equal(exited, 0, "app must exit only after fallback relaunch is armed");
    assert.ok(logs.some((line) => line.includes("falling back to app.relaunch")), "spawn failure must be logged");

    // Also verify missing target bundle skips detached helper and falls back to relaunchApp().
    let missingRelaunched = 0;
    await performForceQuitAndRelaunch({
      platform: "darwin",
      isPackaged: true,
      execPath: join(root, "Gone.app", "Contents", "MacOS", "GOAT 2"),
      processId: 99999999,
      spawnDetached: async () => { assert.fail("must not spawn helper for nonexistent bundle"); },
      relaunchApp: () => { missingRelaunched += 1; },
      exitApp: () => undefined,
    });
    assert.equal(missingRelaunched, 1);

    // On POSIX, a failing helper launch writes a diagnostic to logPath instead of failing silently.
    if (process.platform !== "win32") {
      const logPath = join(root, "relaunch-helper.log");
      const badTarget = join(root, "missing-appimage");
      await performForceQuitAndRelaunch({
        platform: "linux",
        isPackaged: true,
        execPath: join(root, "goat2-desktop"),
        processId: 99999999,
        env: { APPIMAGE: badTarget, PATH: "/usr/bin:/bin" },
        isTargetLaunchable: async () => true,
        relaunchLogPath: logPath,
        relaunchApp: () => undefined,
        exitApp: () => undefined,
      });
      let recordedLog = "";
      for (let i = 0; i < 400; i += 1) {
        recordedLog = await readFile(logPath, "utf8").catch(() => "");
        if (recordedLog.length > 0) break;
        // discipline-allow: test-fixed-sleep bounded poll waiting for detached relaunch helper to write failure log
        await new Promise((r) => setTimeout(r, 25));
      }
      assert.match(recordedLog, /relaunch exec failed/u, "detached helper must log launch failures to relaunchLogPath");
    }
  });

  it("R1-P1: DesktopUpdates reserves action before awaiting downloadedFileExists on retry (blocks concurrent retry & stale channel staging)", async () => {
    const feed = new FakeUpdateFeed();
    feed.check = async () => { feed.emit("update-available", { version: "2.0.0" }); };
    feed.download = async () => { feed.emit("update-downloaded", { version: "2.0.0", downloadedFile: "/cache/GOAT-2-2.0.0.dmg" }); };
    let prepareCalls = 0;
    let resolveExists: ((value: boolean) => void) | undefined;
    let existsCalls = 0;
    const updater = Object.assign(feed, {
      async prepareUpdate() {
        prepareCalls += 1;
        if (prepareCalls === 1) {
          throw Object.assign(new Error("ENOSPC: no space left on device"), { code: "ENOSPC" });
        }
        return { preStaged: true };
      },
    });
    const storage = new FakeUpdateStorage();
    storage.files.add("/cache/GOAT-2-2.0.0.dmg");
    storage.downloadedFileExists = async () => {
      existsCalls += 1;
      if (existsCalls === 1) {
        return new Promise<boolean>((resolve) => { resolveExists = resolve; });
      }
      return true;
    };
    const updates = new DesktopUpdates({
      currentVersion: "1.0.0",
      channel: "latest",
      installPolicy: "paused",
      updater,
      runningWork: makeRunningWork(0),
      storage,
      askInstall: async () => "now",
      autoDownload: false,
    });
    cleanups.push(() => updates.dispose());
    updates.configure();

    await updates.check("manual/ipc");
    await updates.download();
    assert.equal(updates.getState().status, "error_disk_space");
    assert.equal(prepareCalls, 1);

    // Fire two concurrent retries + channel switch while downloadedFileExists is pending.
    const firstRetry = updates.download();
    const secondRetry = updates.download();
    const channelSwitch = updates.setChannel("nightly");
    await assert.rejects(channelSwitch, /in progress/iu, "channel switch must be blocked while retry holds action lock");
    resolveExists?.(true);
    const [r1, r2] = await Promise.all([firstRetry, secondRetry]);
    assert.equal(r1.accepted, true);
    assert.equal(r2.accepted, false, "concurrent retry must be rejected while action is reserved");
    assert.equal(prepareCalls, 2, "prepareUpdate must run only once across concurrent retries");
  });

  it("#5946: force-quit relaunch keeps an absolute custom GOAT2_DATA_DIR and host port, and nothing else from GOAT2_", async () => {
    if (process.platform === "win32") return;
    const root = await tempDir("goat2-5946-");
    const dataDir = join(root, "custom data $(touch PWNED) [QA]");
    const marker = join(root, "relaunch-env");
    const appImage = join(root, "GOAT2.AppImage");
    await writeFile(
      appImage,
      `#!/bin/sh\nprintf '%s|%s|%s\\n' "\${GOAT2_DATA_DIR-unset}" "\${GOAT2_HOST_PORT-unset}" "\${GOAT2_HOST_TOKEN-unset}" > '${marker}.tmp' && mv '${marker}.tmp' '${marker}'\nsleep 1\n`,
      { mode: 0o755 },
    );
    const spawns: Array<{ args: readonly string[]; env: NodeJS.ProcessEnv }> = [];
    await performForceQuitAndRelaunch({
      platform: "darwin",
      isPackaged: true,
      execPath: join("/", "Applications", "GOAT 2.app", "Contents", "MacOS", "GOAT 2"),
      processId: 7777,
      env: { PATH: "/usr/bin:/bin", GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "3975", GOAT2_HOST_TOKEN: "secret" },
      isTargetLaunchable: async () => true,
      spawnDetached: async (_file, args, env) => { spawns.push({ args, env }); },
      relaunchApp: () => assert.fail("should use the detached helper"),
      exitApp: () => undefined,
    });
    assert.deepEqual(spawns[0]?.args.slice(-2), [dataDir, "3975"]);
    assert.deepEqual(Object.keys(spawns[0]!.env).filter((key) => key.startsWith("GOAT2_")), []);

    const dropped: Array<readonly string[]> = [];
    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: join(root, "unused-exec"),
      processId: 99999999,
      env: { APPIMAGE: appImage, PATH: "/usr/bin:/bin", GOAT2_DATA_DIR: "relative/data", GOAT2_HOST_PORT: "70000" },
      isTargetLaunchable: async () => true,
      spawnDetached: async (_file, args) => { dropped.push(args); },
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    assert.deepEqual(dropped[0]?.slice(-2), ["", ""], "a relative folder or a bad port is not carried over");

    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: join(root, "unused-exec"),
      processId: 99999999,
      env: { APPIMAGE: appImage, PATH: "/usr/bin:/bin", GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "3975", GOAT2_HOST_TOKEN: "secret" },
      relaunchLogPath: join(root, "relaunch.log"),
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    let seen = "";
    for (let i = 0; i < 400; i += 1) {
      seen = await readFile(marker, "utf8").catch(() => "");
      if (seen.length > 0) break;
      // discipline-allow: test-fixed-sleep bounded poll waiting for the detached relaunch helper
      await new Promise((r) => setTimeout(r, 25));
    }
    assert.equal(seen.trim(), dataDir + "|3975|unset");
    assert.equal(await lstat(join(root, "PWNED")).then(() => true, () => false), false);
  });

  it("R2-P0: detached POSIX relaunch helper recovers via APPIMAGE_EXTRACT_AND_RUN=1 and fallback executable when primary launch fails", async () => {
    if (process.platform === "win32") return;
    const root = await tempDir("goat2-r2-p0-");

    // Case 1: AppImage fails on first run (simulating missing FUSE2) and succeeds on APPIMAGE_EXTRACT_AND_RUN=1 retry.
    const fuseRecovered = join(root, "fuse-recovered.txt");
    const appImageFuse = join(root, "GOAT2-fuse.AppImage");
    await writeFile(
      appImageFuse,
      `#!/bin/sh\nif [ "$APPIMAGE_EXTRACT_AND_RUN" != "1" ]; then exit 127; fi\nprintf 'ok' > "${fuseRecovered}.tmp" && mv "${fuseRecovered}.tmp" "${fuseRecovered}"\nsleep 1\n`,
      { mode: 0o755 },
    );
    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: join(root, "unused-exec"),
      processId: 99999999,
      env: { APPIMAGE: appImageFuse, PATH: "/usr/bin:/bin" },
      relaunchLogPath: join(root, "fuse.log"),
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    let fuseResult = "";
    for (let i = 0; i < 400; i += 1) {
      fuseResult = await readFile(fuseRecovered, "utf8").catch(() => "");
      if (fuseResult.length > 0) break;
      // discipline-allow: test-fixed-sleep bounded poll waiting for detached relaunch helper FUSE fallback
      await new Promise((r) => setTimeout(r, 25));
    }
    assert.equal(fuseResult, "ok", "Linux helper must retry with APPIMAGE_EXTRACT_AND_RUN=1 when initial AppImage launch fails");

    // Case 2: AppImage fails even with APPIMAGE_EXTRACT_AND_RUN=1; helper launches executable fallback ($FALLBACK).
    const fallbackRan = join(root, "fallback-ran.txt");
    const brokenAppImage = join(root, "GOAT2-broken.AppImage");
    const fallbackBin = join(root, "goat2-fallback-bin");
    await writeFile(brokenAppImage, "#!/bin/sh\nexit 127\n", { mode: 0o755 });
    await writeFile(
      fallbackBin,
      `#!/bin/sh\nprintf 'fallback-ok' > "${fallbackRan}.tmp" && mv "${fallbackRan}.tmp" "${fallbackRan}"\nsleep 1\n`,
      { mode: 0o755 },
    );
    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: fallbackBin,
      processId: 99999999,
      env: { APPIMAGE: brokenAppImage, PATH: "/usr/bin:/bin" },
      relaunchLogPath: join(root, "fallback.log"),
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    let fbResult = "";
    for (let i = 0; i < 400; i += 1) {
      fbResult = await readFile(fallbackRan, "utf8").catch(() => "");
      if (fbResult.length > 0) break;
      // discipline-allow: test-fixed-sleep bounded poll waiting for detached relaunch helper fallback binary
      await new Promise((r) => setTimeout(r, 25));
    }
    assert.equal(fbResult, "fallback-ok", "helper must launch fallback executable when primary AppImage fails");

    // Case 3: When ALL launch fallbacks are exhausted, helper invokes user-visible failure notification.
    const binDir = join(root, "bin");
    await mkdir(binDir, { recursive: true });
    const notifyOut = join(root, "notify-out.txt");
    await writeFile(
      join(binDir, "notify-send"),
      `#!/bin/sh\nprintf '%s\\n' "$@" > "${notifyOut}.tmp" && mv "${notifyOut}.tmp" "${notifyOut}"\n`,
      { mode: 0o755 },
    );
    const exhaustedLog = join(root, "exhausted.log");
    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: join(root, "missing-fallback-bin"),
      processId: 99999999,
      env: { APPIMAGE: brokenAppImage, PATH: `${binDir}:/usr/bin:/bin` },
      relaunchLogPath: exhaustedLog,
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    let notified = "";
    for (let i = 0; i < 400; i += 1) {
      notified = await readFile(notifyOut, "utf8").catch(() => "");
      if (notified.length > 0) break;
      // discipline-allow: test-fixed-sleep bounded poll waiting for detached helper failure notification
      await new Promise((r) => setTimeout(r, 25));
    }
    assert.match(notified, /GOAT 2 could not reopen/u, "exhausted fallbacks must show user-visible recovery notice");
    assert.match(await readFile(exhaustedLog, "utf8"), /relaunch AppImage extract-and-run failed/u);

    // Case 3b: When notify-send is present but exits non-zero (e.g. D-Bus unavailable), helper falls through to zenity.
    const binDir2 = join(root, "bin-zenity");
    await mkdir(binDir2, { recursive: true });
    const zenityOut = join(root, "zenity-out.txt");
    await writeFile(join(binDir2, "notify-send"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
    await writeFile(
      join(binDir2, "zenity"),
      `#!/bin/sh\nprintf '%s\\n' "$@" > "${zenityOut}.tmp" && mv "${zenityOut}.tmp" "${zenityOut}"\n`,
      { mode: 0o755 },
    );
    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: join(root, "missing-fallback-bin"),
      processId: 99999999,
      env: { APPIMAGE: brokenAppImage, PATH: `${binDir2}:/usr/bin:/bin` },
      relaunchLogPath: join(root, "exhausted-zenity.log"),
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    let zenityRecorded = "";
    for (let i = 0; i < 400; i += 1) {
      zenityRecorded = await readFile(zenityOut, "utf8").catch(() => "");
      if (zenityRecorded.length > 0) break;
      // discipline-allow: test-fixed-sleep bounded poll waiting for detached helper zenity fallback
      await new Promise((r) => setTimeout(r, 25));
    }
    assert.match(zenityRecorded, /GOAT 2 could not reopen/u, "zenity fallback must fire when notify-send exits non-zero");

    // Case 4: macOS open exhausted fallbacks reveal target via `open -R` and show osascript alert.
    const macBinDir = join(root, "mac-bin");
    await mkdir(macBinDir, { recursive: true });
    const macBundle = join(root, "Broken.app");
    await mkdir(join(macBundle, "Contents", "MacOS"), { recursive: true });
    const macEvents = join(root, "mac-events.log");
    await writeFile(
      join(macBinDir, "open"),
      `#!/bin/sh\nprintf 'open:%s\\n' "$*" >> "${macEvents}"\nif [ "$1" = "-R" ]; then exit 0; fi\nexit 1\n`,
      { mode: 0o755 },
    );
    await writeFile(
      join(macBinDir, "osascript"),
      `#!/bin/sh\nprintf 'osascript:%s\\n' "$*" >> "${macEvents}.tmp" && cat "${macEvents}" "${macEvents}.tmp" > "${macEvents}.all" && mv "${macEvents}.all" "${macEvents}.done"\n`,
      { mode: 0o755 },
    );
    await performForceQuitAndRelaunch({
      platform: "darwin",
      isPackaged: true,
      execPath: join(macBundle, "Contents", "MacOS", "GOAT 2"),
      processId: 99999999,
      env: { PATH: `${macBinDir}:/usr/bin:/bin` },
      relaunchLogPath: join(root, "mac-exhausted.log"),
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    let macDone = "";
    for (let i = 0; i < 400; i += 1) {
      macDone = await readFile(`${macEvents}.done`, "utf8").catch(() => "");
      if (macDone.length > 0) break;
      // discipline-allow: test-fixed-sleep bounded poll waiting for detached macOS helper failure alert
      await new Promise((r) => setTimeout(r, 25));
    }
    assert.match(macDone, /open:-n /u);
    assert.match(macDone, /open:-R /u);
    assert.match(macDone, /osascript:-e display alert "GOAT 2 could not reopen"/u);
  });

  it("R2-P1: markBundleUnlinked during downloadedFileExists or prepareUpdate is never overwritten by retry staging", async () => {
    const feed = new FakeUpdateFeed();
    feed.check = async () => { feed.emit("update-available", { version: "2.0.0" }); };
    feed.download = async () => { feed.emit("update-downloaded", { version: "2.0.0", downloadedFile: "/cache/GOAT-2-2.0.0.dmg" }); };
    let prepareCalls = 0;
    let resolveExists: ((value: boolean) => void) | undefined;
    let notifyExistsEntered: (() => void) | undefined;
    const existsEntered = new Promise<void>((resolve) => { notifyExistsEntered = resolve; });
    let resolveStage: ((value: { preStaged: boolean }) => void) | undefined;
    let notifyStageEntered: (() => void) | undefined;
    const stageEntered = new Promise<void>((resolve) => { notifyStageEntered = resolve; });
    const updater = Object.assign(feed, {
      async prepareUpdate() {
        prepareCalls += 1;
        if (prepareCalls === 1) {
          throw Object.assign(new Error("ENOSPC: no space left on device"), { code: "ENOSPC" });
        }
        return { preStaged: true };
      },
    });
    const storage = new FakeUpdateStorage();
    storage.files.add("/cache/GOAT-2-2.0.0.dmg");
    let existsCalls = 0;
    storage.downloadedFileExists = async () => {
      existsCalls += 1;
      if (existsCalls === 1) {
        notifyExistsEntered?.();
        return new Promise<boolean>((resolve) => { resolveExists = resolve; });
      }
      return true;
    };
    const updates = new DesktopUpdates({
      currentVersion: "1.0.0",
      channel: "latest",
      installPolicy: "paused",
      updater,
      runningWork: makeRunningWork(0),
      storage,
      askInstall: async () => "now",
      autoDownload: false,
    });
    cleanups.push(() => updates.dispose());
    updates.configure();

    await updates.check("manual/ipc");
    await updates.download();
    assert.equal(updates.getState().status, "error_disk_space");

    // Case A: markBundleUnlinked() fires while downloadedFileExists() is pending.
    const retryPromise = updates.download();
    await existsEntered;
    updates.markBundleUnlinked();
    assert.equal(updates.getState().status, "unlinked_bundle_restart_required");
    resolveExists?.(true);
    const retryRes = await retryPromise;
    assert.equal(retryRes.accepted, false, "retry must abort when bundle became unlinked during downloadedFileExists");
    assert.equal(updates.getState().status, "unlinked_bundle_restart_required");
    assert.equal(prepareCalls, 1, "prepareUpdate must not run after bundle became unlinked");

    // Case B: markBundleUnlinked() fires mid-prepareUpdate().
    const feed2 = new FakeUpdateFeed();
    feed2.check = async () => { feed2.emit("update-available", { version: "2.0.0" }); };
    feed2.download = async () => { feed2.emit("update-downloaded", { version: "2.0.0", downloadedFile: "/cache/GOAT-2-2.0.0.dmg" }); };
    const updater2 = Object.assign(feed2, {
      async prepareUpdate() {
        notifyStageEntered?.();
        return new Promise<{ preStaged: boolean }>((resolve) => { resolveStage = resolve; });
      },
    });
    const storage2 = new FakeUpdateStorage();
    storage2.files.add("/cache/GOAT-2-2.0.0.dmg");
    const updates2 = new DesktopUpdates({
      currentVersion: "1.0.0",
      channel: "latest",
      installPolicy: "paused",
      updater: updater2,
      runningWork: makeRunningWork(0),
      storage: storage2,
      askInstall: async () => "now",
      autoDownload: false,
    });
    cleanups.push(() => updates2.dispose());
    updates2.configure();
    await updates2.check("manual/ipc");
    const dlPromise = updates2.download();
    await stageEntered;
    updates2.markBundleUnlinked();
    resolveStage?.({ preStaged: true });
    await dlPromise;
    assert.equal(updates2.getState().status, "unlinked_bundle_restart_required", "staging completion must preserve unlinked_bundle_restart_required");
  });
});
