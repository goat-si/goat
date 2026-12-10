import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { spawn } from "node:child_process";
import { closeSync, mkdirSync, openSync, writeFileSync } from "node:fs";
import { lstat, mkdir, mkdtemp, readFile, realpath, rm, symlink, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import {
  assertLinuxElfArch,
  computeTreeManifestSha256,
  disposePreparedUpdate,
  handoffPreparedUpdate,
  helperEnvironment,
  prepareInPlaceUpdate,
  SWAP_HELPER_SCRIPT,
  UpdateDiskSpaceError,
  verifyPreparedHandleIntact,
  type InPlaceUpdateRequest,
} from "./applyVerifiedUpdate.ts";
import { detectUpdateEnvironment } from "./detectUpdateEnvironment.ts";
import {
  acquireSwapLock,
  cleanStalePosixSingletonLockSync,
  guardBootDuringActiveSwapSync,
  releaseSwapLock,
  SWAP_LOCK_FILENAME,
  type SwapLockRecord,
} from "./swapBootGuard.ts";

function writeSwapLockSyncForTest(updatesDir: string, record: SwapLockRecord): string {
  mkdirSync(updatesDir, { recursive: true, mode: 0o700 });
  const lockPath = join(updatesDir, SWAP_LOCK_FILENAME);
  const fd = openSync(lockPath, "w", 0o600);
  try {
    writeFileSync(fd, JSON.stringify(record) + "\n", "utf8");
  } finally {
    closeSync(fd);
  }
  return lockPath;
}
import { verifyDetachedSignatureFile } from "./updateIntegrity.ts";
import { PREPARED_CLAIM_FILENAME, STALE_STAGING_MS, sweepSwapSiblings } from "./updateLeftovers.ts";
import { WINDOWS_DEFAULT_INSTALLER_TIMEOUT_SECONDS, WINDOWS_INSTALL_HELPER_SCRIPT } from "./windowsUpdateInstaller.ts";
import { collectWindowsUninstallInventory } from "../../../../scripts/release/windows-nsis-script.ts";
import { makeFakeInPlaceDeps } from "../test-fixtures/fakeInPlaceUpdateDeps.ts";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  while (cleanups.length > 0) await cleanups.pop()?.();
});

async function tempDir(prefix: string): Promise<string> {
  const dir = await realpath(await mkdtemp(join(tmpdir(), prefix)));
  cleanups.push(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

async function makeMacUpdateFixture(artifact = "GOAT-2-nightly-1.2.0-darwin-arm64.dmg") {
  const root = await tempDir("goat2-u1-");
  const appsDir = join(root, "Applications");
  const target = join(appsDir, "GOAT 2 (Nightly).app");
  await mkdir(join(target, "Contents", "MacOS"), { recursive: true });
  await writeFile(join(target, "Contents", "Info.plist"), "<plist/>");
  await writeFile(join(target, "Contents", "MacOS", "GOAT 2"), "old-binary");
  const updatesDir = join(root, "userData", "updates");
  await mkdir(join(updatesDir, "cache"), { recursive: true });
  const downloadedFile = join(updatesDir, "cache", artifact);
  await writeFile(downloadedFile, "verified-artifact");
  const request: InPlaceUpdateRequest = {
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
  return { root, appsDir, target, updatesDir, downloadedFile, request };
}

describe("Slice U1 — Pre-staging, swap.lock, TOCTOU & Cross-OS", () => {
  it("M2: verifyMacApp invokes codesign --verify --deep --strict exactly once", async () => {
    const f = await makeMacUpdateFixture();
    const deps = makeFakeInPlaceDeps();
    const phases: string[] = [];
    const prepared = await prepareInPlaceUpdate({ ...f.request, onStagingPhase: (p) => phases.push(p) }, deps);
    assert.equal(prepared.kind, "prepared");
    cleanups.push(() => disposePreparedUpdate(prepared.handle));

    const verifyCalls = deps.calls.filter((c) => c.file === "codesign" && c.args[0] === "--verify");
    assert.equal(verifyCalls.length, 1, "expected exactly ONE codesign --verify call");
    assert.ok(verifyCalls[0]?.args.includes("--deep"));
    assert.ok(verifyCalls[0]?.args.includes("--strict"));
    assert.ok(verifyCalls[0]?.args.some((arg) => arg.startsWith("-R=")));
    assert.ok(phases.includes("mounting"));
    assert.ok(phases.includes("extracting"));
    assert.ok(phases.includes("verifying_signature"));
    assert.ok(phases.includes("preplacing"));
    assert.ok(prepared.handle.expectedCdHash);
  });

  it("M8: pre-extract statfs aborts with UpdateDiskSpaceError before hdiutil or ditto runs", async () => {
    const f = await makeMacUpdateFixture();
    const deps = makeFakeInPlaceDeps();
    await assert.rejects(
      prepareInPlaceUpdate(f.request, { ...deps, freeBytes: async () => 50 * 1024 * 1024 }),
      (err: unknown) => err instanceof UpdateDiskSpaceError && err.code === "ENOSPC" && err.availableBytes === 50 * 1024 * 1024,
    );
    assert.equal(deps.calls.filter((c) => c.file === "hdiutil" || c.file === "ditto").length, 0);
  });

  it("M4/P1#1: mutating a nested file inside stagedPath invalidates handle and aborts handoff", async () => {
    const f = await makeMacUpdateFixture();
    const deps = makeFakeInPlaceDeps();
    const prepared = await prepareInPlaceUpdate(f.request, deps);
    assert.equal(prepared.kind, "prepared");
    assert.equal(await verifyPreparedHandleIntact(prepared.handle), true);

    // Mutate a nested resource file (NOT Info.plist or main executable!) to prove full tree integrity.
    await writeFile(join(prepared.handle.stagedPath, "Contents", "tampered.bin"), "evil");
    assert.equal(await verifyPreparedHandleIntact(prepared.handle), false);
    await assert.rejects(handoffPreparedUpdate(prepared.handle, f.request, deps), /swap/i);
    assert.equal(deps.spawns.length, 0);
  });

  it("M4/P1#1: SWAP_HELPER_SCRIPT aborts without exchange if NEWTMP nested file is tampered", async () => {
    if (process.platform === "win32") return;
    const root = await tempDir("goat2-u1-helper-");
    const target = join(root, "GOAT 2.app");
    const newTmp = join(root, ".GOAT 2.app.goat2-update-new-abc123");
    const backup = join(root, ".GOAT 2.app.goat2-update-old-abc123");
    const staging = join(root, "staging-1");
    const logPath = join(root, "install-helper.log");
    await mkdir(join(target, "Contents"), { recursive: true });
    await writeFile(join(target, "Contents", "version"), "old");
    await mkdir(join(newTmp, "Contents"), { recursive: true });
    await writeFile(join(newTmp, "Contents", "version"), "new");
    await mkdir(staging, { recursive: true });

    const goodManifest = await computeTreeManifestSha256(newTmp);
    const st = await lstat(newTmp);
    // Tamper nested file right before helper runs!
    await writeFile(join(newTmp, "Contents", "injected.js"), "tampered");

    const code = await new Promise<number | null>((resolve, reject) => {
      const child = spawn(
        "/bin/sh",
        [
          "-c", SWAP_HELPER_SCRIPT, "goat2-update-helper",
          "99999999", target, newTmp, newTmp, backup, staging, logPath,
          "exec", "/usr/bin/true", "1", "delete", "foreground", "",
          "", "", "", goodManifest, "", root, "", `${st.dev}:${st.ino}`,
        ],
        { stdio: "ignore", env: { PATH: "/usr/bin:/bin" } },
      );
      child.once("error", reject);
      child.once("exit", resolve);
    });
    assert.equal(code, 1);
    assert.equal(await readFile(join(target, "Contents", "version"), "utf8"), "old");
    assert.match(await readFile(logPath, "utf8"), /integrity check failed/i);
  });

  it("M5/P1#2: boot guard waits & exits fail-closed on active swap.lock without taking SingletonLock", async () => {
    const root = await tempDir("goat2-u1-boot-");
    const updatesDir = join(root, "updates");
    let fakeClock = 1_000_000;
    writeSwapLockSyncForTest(updatesDir, {
      generation: "gen-active-1",
      helperPid: 55555,
      oldPid: 44444,
      targetPath: "/Applications/GOAT 2.app",
      targetVersion: "2.1.0",
      createdAtMs: fakeClock,
      deadlineMs: fakeClock + 60_000,
    });

    const result = guardBootDuringActiveSwapSync(root, "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2", "2.0.0", {
      platform: "darwin",
      now: () => fakeClock,
      sleepSync: (ms) => { fakeClock += ms; },
      isPidAlive: () => true,
    });
    assert.equal(result.action, "exit");
    assert.equal(result.reason, "swap-wait-timeout-fail-closed");

    // Stale lock (helper dead) is compare-and-removed cleanly.
    const staleRes = guardBootDuringActiveSwapSync(root, "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2", "2.0.0", {
      platform: "darwin",
      now: () => fakeClock,
      isPidAlive: () => false,
    });
    assert.equal(staleRes.action, "proceed");
    assert.equal(staleRes.cleanedStaleSwapLock, true);
  });

  it("L8/M5: stale POSIX SingletonLock cleans dead/recycled PIDs but preserves live GOAT instances", async () => {
    if (process.platform === "win32") return;
    const root = await tempDir("goat2-u1-singleton-");
    await symlink("myhost-98765", join(root, "SingletonLock"));
    await writeFile(join(root, "SingletonCookie"), "cookie");

    // Live GOAT process: must NOT delete SingletonLock!
    const kept = cleanStalePosixSingletonLockSync(root, {
      platform: "darwin",
      getHostname: () => "myhost",
      isPidAlive: () => true,
      readProcessComm: () => "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
    });
    assert.equal(kept, false);
    assert.ok(await lstat(join(root, "SingletonLock")));

    // Recycled unrelated PID: cleans SingletonLock + SingletonCookie!
    const cleaned = cleanStalePosixSingletonLockSync(root, {
      platform: "darwin",
      getHostname: () => "myhost",
      isPidAlive: () => true,
      readProcessComm: () => "/usr/bin/vim",
    });
    assert.equal(cleaned, true);
    await assert.rejects(lstat(join(root, "SingletonLock")));
  });

  it("P1#2: acquireSwapLock enforces exclusive O_CREAT|O_EXCL and compare-and-remove by generation", async () => {
    const root = await tempDir("goat2-u1-lock-");
    const fakeClock = 500_000;
    await acquireSwapLock(
      root,
      { generation: "g1", helperPid: 999, oldPid: 888, targetPath: "/app", targetVersion: "2.0.0", createdAtMs: fakeClock, deadlineMs: fakeClock + 60_000 },
      { now: () => fakeClock, isPidAlive: () => true },
    );
    await assert.rejects(
      acquireSwapLock(
        root,
        { generation: "g2", helperPid: 1000, oldPid: 889, targetPath: "/app", targetVersion: "2.0.0", createdAtMs: fakeClock, deadlineMs: fakeClock + 60_000 },
        { now: () => fakeClock, isPidAlive: () => true },
      ),
      /already in progress/i,
    );
    assert.equal(await releaseSwapLock(root, "wrong-gen"), false);
    assert.equal(await releaseSwapLock(root, "g1"), true);
  });

  it("updateLeftovers: stale unclaimed dead staging dir does not block sweepSwapSiblings", async () => {
    const root = await tempDir("goat2-u1-leftovers-");
    const target = join(root, "GOAT 2.app");
    const sibling = join(root, ".GOAT 2.app.goat2-update-new-deadbeef");
    const updatesDir = join(root, "updates");
    const deadStage = join(updatesDir, "staging-dead01");
    await mkdir(target, { recursive: true });
    await mkdir(sibling, { recursive: true });
    await mkdir(deadStage, { recursive: true });

    const oldTime = new Date(Date.now() - STALE_STAGING_MS - 60_000);
    await utimes(sibling, oldTime, oldTime);
    await utimes(deadStage, oldTime, oldTime);

    const removed = await sweepSwapSiblings(target, updatesDir);
    assert.deepEqual(removed, [".GOAT 2.app.goat2-update-new-deadbeef"]);

    // Meanwhile a live prepared.json claim protects the sibling.
    const liveSibling = join(root, ".GOAT 2.app.goat2-update-new-cafebabe");
    await mkdir(liveSibling, { recursive: true });
    await utimes(liveSibling, oldTime, oldTime);
    await writeFile(join(deadStage, PREPARED_CLAIM_FILENAME), JSON.stringify({ ownerPid: process.pid }));
    const kept = await sweepSwapSiblings(target, updatesDir);
    assert.deepEqual(kept, []);
  });

  it("L7: detectUpdateEnvironment identifies Flatpak, Snap, Nix, and read-only /opt pre-download", () => {
    const flatpak = detectUpdateEnvironment({
      appVersion: "2.0.0", platform: "linux", isPackaged: true, execPath: "/app/bin/goat2-desktop",
      env: { FLATPAK_ID: "si.goat.goat2" }, probes: { existsSync: () => true },
    });
    assert.equal(flatpak.installationReason, "linux-flatpak");
    assert.equal(flatpak.autoDownloadBlocked, true);

    const snap = detectUpdateEnvironment({
      appVersion: "2.0.0", platform: "linux", isPackaged: true, execPath: "/snap/goat2/current/goat2-desktop",
      env: { SNAP: "/snap/goat2/current" }, probes: { existsSync: () => false },
    });
    assert.equal(snap.installationReason, "linux-snap");
    assert.equal(snap.autoDownloadBlocked, true);

    const nix = detectUpdateEnvironment({
      appVersion: "2.0.0", platform: "linux", isPackaged: true, execPath: "/nix/store/abc-goat2/bin/goat2-desktop",
      env: {}, probes: { existsSync: () => false },
    });
    assert.equal(nix.installationReason, "linux-nix");
    assert.equal(nix.autoDownloadBlocked, true);

    const roOpt = detectUpdateEnvironment({
      appVersion: "2.0.0", platform: "linux", isPackaged: true, execPath: "/opt/goat2/goat2-desktop",
      env: {},
      probes: {
        existsSync: () => false,
        accessSync: () => { throw Object.assign(new Error("EACCES"), { code: "EACCES" }); },
      },
    });
    assert.equal(roOpt.installationReason, "linux-read-only");
    assert.equal(roOpt.autoDownloadBlocked, true);
  });

  it("L5: helperEnvironment strips $APPDIR segments from LD_LIBRARY_PATH/PATH/XDG_DATA_DIRS and restores D-Bus", () => {
    const env = helperEnvironment(
      {
        APPDIR: "/tmp/.mount_GOAT2abc",
        APPIMAGE: "/home/user/GOAT2.AppImage",
        LD_LIBRARY_PATH: "/tmp/.mount_GOAT2abc/usr/lib:/usr/local/lib",
        PATH: "/tmp/.mount_GOAT2abc/usr/bin:/usr/bin:/bin",
        XDG_DATA_DIRS: "/tmp/.mount_GOAT2abc/usr/share:/usr/share",
        WAYLAND_DISPLAY: "wayland-0",
        DISPLAY: ":0",
        XDG_RUNTIME_DIR: "/run/user/1000",
        GOAT2_HOST_TOKEN: "secret-must-go",
      },
      { pathExists: (p) => p === "/run/user/1000/bus" },
    );
    assert.equal(env["APPDIR"], undefined);
    assert.equal(env["GOAT2_HOST_TOKEN"], undefined);
    assert.equal(env["LD_LIBRARY_PATH"], "/usr/local/lib");
    assert.equal(env["PATH"], "/usr/bin:/bin");
    assert.equal(env["XDG_DATA_DIRS"], "/usr/share");
    assert.equal(env["WAYLAND_DISPLAY"], "wayland-0");
    assert.equal(env["DISPLAY"], ":0");
    assert.equal(env["DBUS_SESSION_BUS_ADDRESS"], "unix:path=/run/user/1000/bus");
  });

  it("L1: assertLinuxElfArch rejects mismatched ELF e_machine and accepts matching arch", async () => {
    const root = await tempDir("goat2-u1-elf-");
    const elfX64 = join(root, "goat2-x64");
    const hdr = Buffer.alloc(20);
    hdr[0] = 0x7f; hdr[1] = 0x45; hdr[2] = 0x4c; hdr[3] = 0x46; hdr[5] = 1; // little-endian ELF
    hdr.writeUInt16LE(0x3e, 18); // EM_X86_64
    await writeFile(elfX64, hdr);
    await assert.doesNotReject(assertLinuxElfArch(elfX64, "x64"));
    await assert.rejects(assertLinuxElfArch(elfX64, "arm64"), /architecture/i);
  });

  it("W1/W7/W9: Windows pre-quit Authenticode mismatch aborts before quit, 240s timeout & MAX_PATH enforced", async () => {
    const root = await tempDir("goat2-u1-win-");
    const setupPath = join(root, "GOAT-2-1.2.0.exe");
    await writeFile(setupPath, "fake-setup");
    const deps = makeFakeInPlaceDeps({ windowsAuthenticodeResult: "invalid-setup NotSigned" });
    await assert.rejects(
      prepareInPlaceUpdate(
        {
          platform: "win32",
          downloadedFile: setupPath,
          updatesDir: root,
          processId: 1234,
          isPackaged: true,
          execPath: "C:\\Users\\Alice\\AppData\\Local\\Programs\\GOAT 2\\GOAT 2.exe",
          expectedBundleId: "si.goat.goat2",
          expectedVersion: "1.2.0",
          env: { LOCALAPPDATA: "C:\\Users\\Alice\\AppData\\Local", SystemRoot: "C:\\Windows" },
        },
        deps,
      ),
      /not validly signed/i,
    );
    assert.equal(deps.spawns.length, 0);

    // W7: 240s installer timeout + tree kill + FileShare.None probe present in PS1 helper.
    assert.equal(WINDOWS_DEFAULT_INSTALLER_TIMEOUT_SECONDS, 240);
    assert.match(WINDOWS_INSTALL_HELPER_SCRIPT, /\$InstallerTimeoutSeconds = 240/);
    assert.match(WINDOWS_INSTALL_HELPER_SCRIPT, /taskkill\.exe \/PID \$installer\.Id \/T \/F/);
    assert.match(WINDOWS_INSTALL_HELPER_SCRIPT, /Wait-FileShareProbe/);

    // W9: MAX_PATH CI ratchet rejects overly long relative paths (> 170 chars + 90 > 260).
    const longStage = join(root, "stage");
    const deepDir = join(longStage, "a".repeat(60), "b".repeat(60), "c".repeat(60));
    await mkdir(deepDir, { recursive: true });
    await writeFile(join(deepDir, "file.txt"), "x");
    await assert.rejects(collectWindowsUninstallInventory(longStage), /MAX_PATH budget/i);
  });

  it("Ed25519 streaming pre-hash (ed25519-sha512) verifies valid signature and rejects tampered bytes", async () => {
    const root = await tempDir("goat2-u1-sig-");
    const artifact = join(root, "bundle.dmg");
    const payload = Buffer.from("large-release-artifact-content");
    await writeFile(artifact, payload);
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const pubPem = publicKey.export({ type: "spki", format: "pem" }).toString();
    const digest = createHash("sha512").update(payload).digest();
    const prehash = Buffer.concat([Buffer.from("goat2-ed25519-sha512\0", "utf8"), digest]);
    const sig = sign(null, prehash, privateKey);

    assert.equal(await verifyDetachedSignatureFile(artifact, payload.length, sig, [pubPem], "ed25519-sha512", 4), true);
    await writeFile(artifact, Buffer.from("tampered-release-artifact-content"));
    assert.equal(await verifyDetachedSignatureFile(artifact, payload.length, sig, [pubPem], "ed25519-sha512", 4), false);
  });
});
