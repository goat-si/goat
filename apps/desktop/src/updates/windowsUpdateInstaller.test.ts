import assert from "node:assert/strict";
import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import {
  buildWindowsHelperArgs,
  assertDefaultInstallFolder,
  clampWindowsWaitSeconds,
  resolveWindowsInstallIdentity,
  resolveWindowsPowerShell,
  startWindowsUpdateInstall,
  WINDOWS_HELPER_SCRIPT_FILENAME,
  WINDOWS_INSTALL_HELPER_SCRIPT,
  type WindowsInstallDeps,
  type WindowsInstallRequest,
} from "./windowsUpdateInstaller.ts";

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => {
  while (cleanups.length > 0) await cleanups.pop()?.();
});

const NIGHTLY_DIR = "C:\\Users\\Jane Doe (Work)\\AppData\\Local\\Programs\\GOAT 2 (Nightly)";
const NIGHTLY_EXE = NIGHTLY_DIR + "\\GOAT 2 (Nightly).exe";

async function updatesDir(): Promise<string> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-win-update-"));
  cleanups.push(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

function valueAfter(args: readonly string[], flag: string): string {
  const index = args.indexOf(flag);
  assert.ok(index >= 0 && index + 1 < args.length, "missing " + flag);
  return args[index + 1] as string;
}

interface FakeHelper extends WindowsInstallDeps {
  readonly spawns: Array<{ file: string; args: readonly string[]; env: NodeJS.ProcessEnv }>;
  readonly kills: number[];
}

/** A fake runner standing in for powershell.exe: it can write the ready marker the way the script does. */
function fakeHelper(behavior: "ready" | "silent" | "stale-marker" | "spawn-fails", pid = 4711): FakeHelper {
  const spawns: FakeHelper["spawns"] = [];
  const kills: number[] = [];
  return {
    spawns,
    kills,
    async spawnDetached(file, args, env) {
      if (behavior === "spawn-fails") throw new Error("spawn EACCES");
      spawns.push({ file, args: [...args], env });
      const readyPath = valueAfter(args, "-ReadyPath");
      if (behavior === "ready") await writeFile(readyPath, String(pid));
      if (behavior === "stale-marker") await writeFile(readyPath, "999");
      return pid;
    },
    killProcess(killed) {
      kills.push(killed);
    },
  };
}

async function request(overrides: Partial<WindowsInstallRequest> = {}): Promise<WindowsInstallRequest> {
  const dir = overrides.updatesDir ?? (await updatesDir());
  return {
    setupPath: join(dir, "cache", "GOAT-2-nightly-0.2.0-abc1234-win-x64-setup.exe"),
    updatesDir: dir,
    processId: 1200,
    hostProcessId: 1300,
    execPath: NIGHTLY_EXE,
    bundleId: "si.goat.goat2.nightly",
    env: { SystemRoot: "C:\\Windows", PATH: "C:\\Windows\\System32", LOCALAPPDATA: "C:\\Users\\Jane Doe (Work)\\AppData\\Local" },
    readyTimeoutMs: 400,
    ...overrides,
  };
}

describe("buildWindowsHelperArgs", () => {
  it("passes every path as its own argument, spaces and parens included", () => {
    const identity = resolveWindowsInstallIdentity("si.goat.goat2.nightly", NIGHTLY_EXE);
    const setup = "C:\\Users\\Jane Doe (Work)\\AppData\\Roaming\\GOAT 2 (Nightly)\\updates\\cache\\setup (1).exe";
    const args = buildWindowsHelperArgs({
      scriptPath: "C:\\Users\\Jane Doe (Work)\\updates\\install-helper.ps1",
      setupPath: setup,
      waitPids: [1200, 1300, 1200, 0, -5, 1.5],
      identity,
      currentExe: NIGHTLY_EXE,
      logPath: "C:\\u d\\install-helper.log",
      readyPath: "C:\\u d\\x.ready",
      lockPath: "C:\\u d\\install-helper.lock",
      waitSeconds: 300,
    });
    // -File binds the rest as literal parameter values; -Command would evaluate "(Nightly)" as code.
    assert.equal(args.includes("-Command"), false);
    assert.equal(valueAfter(args, "-File"), "C:\\Users\\Jane Doe (Work)\\updates\\install-helper.ps1");
    assert.equal(valueAfter(args, "-SetupPath"), setup);
    assert.equal(valueAfter(args, "-ExeName"), "GOAT 2 (Nightly).exe");
    assert.equal(valueAfter(args, "-AppName"), "GOAT 2 (Nightly)");
    assert.equal(valueAfter(args, "-RegKey"), "GOAT2Nightly");
    assert.equal(valueAfter(args, "-CurrentExe"), NIGHTLY_EXE);
    assert.equal(valueAfter(args, "-WaitPids"), "1200,1300");
    assert.equal(valueAfter(args, "-TimeoutSeconds"), "300");
    // Flags and values alternate after -File: no value was split or glued to another.
    const params = args.slice(args.indexOf("-File") + 2);
    assert.equal(params.length % 2, 0);
    for (let i = 0; i < params.length; i += 2) assert.match(params[i] as string, /^-[A-Za-z]+$/u);
  });

  it("refuses to start without a process to wait for", () => {
    const identity = resolveWindowsInstallIdentity("si.goat.goat2", "C:\\x\\GOAT 2.exe");
    assert.throws(
      () =>
        buildWindowsHelperArgs({
          scriptPath: "s",
          setupPath: "p",
          waitPids: [0],
          identity,
          currentExe: "c",
          logPath: "l",
          readyPath: "r",
          lockPath: "k",
          waitSeconds: 300,
        }),
      UpdateDiagnostic,
    );
  });
});

describe("Windows install identity, PowerShell path and wait bounds", () => {
  it("maps channels to the NSIS app name, exe and uninstall key", () => {
    assert.deepEqual(resolveWindowsInstallIdentity("si.goat.goat2.nightly", "C:\\any\\electron.exe"), {
      appName: "GOAT 2 (Nightly)",
      exeName: "GOAT 2 (Nightly).exe",
      regKey: "GOAT2Nightly",
    });
    assert.deepEqual(resolveWindowsInstallIdentity("si.goat.goat2", "C:\\any\\electron.exe"), {
      appName: "GOAT 2",
      exeName: "GOAT 2.exe",
      regKey: "GOAT2",
    });
    assert.equal(resolveWindowsInstallIdentity(undefined, NIGHTLY_EXE).regKey, "GOAT2Nightly");
    assert.equal(resolveWindowsInstallIdentity(undefined, "D:\\Apps\\goat 2.EXE").regKey, "GOAT2");
    assert.throws(() => resolveWindowsInstallIdentity("si.goat.goat2.dev", NIGHTLY_EXE), /not running from an installed Windows release/u);
    assert.throws(() => resolveWindowsInstallIdentity(undefined, "C:\\dev\\electron.exe"), /not running from an installed Windows release/u);
  });

  it("runs powershell.exe by absolute path from SystemRoot", () => {
    assert.equal(resolveWindowsPowerShell({ SystemRoot: "D:\\WINNT" }), "D:\\WINNT\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    assert.equal(resolveWindowsPowerShell({}), "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    assert.equal(resolveWindowsPowerShell({ SystemRoot: "relative\\dir" }), "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    assert.equal(resolveWindowsPowerShell({ SystemRoot: "C:\\x\" -Command evil" }), "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
  });

  it("waits at least 120 s for GOAT to quit, 300 s by default, at most an hour", () => {
    assert.equal(clampWindowsWaitSeconds(undefined), 300);
    assert.equal(clampWindowsWaitSeconds(0), 300);
    assert.equal(clampWindowsWaitSeconds(30), 120);
    assert.equal(clampWindowsWaitSeconds(600), 600);
    assert.equal(clampWindowsWaitSeconds(99_999), 3600);
  });
});

describe("startWindowsUpdateInstall", () => {
  it("resolves only after the helper wrote its ready marker, then removes the marker", async () => {
    const req = await request();
    const helper = fakeHelper("ready");
    const started = await startWindowsUpdateInstall(req, helper);
    assert.equal(started.helperPid, 4711);
    assert.equal(helper.spawns.length, 1);
    const spawn = helper.spawns[0]!;
    assert.equal(spawn.file, "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    assert.equal(valueAfter(spawn.args, "-WaitPids"), "1200,1300");
    assert.equal(valueAfter(spawn.args, "-SetupPath"), req.setupPath);
    assert.equal(valueAfter(spawn.args, "-LogPath"), join(req.updatesDir, "install-helper.log"));
    assert.equal(spawn.env, req.env);
    assert.deepEqual(helper.kills, []);
    // The script on disk is the constant, as UTF-8 with BOM and CRLF line ends for Windows PowerShell 5.1.
    const script = await readFile(join(req.updatesDir, WINDOWS_HELPER_SCRIPT_FILENAME), "utf8");
    assert.equal(script, "\uFEFF" + WINDOWS_INSTALL_HELPER_SCRIPT.replaceAll("\n", "\r\n"));
    assert.equal(valueAfter(spawn.args, "-File"), join(req.updatesDir, WINDOWS_HELPER_SCRIPT_FILENAME));
    assert.deepEqual((await readdir(req.updatesDir)).filter((name) => name.endsWith(".ready")), []);
  });

  it("waits only for the app when it owns no host", async () => {
    const helper = fakeHelper("ready");
    await startWindowsUpdateInstall(await request({ hostProcessId: null }), helper);
    assert.equal(valueAfter(helper.spawns[0]!.args, "-WaitPids"), "1200");
  });

  it("ends a helper that never proves it started and refuses, so GOAT does not quit", async () => {
    const helper = fakeHelper("silent");
    await assert.rejects(startWindowsUpdateInstall(await request(), helper), /update helper did not start/u);
    assert.deepEqual(helper.kills, [4711]);
  });

  it("does not take a marker written by another process for this helper's", async () => {
    const helper = fakeHelper("stale-marker");
    await assert.rejects(startWindowsUpdateInstall(await request(), helper), /update helper did not start/u);
    assert.deepEqual(helper.kills, [4711]);
  });

  it("reports a helper that cannot be spawned", async () => {
    const helper = fakeHelper("spawn-fails");
    await assert.rejects(startWindowsUpdateInstall(await request(), helper), /could not start the update helper: spawn EACCES/u);
    assert.deepEqual(helper.kills, []);
  });

  it("refuses before anything starts when GOAT is not in its default folder (the installer cannot swap a /D= folder)", async () => {
    const helper = fakeHelper("ready");
    await assert.rejects(
      startWindowsUpdateInstall(await request({ execPath: "D:\\Tools\\GOAT 2 (Nightly)\\GOAT 2 (Nightly).exe" }), helper),
      /installed in D:\\Tools\\GOAT 2 \(Nightly\), not in its default folder/u,
    );
    await assert.rejects(
      startWindowsUpdateInstall(await request({ env: { SystemRoot: "C:\\Windows" } }), helper),
      /not in its default folder/u,
    );
    assert.equal(helper.spawns.length, 0);
    const identity = resolveWindowsInstallIdentity("si.goat.goat2.nightly", NIGHTLY_EXE);
    // Windows paths compare without regard to case or a trailing separator.
    assertDefaultInstallFolder(NIGHTLY_EXE.toUpperCase(), identity, { LOCALAPPDATA: "c:\\users\\jane doe (work)\\appdata\\local\\" });
  });

  it("refuses anything but the .exe installer and a build that is not an installed release", async () => {
    const helper = fakeHelper("ready");
    await assert.rejects(startWindowsUpdateInstall(await request({ setupPath: "C:\\x\\GOAT.msi" }), helper), /not an \.exe installer/u);
    await assert.rejects(
      startWindowsUpdateInstall(await request({ bundleId: "si.goat.goat2.dev" }), helper),
      /not running from an installed Windows release/u,
    );
    assert.equal(helper.spawns.length, 0);
  });
});

describe("WINDOWS_INSTALL_HELPER_SCRIPT", () => {
  it("never evaluates its inputs as code", () => {
    assert.doesNotMatch(WINDOWS_INSTALL_HELPER_SCRIPT, /Invoke-Expression|\biex\b|-Command|cmd(\.exe)?\s+\/c/iu);
    // Path checks never treat brackets in a folder name as wildcards.
    assert.doesNotMatch(WINDOWS_INSTALL_HELPER_SCRIPT, /Test-Path\s+(?!-LiteralPath)/u);
    assert.doesNotMatch(WINDOWS_INSTALL_HELPER_SCRIPT, /Get-ItemProperty\s+(?!-LiteralPath)/u);
  });
});

