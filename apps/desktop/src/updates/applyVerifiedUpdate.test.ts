import assert from "node:assert/strict";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { chmod, lstat, mkdir, mkdtemp, readFile, readdir, realpath, rename, rm, stat, symlink, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import {
  applyVerifiedUpdateInPlace,
  createNodeInPlaceUpdateDeps,
  helperEnvironment,
  SWAP_HELPER_SCRIPT,
  type InPlaceUpdateRequest,
} from "./applyVerifiedUpdate.ts";
import { FAKE_WINDOWS_HELPER_PID, makeFakeInPlaceDeps, type FakeInPlaceOptions } from "../test-fixtures/fakeInPlaceUpdateDeps.ts";
import { relaunchCaArgs } from "./swapHelperScript.ts";
import { BACKGROUND_RELAUNCH_FLAG } from "./updatePresence.ts";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  while (cleanups.length > 0) await cleanups.pop()?.();
});

// A folder name with spaces, parens and shell metacharacters: none of it may ever be parsed as shell code.
const HOSTILE_DIR = "Apps (x) $(touch PWNED) `id` ;'\"";
const APP_NAME = "GOAT 2 (Nightly).app";
// Above Linux kernel PID_MAX_LIMIT (4194304) and macOS PID_MAX (99999), within signed 32-bit pid_t.
const DEAD_PID = "99999999";

async function tempRoot(): Promise<string> {
  // Resolved: on macOS tmpdir() is under /var, a link to /private/var, and the code under test resolves paths.
  const dir = await realpath(await mkdtemp(join(tmpdir(), "goat2-apply-update-")));
  cleanups.push(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

async function macFixture(artifact = "GOAT-2-nightly-0.2.0-darwin-arm64.dmg") {
  const root = await tempRoot();
  const appsDir = join(root, HOSTILE_DIR);
  const target = join(appsDir, APP_NAME);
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
    processId: 4242,
    isPackaged: false,
    execPath: join(target, "Contents", "MacOS", "GOAT 2"),
    macAppBundlePath: target,
    expectedBundleId: "si.goat.goat2.nightly",
    env: { PATH: "/usr/bin:/bin" },
  };
  return { root, appsDir, target, updatesDir, downloadedFile, request };
}

async function stagingDirs(updatesDir: string): Promise<string[]> {
  return (await readdir(updatesDir)).filter((name) => name.startsWith("staging-"));
}

async function exists(path: string): Promise<boolean> {
  return lstat(path).then(() => true, () => false);
}

async function waitFor(check: () => Promise<boolean>, what: string, timeoutMs = 10_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (await check()) return;
    await new Promise((r) => setTimeout(r, 50));
  }
  assert.fail("timed out waiting for " + what);
}

async function expectRefusal(
  options: FakeInPlaceOptions,
  pattern: RegExp,
  tweak?: (f: Awaited<ReturnType<typeof macFixture>>) => Promise<InPlaceUpdateRequest> | InPlaceUpdateRequest,
  artifact?: string,
) {
  const f = await macFixture(artifact);
  const deps = makeFakeInPlaceDeps(options);
  const request = tweak ? await tweak(f) : f.request;
  await assert.rejects(applyVerifiedUpdateInPlace(request, deps), pattern);
  assert.equal(deps.spawns.length, 0, "no helper may start");
  assert.deepEqual(await stagingDirs(f.updatesDir), [], "staging is removed on failure");
  assert.equal(await readFile(join(f.target, "Contents", "MacOS", "GOAT 2"), "utf8"), "old-binary");
  return deps;
}

/** Long-lived dummy process standing in for the Electron main process; proven started before use. */
async function dummyApp(): Promise<ChildProcess> {
  const child = spawn("sleep", ["60"], { stdio: "ignore" });
  await new Promise<void>((resolve, reject) => {
    child.once("spawn", () => resolve());
    child.once("error", reject);
  });
  cleanups.push(() => {
    child.kill("SIGKILL");
  });
  return child;
}

async function stubBin(root: string, extra: Record<string, string> = {}): Promise<{ dir: string; openLog: string }> {
  const dir = join(root, "stub bin");
  await mkdir(dir, { recursive: true });
  const openLog = join(root, "open-calls.log");
  const scripts: Record<string, string> = {
    // Written beside the log and renamed in: the test reads the log as soon as it exists, so it appears whole.
    open: '#!/bin/sh\n{ cat $GOAT2_TEST_OPEN_LOG 2>/dev/null; for a in "$@"; do printf "%s\\n" "$a"; done; } > $GOAT2_TEST_OPEN_LOG.tmp && mv $GOAT2_TEST_OPEN_LOG.tmp $GOAT2_TEST_OPEN_LOG\n',
    ...extra,
  };
  for (const [name, body] of Object.entries(scripts)) {
    await writeFile(join(dir, name), body.replaceAll("$GOAT2_TEST_OPEN_LOG", "'" + openLog.replaceAll("'", "'\\''") + "'"), { mode: 0o755 });
  }
  return { dir, openLog };
}

function runHelper(args: readonly string[], env: NodeJS.ProcessEnv): Promise<number | null> {
  return new Promise((resolve, reject) => {
    const child = spawn("/bin/sh", ["-c", SWAP_HELPER_SCRIPT, "goat2-update-helper", ...args], { stdio: "ignore", env });
    child.once("error", reject);
    child.once("exit", (code) => resolve(code));
  });
}

describe("applyVerifiedUpdateInPlace: macOS", () => {
  it("stages beside the app before quit: a copy across volumes, a full disk and a read-only volume are settled first", async () => {
    const siblings = async (dir: string) => (await readdir(dir)).filter((name) => name.includes(".goat2-update-"));
    const exdev = () => { throw Object.assign(new Error("cross-device"), { code: "EXDEV" }); };

    const copied = await macFixture();
    const copyDeps = makeFakeInPlaceDeps();
    const result = await applyVerifiedUpdateInPlace(copied.request, { ...copyDeps, rename: async () => exdev(), freeBytes: async () => 1e12 });
    assert.equal(result.kind, "helper-spawned");
    const newTmp = copyDeps.spawns[0]!.args[6]!;
    assert.equal(await readFile(join(newTmp, "Contents", "MacOS", "GOAT 2"), "utf8"), "new-binary", "copied across volumes");

    const full = await macFixture();
    const fullDeps = makeFakeInPlaceDeps();
    await assert.rejects(
      applyVerifiedUpdateInPlace(full.request, { ...fullDeps, rename: async () => exdev(), freeBytes: async () => 0 }),
      (error: Error & { textId?: string }) => error.textId === "updateDiagnostic77" && /not enough free space/.test(error.message),
    );
    assert.equal(fullDeps.spawns.length, 0, "nothing quits for an update that does not fit");
    assert.deepEqual(await siblings(full.appsDir), []);

    const readOnly = await macFixture();
    const readOnlyDeps = makeFakeInPlaceDeps();
    await assert.rejects(
      applyVerifiedUpdateInPlace(readOnly.request, { ...readOnlyDeps, rename: async () => { throw Object.assign(new Error("ro"), { code: "EROFS" }); } }),
      { textId: "updateInstallReadOnlyVolume" },
    );
    assert.equal(readOnlyDeps.spawns.length, 0);
    assert.deepEqual(await siblings(readOnly.appsDir), []);
  });

  it("refuses, before quit, a folder update on a system with no atomic exchange", async () => {
    const f = await macFixture();
    const deps = makeFakeInPlaceDeps();
    await assert.rejects(
      applyVerifiedUpdateInPlace(f.request, { ...deps, canExchange: async () => false }),
      (error: Error & { textId?: string }) => error.textId === "updateDiagnostic77" && /atomically/.test(error.message),
    );
    assert.equal(deps.spawns.length, 0, "nothing quits");
    assert.deepEqual((await readdir(f.appsDir)).filter((name) => name.includes(".goat2-update-")), []);
  });

  it("reports a read-only volume when handing off fails with EROFS", async () => {
    const f = await macFixture();
    const deps = makeFakeInPlaceDeps();
    await assert.rejects(applyVerifiedUpdateInPlace(f.request, {
      ...deps,
      spawnDetached: async () => { throw Object.assign(new Error("read-only"), { code: "EROFS" }); },
    }), { textId: "updateInstallReadOnlyVolume" });
  });

  it("stages a .dmg through a private read-only mount, detaches it, and hands positional paths to the helper", async () => {
    const f = await macFixture();
    const deps = makeFakeInPlaceDeps();
    const result = await applyVerifiedUpdateInPlace(f.request, deps);
    assert.equal(result.kind, "helper-spawned");
    assert.equal(result.kind === "helper-spawned" && result.method, "mac-dmg");

    const attach = deps.calls.find((c) => c.file === "hdiutil" && c.args[0] === "attach");
    assert.ok(attach);
    const mountParent = attach.args[attach.args.indexOf("-mountrandom") + 1] as string;
    assert.deepEqual(attach.args, ["attach", "-nobrowse", "-readonly", "-noautoopen", "-noverify", "-mountrandom", mountParent, "-plist", f.downloadedFile]);
    assert.ok(mountParent.startsWith(join(f.updatesDir, "staging-")));
    const detach = deps.calls.filter((c) => c.file === "hdiutil" && c.args[0] === "detach");
    assert.equal(detach.length, 1);
    assert.ok((detach[0]?.args[1] ?? "").startsWith(mountParent));
    assert.equal(deps.calls.some((c) => c.file === "codesign"), false, "unpackaged runs skip codesign");

    assert.equal(deps.spawns.length, 1);
    const spawned = deps.spawns[0]!;
    assert.equal(spawned.file, "/bin/sh");
    assert.equal(spawned.args[0], "-c");
    assert.equal(spawned.args[1], SWAP_HELPER_SCRIPT, "the script is a constant; no path is interpolated into it");
    const [, , argv0, pid, target, staged, newTmp, backup, staging, log, kind, relaunch, wait, keep, activation, cancel] = spawned.args;
    assert.equal(argv0, "goat2-update-helper");
    assert.equal(pid, "4242");
    assert.equal(target, f.target);
    // Staged beside the installed app before the hand-off: the helper only swaps after quit.
    assert.equal(staged, newTmp);
    assert.equal(await readFile(join(newTmp!, "Contents", "MacOS", "GOAT 2"), "utf8"), "new-binary");
    assert.ok(newTmp!.startsWith(join(f.appsDir, "." + APP_NAME + ".goat2-update-new-")));
    assert.ok(backup!.startsWith(join(f.appsDir, "." + APP_NAME + ".goat2-update-old-")));
    assert.ok(staging!.startsWith(f.updatesDir));
    assert.equal(cancel, join(staging!, "cancel"));
    assert.ok(deps.calls.some((c) => c.file === "xattr" && c.args.join(" ") === "-dr com.apple.quarantine " + newTmp), "quarantine goes before quit");
    assert.equal(log, join(f.updatesDir, "install-helper.log"));
    assert.equal(kind, "open");
    assert.equal(relaunch, f.target);
    assert.equal(wait, "0", "the helper waits as long as the app lives");
    assert.equal(keep, "delete");
    assert.equal(activation, "foreground", "an install the person started relaunches as before");
    for (const arg of spawned.args.slice(3).filter((v) => v.includes("/"))) assert.equal(SWAP_HELPER_SCRIPT.includes(arg), false);
  });

  it("a handoff the person interrupts starts no helper and removes its staging folder", async () => {
    const f = await macFixture();
    const deps = makeFakeInPlaceDeps();
    let asked = 0;
    const result = await applyVerifiedUpdateInPlace(
      { ...f.request, relaunchInBackground: true, beforeHandoff: () => { asked += 1; return false; } },
      deps,
    );
    assert.deepEqual(result, { kind: "deferred" });
    assert.equal(asked, 1, "asked once, after staging");
    assert.ok(deps.calls.some((c) => c.file === "hdiutil" && c.args[0] === "detach"), "staged before asking");
    assert.equal(deps.spawns.length, 0);
    assert.deepEqual(await stagingDirs(f.updatesDir), []);
    assert.equal(await readFile(join(f.target, "Contents", "MacOS", "GOAT 2"), "utf8"), "old-binary");
  });

  it("stages a .zip with ditto -xk", async () => {
    const f = await macFixture("GOAT-2-nightly-0.2.0-darwin-arm64.zip");
    const deps = makeFakeInPlaceDeps();
    const result = await applyVerifiedUpdateInPlace(f.request, deps);
    assert.equal(result.kind === "helper-spawned" && result.method, "mac-zip");
    const ditto = deps.calls.find((c) => c.file === "ditto");
    assert.deepEqual(ditto?.args.slice(0, 2), ["-xk", f.downloadedFile]);
    assert.equal(deps.calls.some((c) => c.file === "hdiutil"), false);
    assert.equal(deps.spawns.length, 1);
  });

  it("checks the code signature and team of packaged builds", async () => {
    const f = await macFixture();
    const deps = makeFakeInPlaceDeps({ currentTeam: "TEAM123", stagedTeam: "TEAM123" });
    await applyVerifiedUpdateInPlace({ ...f.request, isPackaged: true }, deps);
    const verify = deps.calls.find((c) => c.file === "codesign" && c.args[0] === "--verify");
    assert.deepEqual(verify?.args.slice(0, 3), ["--verify", "--deep", "--strict"]);
    assert.equal(deps.spawns.length, 1);
  });

  it("refuses a bad signature, a different team, or a different bundle id and still detaches the image", async () => {
    const packaged = (f: Awaited<ReturnType<typeof macFixture>>) => ({ ...f.request, isPackaged: true });
    for (const [options, pattern] of [
      [{ codesignFails: true }, /code signature/],
      [{ currentTeam: "TEAM123", stagedTeam: "EVIL999" }, /different developer/],
      [{ stagedBundleId: "si.goat.goat2" }, /update is for si\.goat\.goat2, but this app is si\.goat\.goat2\.nightly/],
    ] as const) {
      const deps = await expectRefusal(options, pattern, packaged);
      assert.ok(deps.calls.some((c) => c.file === "hdiutil" && c.args[0] === "detach"));
    }
    await expectRefusal({ stagedBundleId: "si.goat.goat2.dev", currentBundleId: "si.goat.goat2.dev" }, /update is for/);
  });

  it("holds a packaged update to the offered version, this app's team and its designated requirement (issue #4762)", async () => {
    const packaged = (f: Awaited<ReturnType<typeof macFixture>>) => ({ ...f.request, isPackaged: true, expectedVersion: "1.2.0" });
    // All of it met: the update is staged, checked against the running app's requirement, and handed off.
    const f = await macFixture();
    const deps = makeFakeInPlaceDeps({});
    await applyVerifiedUpdateInPlace(packaged(f), deps);
    const requirementCheck = deps.calls.find((c) => c.file === "codesign" && c.args.some((a) => a.startsWith("-R=")));
    assert.equal(requirementCheck?.args[3], '-R=identifier "si.goat.goat2.nightly" and anchor apple generic and certificate leaf[subject.OU] = TEAM123');
    assert.equal(deps.spawns.length, 1);
    for (const [options, pattern] of [
      [{ stagedVersion: "1.1.0" }, /reports version 1\.1\.0, but 1\.2\.0 was offered/],
      [{ currentTeam: null }, /no signing team/],
      [{ stagedTeam: null }, /different developer/],
      [{ requirementFails: true }, /designated requirement/],
      [{ noRequirement: true }, /designated requirement/],
    ] as const) {
      const refused = await expectRefusal(options, pattern, packaged);
      assert.equal(refused.spawns.length, 0);
    }
    // The version is checked on unpackaged runs too.
    await expectRefusal({ stagedVersion: "9.9.9" }, /reports version 9\.9\.9/, (g) => ({ ...g.request, expectedVersion: "1.2.0" }));
  });

  it("refuses archives without exactly one plain .app, or with links leaving the app", async () => {
    await expectRefusal({ extraApps: ["Other.app"] }, /exactly one \.app bundle in the update, found 2/);
    await expectRefusal({ appIsSymlink: true }, /not a plain folder/);
    await expectRefusal({ escapingLink: true }, /link that points outside/);
    await expectRefusal({ escapingLink: true }, /link that points outside/, undefined, "u.zip");
  });

  it("refuses unsafe targets before staging anything", async () => {
    await expectRefusal({}, /not running from an \.app bundle/, (f) => ({ ...f.request, macAppBundlePath: null }));
    await expectRefusal({}, /can't update itself while it runs from where it was downloaded/, (f) => ({
      ...f.request,
      macAppBundlePath: "/private/var/folders/x/AppTranslocation/ABC/d/" + APP_NAME,
    }));
    await expectRefusal({}, /symlink or not a folder/, async (f) => {
      const link = join(f.appsDir, "Link.app");
      await symlink(f.target, link);
      return { ...f.request, macAppBundlePath: link };
    });
    if (process.getuid?.() !== 0) {
      await expectRefusal({}, /needs an administrator/, async (f) => {
        await chmod(f.appsDir, 0o555);
        cleanups.push(() => chmod(f.appsDir, 0o755));
        return f.request;
      });
    }
  });

  it("refuses to continue while the disk image stays mounted", async () => {
    const deps = await expectRefusal({ detachFails: true, forceDetachFails: true }, /could not eject the update disk image/);
    assert.equal(deps.calls.filter((c) => c.file === "hdiutil" && c.args[0] === "detach").length, 2);
  });

  it("falls back to a forced detach and cleans up when the helper cannot start", async () => {
    const deps = await expectRefusal({ detachFails: true, spawnFails: true }, /could not start the update helper/);
    const detaches = deps.calls.filter((c) => c.file === "hdiutil" && c.args[0] === "detach").map((c) => c.args[1]);
    assert.deepEqual(detaches, [deps.calls.find((c) => c.args[0] === "detach")!.args[1], "-force"]);
  });

  it("leaves real installers to the OS", async () => {
    for (const [platform, name] of [["darwin", "a.pkg"], ["win32", "a.msi"], ["win32", "a.msix"], ["linux", "a.deb"], ["linux", "a.rpm"]] as const) {
      const f = await macFixture(name);
      const deps = makeFakeInPlaceDeps();
      assert.deepEqual(await applyVerifiedUpdateInPlace({ ...f.request, platform }, deps), { kind: "not-applicable" });
      assert.equal(deps.calls.length + deps.spawns.length, 0);
    }
  });
});

describe("applyVerifiedUpdateInPlace: Windows", () => {
  const INSTALL_DIR = "C:\\Users\\Jane Doe\\AppData\\Local\\Programs\\GOAT 2 (Nightly)";

  async function windowsRequest(overrides: Partial<InPlaceUpdateRequest> = {}): Promise<InPlaceUpdateRequest> {
    const root = await tempRoot();
    const updatesDir = join(root, "userData", "updates");
    await mkdir(join(updatesDir, "cache"), { recursive: true });
    const downloadedFile = join(updatesDir, "cache", "GOAT-2-nightly-0.2.0-abc1234-win-x64-setup.exe");
    await writeFile(downloadedFile, "verified-installer");
    return {
      platform: "win32",
      downloadedFile,
      updatesDir,
      processId: 1200,
      hostProcessId: 1300,
      isPackaged: true,
      execPath: INSTALL_DIR + "\\GOAT 2 (Nightly).exe",
      expectedBundleId: "si.goat.goat2.nightly",
      env: {
        SystemRoot: "C:\\Windows",
        LOCALAPPDATA: "C:\\Users\\Jane Doe\\AppData\\Local",
        GOAT2_HOST_TOKEN: "secret-token",
        ELECTRON_RUN_AS_NODE: "1",
        PATH: "C:\\Windows",
      },
      ...overrides,
    };
  }

  it("hands the NSIS setup.exe to the helper, which waits for the app and its host, with a scrubbed environment", async () => {
    const request = await windowsRequest();
    const deps = makeFakeInPlaceDeps();
    const result = await applyVerifiedUpdateInPlace(request, deps);
    assert.deepEqual(result, {
      kind: "helper-spawned",
      method: "windows-installer",
      targetPath: INSTALL_DIR,
      logPath: join(request.updatesDir, "install-helper.log"),
      cancelPath: deps.spawns[0]!.args[deps.spawns[0]!.args.indexOf("-ReadyPath") + 1] + ".cancel",
      helperPid: FAKE_WINDOWS_HELPER_PID,
    });
    assert.equal(deps.calls.length, 1, "only the W1 pre-quit Authenticode check runs before spawning the helper");
    assert.match(deps.calls[0]!.file, /powershell\.exe$/i);
    assert.equal(deps.spawns.length, 1);
    const spawn = deps.spawns[0]!;
    assert.equal(spawn.file, "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    const at = (flag: string) => spawn.args[spawn.args.indexOf(flag) + 1];
    assert.equal(at("-SetupPath"), request.downloadedFile);
    assert.equal(at("-WaitPids"), "1200,1300");
    assert.equal(at("-ExeName"), "GOAT 2 (Nightly).exe");
    assert.equal(at("-RegKey"), "GOAT2Nightly");
    assert.equal(at("-TimeoutSeconds"), "300");
    assert.equal(spawn.env["GOAT2_HOST_TOKEN"], undefined);
    assert.equal(spawn.env["ELECTRON_RUN_AS_NODE"], undefined);
    assert.equal(spawn.env["SystemRoot"], "C:\\Windows");
    assert.deepEqual(deps.kills, []);
  });

  it("throws and ends the helper when it never reports ready", async () => {
    const deps = makeFakeInPlaceDeps({ windowsHelper: "silent" });
    const started = Date.now();
    await assert.rejects(
      applyVerifiedUpdateInPlace(await windowsRequest({ helperReadyTimeoutMs: 1_000 }), deps),
      /update helper did not start/u,
    );
    assert.ok(Date.now() - started >= 1_000, "waits for the ready marker before giving up");
    assert.deepEqual(deps.kills, [FAKE_WINDOWS_HELPER_PID]);
  });

  it("asks again once the helper is ready, and ends the waiting helper when the person came back meanwhile", async () => {
    const deps = makeFakeInPlaceDeps();
    const answers = [true, false];
    const result = await applyVerifiedUpdateInPlace(
      await windowsRequest({ relaunchInBackground: true, beforeHandoff: () => answers.shift() ?? false }),
      deps,
    );
    assert.deepEqual(result, { kind: "deferred" });
    assert.equal(answers.length, 0, "asked before starting the helper and again after it was ready");
    assert.equal(deps.spawns.length, 1);
    assert.deepEqual(deps.kills, [FAKE_WINDOWS_HELPER_PID], "the helper only waited for the app; it is ended before anything ran");
  });
});

describe("applyVerifiedUpdateInPlace: Linux", () => {
  async function linuxFixture(artifact: string, exeName = "goat2-desktop-nightly") {
    const root = await tempRoot();
    const appDir = join(root, HOSTILE_DIR, "GOAT-2-nightly-0.1.0-linux-x64");
    await mkdir(appDir, { recursive: true });
    const execPath = join(appDir, exeName);
    await writeFile(execPath, "old-linux-binary", { mode: 0o755 });
    const updatesDir = join(root, "userData", "updates");
    await mkdir(join(updatesDir, "cache"), { recursive: true });
    const downloadedFile = join(updatesDir, "cache", artifact);
    await writeFile(downloadedFile, "verified-artifact");
    const request: InPlaceUpdateRequest = {
      platform: "linux",
      downloadedFile,
      updatesDir,
      processId: 99,
      isPackaged: true,
      execPath,
      env: { PATH: "/usr/bin:/bin" },
    };
    return { root, appDir, execPath, updatesDir, downloadedFile, request };
  }

  it("relaunches the old tarball executable when the new wrapper cannot be swapped in", async () => {
    const f = await linuxFixture("new.tar.gz");
    const marker = join(f.root, "old-relaunched");
    await writeFile(f.execPath, `#!/bin/sh\nprintf '%s\\n' "$@" > '${marker}'\n`, { mode: 0o755 });
    const app = spawn("true");
    await new Promise((resolve) => app.once("exit", resolve));
    const deps = makeFakeInPlaceDeps();
    await applyVerifiedUpdateInPlace({ ...f.request, processId: app.pid!, relaunchInBackground: true }, deps);
    const args = deps.spawns[0]!.args.slice(3);
    assert.equal(await runHelper(args, { PATH: "/usr/bin:/bin", GOAT2_UPDATE_HELPER_NO_EXCHANGE: "1" }), 1);
    await waitFor(() => exists(marker), "old executable relaunch", 2000);
    assert.equal((await readFile(marker, "utf8")).trim(), BACKGROUND_RELAUNCH_FLAG);
    assert.equal(await exists(join(f.appDir, "goat2-desktop-nightly.sh")), false);
  });

  it("the real helper relaunches a tarball app on the custom data folder and host port, not ~/.goat2 (#5946)", async () => {
    const f = await linuxFixture("new.tar.gz");
    const marker = join(f.root, "relaunch-env");
    await writeFile(
      f.execPath,
      `#!/bin/sh\nprintf '%s|%s|%s\\n' "\${GOAT2_DATA_DIR-unset}" "\${GOAT2_HOST_PORT-unset}" "\${GOAT2_HOST_TOKEN-unset}" > '${marker}.tmp' && mv '${marker}.tmp' '${marker}'\n`,
      { mode: 0o755 },
    );
    const dataDir = join(f.root, "custom data $(touch PWNED) [QA]");
    const app = spawn("true");
    await new Promise((resolve) => app.once("exit", resolve));
    const deps = makeFakeInPlaceDeps();
    await applyVerifiedUpdateInPlace({
      ...f.request,
      processId: app.pid!,
      relaunchDataDir: dataDir,
      env: { PATH: "/usr/bin:/bin", GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "3974", GOAT2_HOST_TOKEN: "secret" },
    }, deps);
    const args = deps.spawns[0]!.args.slice(3);
    // The helper environment is the scrubbed one: GOAT2_DATA_DIR reaches the relaunch only through the arguments.
    assert.equal(await runHelper(args, { ...deps.spawns[0]!.env, GOAT2_UPDATE_HELPER_NO_EXCHANGE: "1" }), 1);
    await waitFor(() => exists(marker), "relaunch", 2000);
    assert.equal((await readFile(marker, "utf8")).trim(), dataDir + "|3974|unset");
    assert.equal(await exists(join(f.root, "PWNED")), false);
  });

  it("the real helper gives the relaunched launcher the CA path this launch saved, with none of the caller's environment", async () => {
    // systemd-run --user starts the helper without the app's environment, so the path travels as an argument.
    const f = await linuxFixture("new.tar.gz");
    const marker = join(f.root, "relaunch-ca");
    await writeFile(
      f.execPath,
      `#!/bin/sh\nprintf '%s' "\${NODE_EXTRA_CA_CERTS-unset}" > '${marker}.tmp' && mv '${marker}.tmp' '${marker}'\n`,
      { mode: 0o755 },
    );
    const ca = "/etc/corp certs/$(touch PWNED) ca.pem";
    const app = spawn("true");
    await new Promise((resolve) => app.once("exit", resolve));
    const deps = makeFakeInPlaceDeps();
    await applyVerifiedUpdateInPlace({
      ...f.request,
      processId: app.pid!,
      env: { PATH: "/usr/bin:/bin", GOAT2_PRESERVED_NODE_EXTRA_CA_CERTS: ca },
    }, deps);
    assert.equal(await runHelper(deps.spawns[0]!.args.slice(3), { PATH: "/usr/bin:/bin", GOAT2_UPDATE_HELPER_NO_EXCHANGE: "1" }), 1);
    await waitFor(() => exists(marker), "relaunch", 2000);
    assert.equal(await readFile(marker, "utf8"), ca);
    for (const bad of [undefined, "", "relative.pem", "/etc/two\nlines.pem"]) {
      assert.deepEqual(relaunchCaArgs({ GOAT2_PRESERVED_NODE_EXTRA_CA_CERTS: bad }), [], String(bad));
    }
  });

  it("stages an AppImage as an executable copy and relaunches it directly", async () => {
    const f = await linuxFixture("GOAT-2-nightly-0.2.0-x86_64.AppImage");
    const appImage = join(f.root, HOSTILE_DIR, "GOAT 2.AppImage");
    await writeFile(appImage, "old-appimage", { mode: 0o755 });
    const deps = makeFakeInPlaceDeps();
    const result = await applyVerifiedUpdateInPlace({ ...f.request, env: { APPIMAGE: appImage } }, deps);
    assert.equal(result.kind === "helper-spawned" && result.method, "linux-appimage");
    const args = deps.spawns[0]!.args;
    assert.equal(args[4], appImage);
    assert.equal((await stat(args[5]!)).mode & 0o777, 0o755);
    assert.deepEqual([args[10], args[11]], ["exec", appImage]);
    assert.equal(deps.spawns[0]!.env["APPIMAGE"], undefined, "the relaunched app does not inherit AppImage runtime vars");
  });

  it("refuses an AppImage update when not running from an AppImage", async () => {
    const f = await linuxFixture("a.AppImage");
    const deps = makeFakeInPlaceDeps();
    await assert.rejects(applyVerifiedUpdateInPlace(f.request, deps), /not running as an AppImage/);
    assert.equal(deps.spawns.length, 0);
  });

  it("swaps an unpacked tarball folder and relaunches through its wrapper", async () => {
    const f = await linuxFixture("GOAT-2-nightly-0.2.0-linux-x64.tar.gz");
    const deps = makeFakeInPlaceDeps();
    const result = await applyVerifiedUpdateInPlace(f.request, deps);
    assert.equal(result.kind === "helper-spawned" && result.method, "linux-tarball");
    const args = deps.spawns[0]!.args;
    assert.deepEqual(deps.calls[2]!.args.slice(0, 4), ["-xzf", f.downloadedFile, "--no-same-owner", "--no-same-permissions"]);
    assert.equal(args[4], f.appDir);
    assert.deepEqual([args[10], args[11]], ["exec", join(f.appDir, "goat2-desktop-nightly.sh")]);
  });

  it("hands the active data folder and a custom host port to the helper as arguments, never as helper environment (#5946)", async () => {
    const f = await linuxFixture("GOAT-2-nightly-0.2.0-linux-x64.tar.gz");
    const dataDir = join(f.root, "custom data $(touch PWNED) [QA]");
    const deps = makeFakeInPlaceDeps();
    await applyVerifiedUpdateInPlace({
      ...f.request,
      relaunchDataDir: dataDir,
      env: { PATH: "/usr/bin:/bin", GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "3974", GOAT2_HOST_TOKEN: "secret" },
    }, deps);
    const { args, env } = deps.spawns[0]!;
    assert.deepEqual(args.slice(-2), [dataDir, "3974"]);
    assert.deepEqual(Object.keys(env).filter((key) => key.startsWith("GOAT2_")), [], "the helper itself inherits no GOAT2_ variable");
  });

  it("drops a relative data folder and a host port that is not 0-65535, and normalizes the port like the app (#5946)", async () => {
    const cases = [
      ["relative/data", "65536", "", ""], ["./data", "abc", "", ""], ["", "-1", "", ""], [undefined, "1e3", "", ""],
      [undefined, "0", "", "0"], [undefined, " 03974 ", "", "3974"],
    ] as const;
    for (const [relaunchDataDir, port, wantDir, wantPort] of cases) {
      const f = await linuxFixture("GOAT-2-nightly-0.2.0-linux-x64.tar.gz");
      const deps = makeFakeInPlaceDeps();
      await applyVerifiedUpdateInPlace({
        ...f.request,
        ...(relaunchDataDir !== undefined ? { relaunchDataDir } : {}),
        env: { PATH: "/usr/bin:/bin", GOAT2_HOST_PORT: port },
      }, deps);
      assert.deepEqual(deps.spawns[0]!.args.slice(-2), [wantDir, wantPort], String(relaunchDataDir) + " " + port);
    }
  });

  it("clears group/other write bits from a tarball unpacked under umask 0002", async () => {
    const f = await linuxFixture("GOAT-2-nightly-0.2.0-linux-x64.tar.gz");
    const deps = makeFakeInPlaceDeps({ tarGroupWritable: true });
    const result = await applyVerifiedUpdateInPlace(f.request, deps);
    assert.equal(result.kind === "helper-spawned" && result.method, "linux-tarball");
    const newTmp = deps.spawns[0]!.args[6]!;
    const modes = new Map<string, number>();
    const walk = async (dir: string, rel: string): Promise<void> => {
      modes.set(rel || ".", (await lstat(dir)).mode & 0o7777);
      for (const entry of await readdir(dir, { withFileTypes: true })) {
        const full = join(dir, entry.name);
        const childRel = rel ? rel + "/" + entry.name : entry.name;
        if (entry.isDirectory()) await walk(full, childRel);
        else modes.set(childRel, (await lstat(full)).mode & 0o7777);
      }
    };
    await walk(newTmp, "");
    assert.deepEqual(Object.fromEntries(modes), {
      ".": 0o755,
      resources: 0o755,
      "resources/app.asar": 0o644,
      "goat2-desktop-nightly": 0o755,
      "goat2-desktop-nightly.sh": 0o755,
    });
  });

  for (const kind of ["absolute", "parent", "symlink"] as const) {
    it(`rejects ${kind} archive entries before extraction`, { skip: process.platform !== "linux" }, async () => {
      const f = await linuxFixture("malicious.tar.gz");
      const source = join(f.root, "source");
      await mkdir(source);
      await writeFile(join(source, "entry"), "data");
      if (kind === "symlink") {
        await symlink("../../outside", join(source, "link"));
      }
      const transform = kind === "absolute" ? "s,^entry$,/outside," : "s,^entry$,../outside,";
      const args = ["-czf", f.downloadedFile, "-C", source];
      if (kind !== "symlink") args.push("--transform", transform);
      args.push(kind === "symlink" ? "link" : "entry");
      execFileSync("tar", args);
      const fake = makeFakeInPlaceDeps();
      let extracted = false;
      const deps = { ...fake, async execFile(file: string, argv: readonly string[]) {
        if (file === "tar" && argv[0] === "-xzf") extracted = true;
        if (file === "tar" && argv[0] !== "-xzf") {
          return { stdout: execFileSync(file, argv, { encoding: "utf8" }), stderr: "" };
        }
        return fake.execFile(file, argv);
      } };
      await assert.rejects(applyVerifiedUpdateInPlace(f.request, deps));
      assert.equal(extracted, false, "unsafe archive must never be extracted");
    });
  }

  it("accepts a contained symlink in a real archive listing", { skip: process.platform !== "linux" }, async () => {
    const f = await linuxFixture("safe.tar.gz");
    const source = join(f.root, "source");
    await mkdir(source);
    await writeFile(join(source, "entry"), "data");
    await symlink("entry", join(source, "link"));
    execFileSync("tar", ["-czf", f.downloadedFile, "-C", source, "entry", "link"]);
    const fake = makeFakeInPlaceDeps();
    const deps = { ...fake, async execFile(file: string, argv: readonly string[]) {
      if (file === "tar" && argv[0] !== "-xzf") {
        return { stdout: execFileSync(file, argv, { encoding: "utf8" }), stderr: "" };
      }
      return fake.execFile(file, argv);
    } };
    assert.equal((await applyVerifiedUpdateInPlace(f.request, deps)).kind, "helper-spawned");
  });

  it("keeps the old folder when it holds anything the new release does not, at any depth", async () => {
    for (const userFile of ["my-notes.txt", "resources/my-notes.txt"]) {
      const f = await linuxFixture("u.tar.gz");
      await mkdir(join(f.appDir, "resources"), { recursive: true });
      await writeFile(join(f.appDir, userFile), "keep me");
      const deps = makeFakeInPlaceDeps();
      await applyVerifiedUpdateInPlace(f.request, deps);
      const args = deps.spawns[0]!.args;
      assert.equal(args[13], "keep", userFile);
      assert.ok(args[7]!.startsWith(f.appDir + ".previous-"), "a kept backup has a visible name");
    }
    const clean = await linuxFixture("u.tar.gz");
    await mkdir(join(clean.appDir, "resources"));
    const deps = makeFakeInPlaceDeps();
    await applyVerifiedUpdateInPlace(clean.request, deps);
    assert.equal(deps.spawns[0]!.args[13], "delete");
  });

  it("refuses a tarball for another channel or with escaping links", async () => {
    for (const options of [{ tarExeName: "goat2-desktop" }, { escapingLink: true }]) {
      const f = await linuxFixture("u.tar.gz");
      const deps = makeFakeInPlaceDeps(options);
      await assert.rejects(applyVerifiedUpdateInPlace(f.request, deps), /does not contain goat2-desktop-nightly|outside the app/);
      assert.equal(deps.spawns.length, 0);
      assert.deepEqual(await stagingDirs(f.updatesDir), []);
    }
    const dev = await linuxFixture("u.tar.gz", "electron");
    await assert.rejects(applyVerifiedUpdateInPlace(dev.request, makeFakeInPlaceDeps()), /not running from an unpacked release folder/);
  });
});

describe("staging cleanup", () => {
  it("removes old staging folders but never one whose helper is still waiting", async () => {
    const f = await macFixture();
    const old = new Date(Date.now() - 2 * 60 * 60 * 1000);
    const waiting = join(f.updatesDir, "staging-waiting");
    const orphan = join(f.updatesDir, "staging-orphan");
    const helper = await dummyApp();
    for (const dir of [waiting, orphan]) await mkdir(join(dir, "x"), { recursive: true });
    await writeFile(join(waiting, "helper.pid"), String(helper.pid));
    await writeFile(join(orphan, "helper.pid"), DEAD_PID);
    for (const dir of [waiting, orphan]) await utimes(dir, old, old);
    await applyVerifiedUpdateInPlace(f.request, makeFakeInPlaceDeps());
    assert.equal(await exists(waiting), true);
    assert.equal(await exists(orphan), false);
  });

  it("detaches a disk image still mounted inside an old staging folder before removing it, and no other image", async () => {
    const f = await macFixture();
    const old = new Date(Date.now() - 2 * 60 * 60 * 1000);
    // An attempt that ended between hdiutil attach and its detach (the app quit mid-staging).
    const orphan = join(f.updatesDir, "staging-orphan");
    await mkdir(join(orphan, "mnt"), { recursive: true });
    await mkdir(join(orphan, "x", "GOAT 2 (Nightly).app"), { recursive: true });
    await utimes(orphan, old, old);
    const downloads = join(f.root, "Downloads");
    await mkdir(join(downloads, "mnt"), { recursive: true });
    const ownDmg = join(downloads, "Someone Else.dmg");
    const deps = makeFakeInPlaceDeps({
      attached: [
        { imagePath: join(f.updatesDir, "cache", "GOAT-2-nightly-0.1.0-darwin-arm64.dmg"), mountPoint: join(orphan, "mnt") },
        { imagePath: ownDmg, mountPoint: join(downloads, "mnt") },
      ],
    });
    const orphanDisk = deps.attached[0]!.dev;
    await applyVerifiedUpdateInPlace(f.request, deps);
    const detaches = deps.calls.filter((c) => c.file === "hdiutil" && c.args[0] === "detach").map((c) => c.args.at(-1));
    assert.ok(detaches.includes(orphanDisk), "the orphaned staging image was detached");
    assert.equal(await exists(orphan), false);
    assert.deepEqual(deps.attached.map((image) => image.imagePath), [ownDmg], "a person's own disk image stays mounted");
  });

  it("keeps an old staging folder whose disk image will not detach", async () => {
    const f = await macFixture();
    const old = new Date(Date.now() - 2 * 60 * 60 * 1000);
    const orphan = join(f.updatesDir, "staging-busy");
    await mkdir(join(orphan, "mnt"), { recursive: true });
    await writeFile(join(orphan, "mnt", "on-the-volume"), "x");
    await utimes(orphan, old, old);
    const deps = makeFakeInPlaceDeps({
      attached: [{ imagePath: join(f.updatesDir, "cache", "old.dmg"), mountPoint: join(orphan, "mnt"), stuck: true }],
    });
    await applyVerifiedUpdateInPlace(f.request, deps);
    const detaches = deps.calls.filter((c) => c.file === "hdiutil" && c.args[0] === "detach").map((c) => c.args.slice(1, -1));
    assert.deepEqual(detaches.slice(0, 2), [[], ["-force"]], "a plain detach, then a forced one");
    assert.equal(await exists(join(orphan, "mnt", "on-the-volume")), true, "nothing is deleted through a mounted volume");
  });
});

describe("swap helper script (real /bin/sh)", () => {
  it("strips host runtime variables from the helper environment", () => {
    const env = helperEnvironment({ PATH: "/bin", HOME: "/h", GOAT2_HOST_TOKEN: "s", GOAT_X: "1", T3CODE_A: "1", ELECTRON_RUN_AS_NODE: "1", APPIMAGE: "/a" });
    assert.deepEqual(env, { PATH: "/bin", HOME: "/h" });
  });

  it("macOS end to end: waits for the app to exit, swaps GOAT 2 (Nightly).app atomically, and relaunches it with open", async () => {
    const f = await macFixture();
    const stub = await stubBin(f.root);
    const app = await dummyApp();
    const fakes = makeFakeInPlaceDeps();
    const result = await applyVerifiedUpdateInPlace(
      { ...f.request, processId: app.pid!, env: { PATH: stub.dir + ":/usr/bin:/bin", GOAT2_HOST_TOKEN: "secret" } },
      { execFile: fakes.execFile, spawnDetached: createNodeInPlaceUpdateDeps().spawnDetached },
    );
    assert.equal(result.kind, "helper-spawned");
    const log = join(f.updatesDir, "install-helper.log");
    await waitFor(async () => (await readFile(log, "utf8").catch(() => "")).includes("waiting for pid"), "helper start");
    // The app is still running: nothing has moved yet.
    assert.equal(await readFile(join(f.target, "Contents", "MacOS", "GOAT 2"), "utf8"), "old-binary");
    assert.equal(await exists(stub.openLog), false);
    app.kill("SIGTERM");
    await waitFor(() => exists(stub.openLog), "relaunch");
    assert.deepEqual((await readFile(stub.openLog, "utf8")).split("\n").filter(Boolean), ["-n", f.target]);
    assert.equal(await readFile(join(f.target, "Contents", "MacOS", "GOAT 2"), "utf8"), "new-binary");
    assert.deepEqual((await readdir(f.appsDir)).sort(), [APP_NAME]);
    assert.deepEqual(await stagingDirs(f.updatesDir), []);
    assert.equal(await exists(join(f.root, "PWNED")), false);
    assert.equal(await exists(join(process.cwd(), "PWNED")), false);
    assert.match(await readFile(log, "utf8"), /update installed; relaunching/);
  });

  it("macOS end to end, automatic install: relaunches in the background with the one-shot flag", async () => {
    const f = await macFixture();
    const stub = await stubBin(f.root);
    const app = await dummyApp();
    const fakes = makeFakeInPlaceDeps();
    const result = await applyVerifiedUpdateInPlace(
      { ...f.request, processId: app.pid!, relaunchInBackground: true, beforeHandoff: () => true, env: { PATH: stub.dir + ":/usr/bin:/bin" } },
      { execFile: fakes.execFile, spawnDetached: createNodeInPlaceUpdateDeps().spawnDetached },
    );
    assert.equal(result.kind, "helper-spawned");
    const log = join(f.updatesDir, "install-helper.log");
    await waitFor(async () => (await readFile(log, "utf8").catch(() => "")).includes("waiting for pid"), "helper start");
    app.kill("SIGTERM");
    await waitFor(() => exists(stub.openLog), "relaunch");
    assert.deepEqual((await readFile(stub.openLog, "utf8")).split("\n").filter(Boolean), ["-n", "-g", f.target, "--args", BACKGROUND_RELAUNCH_FLAG]);
    assert.equal(await readFile(join(f.target, "Contents", "MacOS", "GOAT 2"), "utf8"), "new-binary");
  });

  it("macOS end to end: open relaunches the new app on the custom data folder and host port (#5946)", async () => {
    const f = await macFixture();
    const envLog = join(f.root, "open-env.log");
    const stub = await stubBin(f.root, {
      open: '#!/bin/sh\nprintf "%s|%s|%s\\n" "${GOAT2_DATA_DIR-unset}" "${GOAT2_HOST_PORT-unset}" "${GOAT2_HOST_TOKEN-unset}" > ' + "'" + envLog + ".tmp' && mv '" + envLog + ".tmp' '" + envLog + "'\n",
    });
    const dataDir = join(f.root, "custom data $(touch PWNED) [QA]");
    const app = await dummyApp();
    const fakes = makeFakeInPlaceDeps();
    await applyVerifiedUpdateInPlace(
      {
        ...f.request,
        processId: app.pid!,
        relaunchDataDir: dataDir,
        env: { PATH: stub.dir + ":/usr/bin:/bin", GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "3974", GOAT2_HOST_TOKEN: "secret" },
      },
      { execFile: fakes.execFile, spawnDetached: createNodeInPlaceUpdateDeps().spawnDetached },
    );
    await waitFor(async () => (await readFile(join(f.updatesDir, "install-helper.log"), "utf8").catch(() => "")).includes("waiting for pid"), "helper start");
    app.kill("SIGTERM");
    await waitFor(() => exists(envLog), "relaunch");
    assert.equal((await readFile(envLog, "utf8")).trim(), dataDir + "|3974|unset");
    assert.equal(await readFile(join(f.target, "Contents", "MacOS", "GOAT 2"), "utf8"), "new-binary");
    assert.equal(await exists(join(f.root, "PWNED")), false);
  });

  it("Linux AppImage end to end: swaps the file and execs the new AppImage", async () => {
    const root = await tempRoot();
    const dir = join(root, HOSTILE_DIR);
    await mkdir(dir, { recursive: true });
    const appImage = join(dir, "GOAT 2 (Nightly).AppImage");
    const marker = join(root, "relaunched");
    await writeFile(appImage, "#!/bin/sh\necho old > '" + marker + "'\n", { mode: 0o755 });
    const updatesDir = join(root, "updates");
    await mkdir(join(updatesDir, "cache"), { recursive: true });
    const downloadedFile = join(updatesDir, "cache", "new.AppImage");
    await writeFile(downloadedFile, "#!/bin/sh\necho new > '" + marker + "'\n");
    const app = await dummyApp();
    await applyVerifiedUpdateInPlace(
      { platform: "linux", downloadedFile, updatesDir, processId: app.pid!, isPackaged: true, execPath: "/x", env: { PATH: "/usr/bin:/bin", APPIMAGE: appImage } },
      createNodeInPlaceUpdateDeps(),
    );
    await waitFor(async () => (await readFile(join(updatesDir, "install-helper.log"), "utf8").catch(() => "")).includes("waiting for pid"), "helper start");
    app.kill("SIGTERM");
    await waitFor(() => exists(marker), "relaunch");
    assert.equal((await readFile(marker, "utf8")).trim(), "new");
    assert.equal((await stat(appImage)).mode & 0o777, 0o755);
    assert.deepEqual(await readdir(dir), ["GOAT 2 (Nightly).AppImage"]);
  });

  async function helperFixture() {
    const root = await tempRoot();
    const parent = join(root, HOSTILE_DIR);
    const target = join(parent, APP_NAME);
    const staging = join(root, "updates", "staging-abc");
    const staged = join(staging, "x", APP_NAME);
    await mkdir(target, { recursive: true });
    await mkdir(staged, { recursive: true });
    await chmod(staged, 0o755);
    await writeFile(join(target, "v"), "old");
    await writeFile(join(staged, "v"), "new");
    await chmod(join(staged, "v"), 0o644);
    const log = join(root, "helper.log");
    const paths = { newTmp: join(parent, "." + APP_NAME + ".goat2-update-new-t"), backup: join(parent, "." + APP_NAME + ".goat2-update-old-t") };
    return { root, parent, target, staging, staged, log, ...paths };
  }

  it("without an atomic exchange a folder app stays as it is and relaunches (never two renames)", async () => {
    const f = await helperFixture();
    const stub = await stubBin(f.root);
    const exited = spawn("true");
    await new Promise((r) => exited.once("exit", r));
    const code = await runHelper(
      [String(exited.pid), f.target, f.staged, f.newTmp, f.backup, f.staging, f.log, "open", f.target, "5", "delete"],
      { PATH: stub.dir + ":/usr/bin:/bin", GOAT2_UPDATE_HELPER_NO_EXCHANGE: "1" },
    );
    assert.equal(code, 1);
    assert.equal(await readFile(join(f.target, "v"), "utf8"), "old");
    assert.deepEqual(await readdir(f.parent), [APP_NAME], "neither the update nor a backup is left beside it");
    assert.equal(await exists(f.staging), false);
    assert.deepEqual((await readFile(stub.openLog, "utf8")).split("\n").filter(Boolean), ["-n", f.target]);
    assert.match(await readFile(f.log, "utf8"), /no atomic exchange for this app folder; installed app left unchanged/);
  });

  // AppImage updates run only on Linux (selectMethod), and this branch uses GNU mv -T, which BSD mv lacks.
  it("without an atomic exchange a single-file app (AppImage) is replaced by one rename", { skip: process.platform !== "linux" }, async () => {
    const root = await tempRoot();
    const target = join(root, "GOAT.AppImage");
    const newTmp = join(root, ".GOAT.AppImage.goat2-update-new-t");
    await writeFile(target, "old");
    await writeFile(newTmp, "new");
    await chmod(newTmp, 0o755);
    const stub = await stubBin(root);
    const staging = join(root, "staging-x");
    await mkdir(staging);
    const code = await runHelper(
      [DEAD_PID, target, newTmp, newTmp, join(root, ".GOAT.AppImage.goat2-update-old-t"), staging, join(root, "log"), "exec", "/bin/true", "1", "delete"],
      { PATH: stub.dir + ":/usr/bin:/bin", GOAT2_UPDATE_HELPER_NO_EXCHANGE: "1" },
    );
    assert.equal(code, 0);
    assert.equal(await readFile(target, "utf8"), "new");
    assert.deepEqual(await readdir(root), ["GOAT.AppImage", "log", "stub bin"].sort());
    assert.match(await readFile(join(root, "log"), "utf8"), /update renamed into place/);
  });

  it("keeps a backup that may hold user files after a successful swap", async () => {
    const f = await helperFixture();
    const stub = await stubBin(f.root);
    const code = await runHelper(
      [DEAD_PID, f.target, f.staged, f.newTmp, f.backup, f.staging, f.log, "open", f.target, "1", "keep"],
      { PATH: stub.dir + ":/usr/bin:/bin" },
    );
    assert.equal(code, 0);
    assert.equal(await readFile(join(f.target, "v"), "utf8"), "new");
    assert.equal(await readFile(join(f.backup, "v"), "utf8"), "old");
  });

  it("relaunches the old app in the background when only the host times out", async () => {
    const f = await helperFixture();
    const stub = await stubBin(f.root);
    const app = spawn("true");
    await new Promise((resolve) => app.once("exit", resolve));
    const host = await dummyApp();
    const code = await runHelper(
      [String(app.pid), f.target, f.staged, f.newTmp, f.backup, f.staging, f.log, "open", f.target, "1", "delete", "background", "", String(host.pid)],
      { PATH: stub.dir + ":/usr/bin:/bin" },
    );
    assert.equal(code, 1);
    assert.equal(await readFile(join(f.target, "v"), "utf8"), "old");
    assert.equal(await exists(f.staging), false);
    assert.equal(await exists(stub.openLog), true, "old app relaunched after host timeout");
    assert.deepEqual((await readFile(stub.openLog, "utf8")).split("\n").filter(Boolean), ["-n", "-g", f.target, "--args", BACKGROUND_RELAUNCH_FLAG]);
  });

  it("leaves the installed app alone when the app never exits", async () => {
    const f = await helperFixture();
    const stub = await stubBin(f.root);
    const app = await dummyApp();
    const code = await runHelper(
      [String(app.pid), f.target, f.staged, f.newTmp, f.backup, f.staging, f.log, "open", f.target, "1", "delete"],
      { PATH: stub.dir + ":/usr/bin:/bin" },
    );
    assert.equal(code, 1);
    assert.equal(await readFile(join(f.target, "v"), "utf8"), "old");
    assert.equal(await exists(stub.openLog), false, "no second instance while the first still runs");
    assert.match(await readFile(f.log, "utf8"), /did not exit within 1 s/);
  });

  it("refuses to swap through a target that became a symlink", async () => {
    const f = await helperFixture();
    const stub = await stubBin(f.root);
    const elsewhere = join(f.root, "elsewhere.app");
    await mkdir(elsewhere);
    await rm(f.target, { recursive: true });
    await symlink(elsewhere, f.target);
    const code = await runHelper(
      [DEAD_PID, f.target, f.staged, f.newTmp, f.backup, f.staging, f.log, "open", f.target, "1", "delete"],
      { PATH: stub.dir + ":/usr/bin:/bin" },
    );
    assert.equal(code, 1);
    assert.equal((await lstat(f.target)).isSymbolicLink(), true);
    assert.deepEqual(await readdir(elsewhere), []);
  });
  it("pre-staged beside the app: swaps with an atomic exchange where the OS has one, leaving nothing beside it", async () => {
    const f = await helperFixture();
    await rename(f.staged, f.newTmp);
    const stub = await stubBin(f.root);
    const code = await runHelper(
      [DEAD_PID, f.target, f.newTmp, f.newTmp, f.backup, f.staging, f.log, "open", f.target, "1", "delete", "foreground", join(f.staging, "cancel")],
      { PATH: stub.dir + ":/usr/bin:/bin" },
    );
    assert.equal(code, 0);
    assert.equal(await readFile(join(f.target, "v"), "utf8"), "new");
    assert.deepEqual(await readdir(f.parent), [APP_NAME]);
    const exchanged = /update swapped in atomically/.test(await readFile(f.log, "utf8"));
    // Linux runs it through mv --exchange or python3's renameat2; the check names which one this machine lacked.
    const available = execFileSync("/bin/sh", ["-c", "mv --help 2>/dev/null | grep -q -e --exchange || command -v python3 >/dev/null && echo yes || echo no"], { encoding: "utf8" }).trim();
    assert.equal(exchanged, available === "yes", "the atomic exchange is used exactly when this machine has one");
  });

  it("a quit cancelled after the hand-off: the waiting helper gives up, discards the staged update and leaves the app", async () => {
    const f = await helperFixture();
    await rename(f.staged, f.newTmp);
    const stub = await stubBin(f.root);
    const app = await dummyApp();
    const cancel = join(f.staging, "cancel");
    const done = runHelper(
      [String(app.pid), f.target, f.newTmp, f.newTmp, f.backup, f.staging, f.log, "open", f.target, "0", "delete", "foreground", cancel],
      { PATH: stub.dir + ":/usr/bin:/bin" },
    );
    await waitFor(async () => (await readFile(f.log, "utf8").catch(() => "")).includes("waiting for pid"), "helper start");
    await writeFile(cancel, "");
    assert.equal(await done, 0);
    app.kill("SIGTERM");
    assert.equal(await readFile(join(f.target, "v"), "utf8"), "old");
    assert.deepEqual(await readdir(f.parent), [APP_NAME], "the staged update beside the app is gone");
    assert.equal(await exists(f.staging), false);
    assert.equal(await exists(stub.openLog), false, "no second instance of the app that keeps running");
    assert.match(await readFile(f.log, "utf8"), /update cancelled/);
  });

  it("waits a bounded time even when no limit is asked for (a quit that never comes)", async () => {
    const f = await helperFixture();
    await rename(f.staged, f.newTmp);
    const stub = await stubBin(f.root);
    const app = await dummyApp();
    const code = await runHelper(
      [String(app.pid), f.target, f.newTmp, f.newTmp, f.backup, f.staging, f.log, "open", f.target, "0", "delete"],
      { PATH: stub.dir + ":/usr/bin:/bin", GOAT2_UPDATE_HELPER_MAX_WAIT_S: "1" },
    );
    app.kill("SIGTERM");
    assert.equal(code, 1);
    assert.equal(await readFile(join(f.target, "v"), "utf8"), "old");
    assert.deepEqual(await readdir(f.parent), [APP_NAME]);
    assert.match(await readFile(f.log, "utf8"), /did not exit within 1 s/);
  });
});
