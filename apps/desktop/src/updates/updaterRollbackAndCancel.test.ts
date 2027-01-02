import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import { chmod, lstat, mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { createDesktopUpdaterBackend } from "./desktopUpdateBackend.ts";
import { createFileUpdateStorage } from "./FileUpdateStorage.ts";
import { confirmUpdateBoot, shouldDeferBlockedUpdate } from "./updaterRollbackAndCancel.ts";
import { verifyInstallOnQuit } from "./updateInstallRecord.ts";
import { readSwapLock } from "./swapBootGuard.ts";
import { SWAP_HELPER_SCRIPT } from "./swapHelperScript.ts";
import { WINDOWS_INSTALL_HELPER_SCRIPT } from "./windowsHelperScript.ts";
import { makeFakeInPlaceDeps } from "../test-fixtures/fakeInPlaceUpdateDeps.ts";
import { FakeIpcMain, makeIdleWork, makeSignedFixture } from "../test-fixtures/updaterBackendTestkit.ts";

const trustedEvent = { sender: {}, senderFrame: { url: "http://127.0.0.1/" } };

const cleanups: Array<() => Promise<void>> = [];

afterEach(async () => {
  while (cleanups.length > 0) {
    const fn = cleanups.pop();
    if (fn) await fn();
  }
});

async function makeTempDir(prefix: string): Promise<string> {
  const dir = await realpath(await mkdtemp(join(tmpdir(), prefix)));
  cleanups.push(() => rm(dir, { recursive: true, force: true }).catch(() => undefined));
  return dir;
}

async function pathExists(p: string): Promise<boolean> {
  return lstat(p).then(() => true, () => false);
}

describe("P0 #5: Desktop updater atomic rollback & cancelHandOff swap.lock race", () => {
  it("POSIX helper preserves <target>.rollback until install record clears, and cleans up on healthy boot", async () => {
    if (process.platform === "win32") return;
    const root = await makeTempDir("goat2-rollback-ok-");
    const target = join(root, "GOAT 2.app");
    const newTmp = join(root, ".GOAT 2.app.goat2-update-new-aaa111");
    const backup = join(root, ".GOAT 2.app.goat2-update-old-aaa111");
    const staging = join(root, "staging-1");
    const userData = join(root, "userData");
    const updatesDir = join(userData, "updates");
    const logPath = join(updatesDir, "install-helper.log");
    const installRecord = join(updatesDir, "desktop-update-install.json");
    const lock = join(updatesDir, "swap.lock");
    const seenRollback = join(root, "seen-rollback.txt");
    const relaunchBin = join(root, "relaunch-ok.sh");

    await mkdir(join(target, "Contents", "MacOS"), { recursive: true });
    await writeFile(join(target, "Contents", "MacOS", "GOAT 2"), "v1-good");
    await mkdir(join(newTmp, "Contents", "MacOS"), { recursive: true, mode: 0o755 });
    await writeFile(join(newTmp, "Contents", "MacOS", "GOAT 2"), "v2-healthy");
    await mkdir(staging, { recursive: true });
    await mkdir(updatesDir, { recursive: true });
    await writeFile(
      installRecord,
      JSON.stringify({
        fromVersion: "1.0.0",
        targetVersion: "2.0.0",
        releaseNotes: [{ version: "2.0.0", items: ['fixes "targetVersion":"9.9.9" edge case'], totalItems: 1 }],
      }),
    );

    await writeFile(lock, JSON.stringify({ generation: "test-gen", helperPid: process.pid, oldPid: 42, targetPath: target,
      targetVersion: "2.0.0", createdAtMs: 1, deadlineMs: Number.MAX_SAFE_INTEGER }));
    // Simulate healthy relaunched app: verify <target>.rollback exists with v1-good, then clear installRecord.
    await writeFile(
      relaunchBin,
      `#!/bin/sh\ncp "${lock}" "${lock}.seen"\nif [ -f "${target}.rollback/Contents/MacOS/GOAT 2" ]; then\n  cat "${target}.rollback/Contents/MacOS/GOAT 2" > "${seenRollback}.tmp" && mv "${seenRollback}.tmp" "${seenRollback}"\nfi\nrm -f "${installRecord}"\n`,
      { mode: 0o755 },
    );

    const code = await new Promise<number | null>((resolve, reject) => {
      const child = spawn(
        "/bin/sh",
        [
          "-c", SWAP_HELPER_SCRIPT, "goat2-update-helper",
          "99999999", target, newTmp, newTmp, backup, staging, logPath,
          "exec", relaunchBin, "1", "delete", "foreground", "",
          "", lock, "test-gen", "", "", userData, "", "", "", relaunchBin,
        ],
        { stdio: "ignore", env: { PATH: "/usr/bin:/bin", GOAT2_UPDATE_BOOT_HEALTH_TIMEOUT_S: "5" } },
      );
      child.once("error", reject);
      child.once("exit", resolve);
    });

    const held = JSON.parse(await readFile(lock + ".seen", "utf8"));
    assert.equal(held.generation, "test-gen");
    assert.equal(typeof held.relaunchedAtMs, "number");
    assert.equal(await pathExists(lock), false);
    assert.equal(code, 0, "helper should exit 0 once healthy relaunch clears install record");
    assert.equal(await readFile(join(target, "Contents", "MacOS", "GOAT 2"), "utf8"), "v2-healthy");
    assert.equal((await readFile(seenRollback, "utf8")).trim(), "v1-good", "old app must be preserved at <target>.rollback during boot");
    assert.equal(await pathExists(`${target}.rollback`), false, "<target>.rollback must be cleaned up after healthy boot");
    assert.equal(await pathExists(join(updatesDir, "blocked-update-version.json")), false);
  });

  for (const markerFails of [false, true]) it(`rolls back a crashing POSIX app with a ${markerFails ? "failed" : "successful"} marker write`, async () => {
    if (process.platform === "win32") return;
    const root = await makeTempDir("goat2-rollback-crash-");
    const target = join(root, "GOAT 2.app");
    const newTmp = join(root, ".GOAT 2.app.goat2-update-new-bbb222");
    const backup = join(root, ".GOAT 2.app.goat2-update-old-bbb222");
    const staging = join(root, "staging-2");
    const userData = join(root, "userData");
    const updatesDir = join(userData, "updates");
    const logPath = join(updatesDir, "install-helper.log");
    const installRecord = join(updatesDir, "desktop-update-install.json");
    const restoredMarker = join(root, "restored-launched.txt");

    await mkdir(join(target, "Contents", "MacOS"), { recursive: true });
    // Old working app writes restoredMarker when relaunched.
    const oldExe = join(target, "Contents", "MacOS", "GOAT 2");
    await writeFile(
      oldExe,
      `#!/bin/sh\nprintf 'v1-restored' > "${restoredMarker}.tmp" && mv "${restoredMarker}.tmp" "${restoredMarker}"\n`,
      { mode: 0o755 },
    );
    await mkdir(join(newTmp, "Contents", "MacOS"), { recursive: true, mode: 0o755 });
    // New broken app immediately crashes with exit 1 without clearing installRecord.
    const newExe = join(newTmp, "Contents", "MacOS", "GOAT 2");
    await writeFile(newExe, "#!/bin/sh\nexit 1\n", { mode: 0o755 });
    await chmod(oldExe, 0o755);
    await chmod(newExe, 0o755);
    await mkdir(staging, { recursive: true });
    await mkdir(updatesDir, { recursive: true });
    await writeFile(
      installRecord,
      JSON.stringify({
        fromVersion: "1.0.0",
        targetVersion: "2.0.0",
        releaseNotes: [{ version: "2.0.0", items: ['fixes "targetVersion":"9.9.9" edge case'], totalItems: 1 }],
      }),
    );

    const markerPath = join(updatesDir, "blocked-update-version.json");
    if (markerFails) await mkdir(markerPath);
    const code = await new Promise<number | null>((resolve, reject) => {
      const child = spawn(
        "/bin/sh",
        [
          "-c", SWAP_HELPER_SCRIPT, "goat2-update-helper",
          "99999999", target, newTmp, newTmp, backup, staging, logPath,
          "exec", oldExe, "1", "delete", "foreground", "",
          "", "", "", "", "", userData, "", "", "", oldExe,
        ],
        { stdio: "ignore", env: { PATH: "/usr/bin:/bin", GOAT2_UPDATE_BOOT_HEALTH_TIMEOUT_S: "2" } },
      );
      child.once("error", reject);
      child.once("exit", resolve);
    });

    assert.notEqual(code, 0, "helper should exit non-zero after rolling back a crashing update");
    assert.ok((await readFile(oldExe, "utf8")).includes("v1-restored"), "target must be atomically rolled back to previous working app");
    assert.equal(await pathExists(`${target}.rollback`), false, "broken app must be removed after rollback exchange");
    if (markerFails) {
      await rm(markerPath, { recursive: true });
      const previous = createFileUpdateStorage(updatesDir, "1.0.0");
      assert.equal(await shouldDeferBlockedUpdate(updatesDir, "2.0.0", true), true);
      await assert.rejects(shouldDeferBlockedUpdate(updatesDir, "2.0.0", false));
      await assert.rejects(previous.writeInstallRecord("3.0.0"));
      await assert.rejects(previous.removeInstallRecord());
      assert.equal(JSON.parse(await readFile(installRecord, "utf8")).targetVersion, "2.0.0");
      await previous.readNotAppliedInstallVersion();
    }
    assert.equal(await pathExists(installRecord), false);
    assert.equal(JSON.parse(await readFile(markerPath, "utf8")).version, "2.0.0");
    // Bounded poll for restored old app relaunch marker.
    let marker = "";
    for (let i = 0; i < 200; i += 1) {
      marker = await readFile(restoredMarker, "utf8").catch(() => "");
      if (marker.length > 0) break;
      // discipline-allow: test-fixed-sleep bounded poll waiting for restored app relaunch marker
      await new Promise((r) => setTimeout(r, 25));
    }
    assert.equal(marker, "v1-restored", "previous working app must be relaunched after rollback");
  });

  it("blocks targetVersion and refuses overwrite when POSIX post-swap arm_boot_check and blocked-marker write both fail", async () => {
    if (process.platform === "win32") return;
    const scenarios = process.getuid?.() === 0 ? (["whitespace-and-dir"] as const) : (["whitespace-and-dir", "readonly-dir"] as const);
    for (const mode of scenarios) {
      const root = await makeTempDir(`goat2-arm-fail-${mode}-`);
      const target = join(root, "GOAT 2.app");
      const newTmp = join(root, ".GOAT 2.app.goat2-update-new-ccc333");
      const backup = join(root, ".GOAT 2.app.goat2-update-old-ccc333");
      const staging = join(root, "staging-arm-fail");
      const userData = join(root, "userData");
      const updatesDir = join(userData, "updates");
      const logPath = join(root, "install-helper.log");
      const installRecord = join(updatesDir, "desktop-update-install.json");
      const markerPath = join(updatesDir, "blocked-update-version.json");
      const oldExe = join(target, "Contents", "MacOS", "GOAT 2");

      await mkdir(join(target, "Contents", "MacOS"), { recursive: true });
      await writeFile(oldExe, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
      await mkdir(join(newTmp, "Contents", "MacOS"), { recursive: true, mode: 0o755 });
      await writeFile(join(newTmp, "Contents", "MacOS", "GOAT 2"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
      await mkdir(staging, { recursive: true });
      await mkdir(updatesDir, { recursive: true });
      if (mode === "whitespace-and-dir") {
        // Leading space makes arm_boot_check's ^{ check fail; directory blocks blocked-update-version.json write.
        await writeFile(installRecord, ' {"fromVersion":"1.0.0","targetVersion":"2.0.0"}', { mode: 0o600 });
        await mkdir(markerPath);
      } else {
        await createFileUpdateStorage(updatesDir, "1.0.0").writeInstallRecord("2.0.0");
        await chmod(updatesDir, 0o500);
      }
      try {
        const code = await new Promise<number | null>((resolve, reject) => {
          spawn(
            "/bin/sh",
            [
              "-c", SWAP_HELPER_SCRIPT, "goat2-update-helper",
              "99999999", target, newTmp, newTmp, backup, staging, logPath,
              "exec", oldExe, "1", "delete", "foreground", "",
              "", "", "", "", "", userData, "", "", "", oldExe,
            ],
            { stdio: "ignore", env: { PATH: "/usr/bin:/bin", GOAT2_UPDATE_BOOT_HEALTH_TIMEOUT_S: "2" } },
          ).once("error", reject).once("exit", resolve);
        });
        assert.notEqual(code, 0, `${mode}: helper must exit non-zero after arm_boot_check failure and rollback`);
        assert.ok((await readFile(oldExe, "utf8")).includes("exit 0"), `${mode}: target must be restored to previous app`);
      } finally {
        if (mode === "readonly-dir") await chmod(updatesDir, 0o700).catch(() => undefined);
      }
      if (mode === "whitespace-and-dir") await rm(markerPath, { recursive: true });
      assert.equal(await shouldDeferBlockedUpdate(updatesDir, "2.0.0", true), true, `${mode}: automatic update must block 2.0.0`);
      await assert.rejects(shouldDeferBlockedUpdate(updatesDir, "2.0.0", false), `${mode}: manual update must block 2.0.0`);
      const previous = createFileUpdateStorage(updatesDir, "1.0.0");
      await assert.rejects(previous.writeInstallRecord("3.0.0"), `${mode}: install record overwrite must be refused`);
      await assert.rejects(previous.removeInstallRecord(), `${mode}: install record removal must be refused`);
      assert.equal(await previous.readNotAppliedInstallVersion(), "2.0.0");
      assert.equal(await pathExists(installRecord), false);
      assert.equal(JSON.parse(await readFile(markerPath, "utf8")).version, "2.0.0");
    }
  });

  it("refuses an occupied backup and monitors a stay-closed install through the next two boots", async () => {
    if (process.platform === "win32") return;
    const root = await makeTempDir("goat2-closed-");
    const target = join(root, "app");
    const updates = join(root, "updates");
    const rollback = target + ".rollback";
    await mkdir(updates);
    await writeFile(target, "old");
    await writeFile(rollback, "earlier backup");
    const install = async () => {
      await writeFile(target + ".new", "new", { mode: 0o700 });
      return new Promise<number | null>((resolve, reject) => {
        spawn("/bin/sh", ["-c", SWAP_HELPER_SCRIPT, "helper", "99999999", target, target + ".new", target + ".new",
          target + ".old", join(root, "stage"), join(root, "log"), "exec", target, "1", "delete", "none",
          "", "", "", "", "", "", root], { stdio: "ignore", env: { PATH: "/usr/bin:/bin" } })
          .once("error", reject).once("exit", resolve);
      });
    };
    assert.notEqual(await install(), 0);
    assert.equal(await readFile(target, "utf8"), "old");
    assert.equal(await readFile(rollback, "utf8"), "earlier backup");
    // A pre-swap failure on a foreground install must never arm rollbackPendingBlock or block the version.
    await createFileUpdateStorage(updates, "1.0.0").writeInstallRecord("2.0.0");
    await writeFile(target + ".new", "new", { mode: 0o700 });
    const preSwapFail = await new Promise<number | null>((resolve, reject) => {
      spawn("/bin/sh", ["-c", SWAP_HELPER_SCRIPT, "helper", "99999999", target, target + ".new", target + ".new",
        target + ".old", join(root, "stage"), join(root, "log"), "exec", target, "1", "delete", "foreground",
        "", "", "", "", "", "", root], { stdio: "ignore", env: { PATH: "/usr/bin:/bin" } })
        .once("error", reject).once("exit", resolve);
    });
    assert.notEqual(preSwapFail, 0);
    assert.equal(await shouldDeferBlockedUpdate(updates, "2.0.0", true), false);
    assert.equal(JSON.parse(await readFile(join(updates, "desktop-update-install.json"), "utf8")).rollbackPendingBlock, undefined);
    await rm(rollback);
    await createFileUpdateStorage(updates, "1.0.0").writeInstallRecord("2.0.0", [], true);
    assert.equal(await install(), 0);
    if (process.platform === "linux") {
      assert.equal(await verifyInstallOnQuit(root, "2.0.0", target, { APPIMAGE: target }, process.pid), "proceed");
    }
    const first = createFileUpdateStorage(updates, "2.0.0");
    await first.readNotAppliedInstallVersion();
    await first.readNotAppliedInstallVersion();
    assert.equal(await shouldDeferBlockedUpdate(updates, "2.0.0", true), false);
    await assert.rejects(first.writeInstallRecord("3.0.0"));
    await assert.rejects(first.removeInstallRecord());
    const retry = createFileUpdateStorage(updates, "2.0.0");
    await retry.readNotAppliedInstallVersion();
    assert.equal(await shouldDeferBlockedUpdate(updates, "2.0.0", true), true);
    assert.equal(await readFile(rollback, "utf8"), "old");
    assert.equal((await confirmUpdateBoot(retry, target)).confirmed, true);
    assert.equal(await pathExists(rollback), false);
  });

  for (const kept of [false, true]) it(`restores an install on quit before updater storage starts (kept backup: ${kept})`, async () => {
    if (process.platform !== "linux") return;
    const root = await makeTempDir("goat2-early-");
    const updates = join(root, "updates");
    const target = join(root, "app");
    await mkdir(updates);
    const exe = kept ? join(target, "goat2-desktop") : target;
    const backup = target + (kept ? ".previous-123456789abc" : ".rollback");
    const old = "#!/bin/sh\nexit 0\n";
    if (kept) {
      await mkdir(target);
      await mkdir(target + ".new", { mode: 0o700 });
    }
    await writeFile(exe, old, { mode: 0o700 });
    await writeFile(kept ? join(target + ".new", "goat2-desktop") : target + ".new", "broken", { mode: 0o700 });
    await createFileUpdateStorage(updates, "1.0.0").writeInstallRecord("2.0.0", [], true);
    const env = { ...(kept ? {} : { APPIMAGE: target }), PATH: "/usr/bin:/bin" };
    const code = await new Promise<number | null>((resolve, reject) => {
      spawn("/bin/sh", ["-c", SWAP_HELPER_SCRIPT, "helper", "99999999", target, target + ".new", target + ".new",
        kept ? backup : target + ".old", join(root, "stage"), join(root, "log"), "exec", exe, "1", kept ? "keep" : "delete",
        "none", "", "", "", "", "", "", root], { stdio: "ignore", env }).once("error", reject).once("exit", resolve);
    });
    assert.equal(code, 0, await readFile(join(root, "log"), "utf8"));
    const boot = () => verifyInstallOnQuit(root, "2.0.0", exe, env, 99999999);
    assert.equal(await boot(), "proceed");
    assert.equal(await readFile(exe, "utf8"), "broken");
    assert.equal(await boot(), "exit");
    for (let i = 0; i < 200 && await readSwapLock(updates); i++) {
      // discipline-allow: test-fixed-sleep bounded wait for rollback helper generation release
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
    assert.equal(await readFile(exe, "utf8"), old);
    assert.equal(await shouldDeferBlockedUpdate(updates, "2.0.0", true), true);
    assert.equal(await pathExists(backup), kept);
  });

  it("blocks automatic and manual installs when the block marker cannot be trusted", async () => {
    const dir = await makeTempDir("goat2-block-");
    const path = join(dir, "blocked-update-version.json");
    for (const body of ["{", "{}", '{"version":" "}', '{"version":"invalid"}', null]) {
      if (body === null) await mkdir(path);
      else await writeFile(path, body);
      assert.equal(await shouldDeferBlockedUpdate(dir, "2.0.0", true), true);
      await assert.rejects(shouldDeferBlockedUpdate(dir, "2.0.0", false));
      await rm(path, { recursive: true });
    }
    const targetFile = join(dir, "outside.json");
    await writeFile(targetFile, '{"fromVersion":"1.0.0","targetVersion":"2.0.0","stayClosed":true}');
    const installLink = join(dir, "desktop-update-install.json");
    await symlink(targetFile, installLink);
    assert.equal(await shouldDeferBlockedUpdate(dir, "2.0.0", true), true);
    await assert.rejects(shouldDeferBlockedUpdate(dir, "2.0.0", false));
    await rm(installLink);
  });

  it("WINDOWS_INSTALL_HELPER_SCRIPT preserves .rollback backup, verifies boot health, and rolls back on failure", () => {
    const install = WINDOWS_INSTALL_HELPER_SCRIPT.slice(WINDOWS_INSTALL_HELPER_SCRIPT.indexOf("$hasRollback = Backup-"));
    assert.match(install.slice(0, install.indexOf("running the installer")), /if \(-not \$hasRollback\)[^}]+exit /u);
    assert.match(install, /finally \{\s+Release-Lock\s+\}\s*$/u);
    assert.equal(install.match(/Release-Lock/gu)?.length, 1);
    const failures = install.slice(0, install.indexOf("$launchedProc ="));
    assert.deepEqual(failures.match(/Remove-RollbackDir \$rollbackDir/gu), ["Remove-RollbackDir $rollbackDir"]);
    assert.match(failures, /if \(\$restored\) \{\s+Remove-RollbackDir \$rollbackDir/u);
    // Arm-BootCheck must only run after setup.exe succeeded and $installedExe is verified, before Start-App.
    const installedCheck = install.indexOf("$installedExe = [IO.Path]::Combine((Get-InstallDir), $ExeName)");
    const armCall = install.indexOf("Arm-BootCheck $installRecordPath");
    const launchCall = install.indexOf("$launchedProc = Start-App $installedExe");
    assert.ok(installedCheck > 0 && armCall > installedCheck && armCall < launchCall);
    assert.match(WINDOWS_INSTALL_HELPER_SCRIPT, /if \(\$RollbackOnly\) \{[\s\S]+?\$record -Force[\s\S]+?ReparsePoint[\s\S]+?\$backup -Force[\s\S]+?ReparsePoint[\s\S]+?Write-Result/u);
    assert.match(WINDOWS_INSTALL_HELPER_SCRIPT, /\[IO.File\]::Replace\(\$tmpPath, \$blockedPath/u);
    assert.ok(WINDOWS_INSTALL_HELPER_SCRIPT.includes(".rollback"), "Windows helper must preserve a .rollback backup");
    assert.ok(WINDOWS_INSTALL_HELPER_SCRIPT.includes("desktop-update-install.json"), "Windows helper must verify install record clearance");
    assert.ok(WINDOWS_INSTALL_HELPER_SCRIPT.includes("blocked-update-version.json"), "Windows helper must record blocked bad version on rollback");
    assert.ok(WINDOWS_INSTALL_HELPER_SCRIPT.includes("Stop-OwnedInstallSidecars $TargetDir"), "Windows rollback must stop lingering owned sidecars before moving install dir");
    assert.doesNotMatch(WINDOWS_INSTALL_HELPER_SCRIPT, /Test-Path\s+(?!-LiteralPath)/u);
    assert.doesNotMatch(WINDOWS_INSTALL_HELPER_SCRIPT, /Invoke-Expression|\biex\b|-Command|cmd(\.exe)?\s+\/c/iu);
  });

  it("cancelHandOff waits for helper PID exit before releasing swap.lock and keeps lock if helper is still alive", async () => {
    const dir = await makeTempDir("goat2-cancel-lock-");
    const appDir = join(dir, "GOAT 2.app");
    const macOsDir = join(appDir, "Contents", "MacOS");
    await mkdir(macOsDir, { recursive: true });
    await writeFile(join(appDir, "Contents", "Info.plist"), "<plist>1.0.0</plist>");
    const execPath = join(macOsDir, "GOAT 2");
    await writeFile(execPath, "binary-1.0.0");
    const userDataDir = join(dir, "userData");
    const updatesDir = join(userDataDir, "updates");

    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const fixture = makeSignedFixture(Buffer.from("signed-macos-dmg-release-payload"), {
      version: "1.2.0",
      fileName: "goat2-1.2.0-arm64.dmg",
      signWith: privateKey,
    });
    let aliveChecks = 0;
    let lockSeenWhileAlive = false;
    const baseInPlace = makeFakeInPlaceDeps({ appName: "GOAT 2.app" });
    const ipcMain = new FakeIpcMain();
    const backend = createDesktopUpdaterBackend({
      inPlaceUpdateDeps: {
        ...baseInPlace,
        isProcessAlive: (pid) => {
          if (pid !== process.pid) return false;
          aliveChecks += 1;
          return aliveChecks <= 2;
        },
        spawnDetached: async (file, args, env) => {
          await baseInPlace.spawnDetached(file, args, env);
          return process.pid;
        },
      },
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
        GOAT2_RELEASE_PUBLIC_KEY: publicKey.export({ type: "spki", format: "pem" }).toString(),
      },
      fetch: fixture.fetch,
      runningWork: makeIdleWork(),
      ipcMain,
      isTrustedInvoke: () => true,
      getBroadcastTargets: () => [],
      askInstall: async () => "now",
      openVerifiedArtifact: async () => "",
      quitApp: () => undefined,
      autoDownload: false,
    });
    try {
      await backend.adapter.checkForUpdates();
      await backend.adapter.downloadUpdate();
      await backend.adapter.quitAndInstall();
      assert.ok((await readSwapLock(updatesDir)) !== null, "swap.lock must exist after handoff");
      const competing = createFileUpdateStorage(updatesDir, "1.0.0");
      await assert.rejects(competing.writeInstallRecord("3.0.0"));
      await assert.rejects(competing.removeInstallRecord());

      // Overlapping cancelHandOff calls coalesce onto one in-flight wait and release swap.lock only after helper exits.
      const [cancelA, cancelB] = [backend.cancelHandOff(), backend.cancelHandOff()];
      if (aliveChecks <= 2 && (await readSwapLock(updatesDir)) !== null) {
        lockSeenWhileAlive = true;
      }
      await Promise.all([cancelA, cancelB]);

      assert.ok(aliveChecks >= 3, `cancelHandOff must poll helper PID until exit (got ${aliveChecks} checks)`);
      assert.equal(lockSeenWhileAlive, true, "swap.lock must remain held while helper is alive");
      assert.equal(await readSwapLock(updatesDir), null, "swap.lock must be released once helper exits");

      // Also verify confirmWorkspaceMounted removes a leftover <target>.rollback directory.
      const rollbackPath = `${appDir}.rollback`;
      await mkdir(rollbackPath, { recursive: true });
      await writeFile(join(rollbackPath, "old"), "v1");
      await writeFile(
        join(updatesDir, "desktop-update-install.json"),
        JSON.stringify({ fromVersion: "0.9.0", targetVersion: "1.0.0", phase: "awaiting-workspace" }),
      );
      const confirmRes = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE, trustedEvent)) as { confirmed: boolean };
      assert.equal(confirmRes.confirmed, true);
      assert.equal(await pathExists(rollbackPath), false, "confirmWorkspaceMounted must remove <target>.rollback");

      // Verify blocked-update-version.json refuses re-installing the rolled-back version (1.2.0).
      await writeFile(join(updatesDir, "blocked-update-version.json"), JSON.stringify({ version: "1.2.0" }));
      await assert.rejects(
        () => backend.adapter.quitAndInstall(),
        /previously failed to start and was rolled back/,
      );
    } finally {
      backend.dispose();
    }
  });
});
