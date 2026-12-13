import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import {
  buildWindowsHelperArgs,
  assertDefaultInstallFolder,
  clampWindowsWaitSeconds,
  inspectWindowsUpdateFolder,
  parseWindowsLauncherLine,
  quoteWindowsArguments,
  readWindowsInstallResult,
  resolveWindowsInstallIdentity,
  resolveWindowsPowerShell,
  startIndependentWindowsHelper,
  startWindowsUpdateInstall,
  WINDOWS_HELPER_RESULT_FILENAME,
  WINDOWS_HELPER_LAUNCHER_SCRIPT,
  WINDOWS_HELPER_SPAWNER_SOURCE,
  WINDOWS_INSTALL_HELPER_SCRIPT,
  WINDOWS_UPDATE_FOLDER_MARKER,
  WINDOWS_UPDATE_FOLDER_MARKER_TEXT,
  type WindowsInstallDeps,
  type WindowsInstallRequest,
  type WindowsUpdateFolderState,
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
  readonly spawns: Array<{ file: string; args: readonly string[]; env: NodeJS.ProcessEnv; script: string }>;
  readonly kills: number[];
}

/** A fake runner standing in for powershell.exe: it can write the ready marker the way the script does. */
function fakeHelper(behavior: "ready" | "silent" | "stale-marker" | "spawn-fails" | "busy", pid = 4711): FakeHelper {
  const spawns: FakeHelper["spawns"] = [];
  const kills: number[] = [];
  return {
    spawns,
    kills,
    isHelperLockHeld: async () => false,
    async spawnDetached(file, args, env) {
      if (behavior === "spawn-fails") throw new Error("spawn EACCES");
      // What PowerShell parses: the script file as it is when the helper starts.
      spawns.push({ file, args: [...args], env, script: await readFile(valueAfter(args, "-File"), "utf8") });
      const readyPath = valueAfter(args, "-ReadyPath");
      if (behavior === "ready") await writeFile(readyPath, String(pid));
      if (behavior === "stale-marker") await writeFile(readyPath, "999");
      if (behavior === "busy") await writeFile(readyPath, "busy " + String(pid));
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
    expectedSetupSha256: "a".repeat(64),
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
      expectedSetupSha256: "a".repeat(64),
      waitPids: [1200, 1300, 1200, 0, -5, 1.5],
      identity,
      currentExe: NIGHTLY_EXE,
      logPath: "C:\\u d\\install-helper.log",
      readyPath: "C:\\u d\\x.ready",
      lockPath: "C:\\u d\\install-helper.lock",
      resultPath: "C:\\u d\\install-helper-result.json",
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
    assert.equal(valueAfter(args, "-ResultPath"), "C:\\u d\\install-helper-result.json");
    // Flags and values alternate after -File: no value was split or glued to another.
    const params = args.slice(args.indexOf("-File") + 2);
    assert.equal(params.length % 2, 0);
    for (let i = 0; i < params.length; i += 2) assert.match(params[i] as string, /^-[A-Za-z0-9]+$/u);
  });

  it("refuses to start without a process to wait for", () => {
    const identity = resolveWindowsInstallIdentity("si.goat.goat2", "C:\\x\\GOAT 2.exe");
    assert.throws(
      () =>
        buildWindowsHelperArgs({
          scriptPath: "s",
          expectedSetupSha256: "a".repeat(64),
          setupPath: "p",
          waitPids: [0],
          identity,
          currentExe: "c",
          logPath: "l",
          readyPath: "r",
          lockPath: "k",
          resultPath: "x",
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

describe("post-quit setup integrity", () => {
  it("passes the prepared digest and checks it through a write-locked handle held until the installer starts", async () => {
    const digest = "a".repeat(64);
    const helper = fakeHelper("ready");
    await startWindowsUpdateInstall(await request({ expectedSetupSha256: digest }), helper);
    assert.equal(valueAfter(helper.spawns[0]!.args, "-ExpectedSetupSha256"), digest);
    const script = helper.spawns[0]!.script;
    // Hashing by path and then starting the file by path leaves a window to swap it: the hash is read from a handle
    // that denies writes, deletes and renames, opened after the lock probes and closed only once the installer runs.
    assert.equal(script.includes("Get-FileHash -LiteralPath $SetupPath"), false);
    const open = script.indexOf("[System.IO.File]::Open($SetupPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)");
    const lastProbe = script.lastIndexOf("Wait-FileShareProbe ([IO.Path]::Combine($installDir");
    const run = script.indexOf("$info.FileName = $SetupPath");
    const started = script.indexOf("$installer = [System.Diagnostics.Process]::Start($info)");
    const released = script.indexOf("$setupLock.Dispose()", started);
    assert.ok(open > lastProbe && lastProbe > 0, "the installer is hashed after the lock probes");
    assert.ok(open < run && started > run && released > started, "the handle stays open until the installer started");
    assert.match(script, /\$setupHash -ne \$ExpectedSetupSha256/);
    assert.match(script, /Start-Previous[\s\S]*exit 8/);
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
    assert.equal(spawn.script, "\uFEFF" + WINDOWS_INSTALL_HELPER_SCRIPT.replaceAll("\n", "\r\n"));
    // #4764: this start's own script, removed once the helper answered (PowerShell parsed it by then).
    assert.match(valueAfter(spawn.args, "-File"), /[\\/]install-helper-[0-9a-f]{12}\.ps1$/u);
    assert.equal(valueAfter(spawn.args, "-Activation"), "foreground");
    assert.deepEqual((await readdir(req.updatesDir)).filter((name) => name.endsWith(".ready") || name.endsWith(".ps1")), []);
  });

  it("#4764: two starts never share or rewrite a helper script", async () => {
    const dir = await updatesDir();
    const first = fakeHelper("ready", 11);
    const second = fakeHelper("ready", 12);
    await Promise.all([
      startWindowsUpdateInstall(await request({ updatesDir: dir }), first),
      startWindowsUpdateInstall(await request({ updatesDir: dir }), second),
    ]);
    const scripts = [valueAfter(first.spawns[0]!.args, "-File"), valueAfter(second.spawns[0]!.args, "-File")];
    assert.notEqual(scripts[0], scripts[1]);
    for (const helper of [first, second]) assert.equal(helper.spawns[0]!.script, "\uFEFF" + WINDOWS_INSTALL_HELPER_SCRIPT.replaceAll("\n", "\r\n"));
  });

  it("#4764: refuses before anything starts while another helper holds the lock, so GOAT does not quit", async () => {
    const req = await request();
    const checked: string[] = [];
    const helper: FakeHelper = {
      ...fakeHelper("ready"),
      isHelperLockHeld: async (lockPath) => {
        checked.push(lockPath);
        return true;
      },
    };
    await assert.rejects(startWindowsUpdateInstall(req, helper), /another update is already being installed/u);
    assert.deepEqual(checked, [join(req.updatesDir, "install-helper.lock")]);
    assert.equal(helper.spawns.length, 0);
  });

  it("#4764: a helper that finds the lock taken answers busy at once; GOAT stays open and removes the script", async () => {
    // A helper GOAT did not see answer would end in "did not start" after the ready timeout instead.
    const req = await request();
    const helper = fakeHelper("busy");
    await assert.rejects(startWindowsUpdateInstall(req, helper), /another update is already being installed/u);
    assert.deepEqual(helper.kills, [], "the busy helper exits on its own");
    assert.deepEqual((await readdir(req.updatesDir)).filter((name) => name.endsWith(".ready") || name.endsWith(".ps1")), []);
  });

  it("#4764: an automatic install relaunches the new version in the background", async () => {
    const helper = fakeHelper("ready");
    await startWindowsUpdateInstall(await request({ relaunchInBackground: true }), helper);
    assert.equal(valueAfter(helper.spawns[0]!.args, "-Activation"), "background");
    assert.match(WINDOWS_INSTALL_HELPER_SCRIPT, /if \(\$Activation -eq 'background'\) \{ \$info\.Arguments = '--goat2-background-relaunch' \}/u);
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

  it("#4764: an 8.3 LOCALAPPDATA matches the long install path", () => {
    const identity = resolveWindowsInstallIdentity("si.goat.goat2.nightly", NIGHTLY_EXE);
    const short = "C:\\Users\\JANEDO~1\\AppData\\Local";
    const probes = {
      realpath: (path: string) => {
        if (!path.startsWith(short)) return path;
        return "C:\\Users\\Jane Doe (Work)\\AppData\\Local" + path.slice(short.length);
      },
      exists: () => true,
    };
    assert.throws(() => assertDefaultInstallFolder(NIGHTLY_EXE, identity, { LOCALAPPDATA: short }, { realpath: (p) => p, exists: () => true }), /not in its default folder/u);
    assert.deepEqual(assertDefaultInstallFolder(NIGHTLY_EXE, identity, { LOCALAPPDATA: short }, probes), { defaultDir: NIGHTLY_DIR, recovering: false });
  });

  it("#4764: hands the helper GOAT's own path in long form, so it matches the InstallLocation NSIS wrote", async () => {
    const shortExe = "C:\\Users\\JANEDO~1\\AppData\\Local\\Programs\\GOAT2(~1\\GOAT2(~1.EXE";
    const probes = { realpath: (path: string) => (path === shortExe ? NIGHTLY_EXE : path === "C:\\Users\\JANEDO~1\\AppData\\Local\\Programs\\GOAT2(~1" ? NIGHTLY_DIR : path), exists: () => true };
    const helper: FakeHelper = { ...fakeHelper("ready"), paths: probes };
    await startWindowsUpdateInstall(await request({ execPath: shortExe }), helper);
    assert.equal(valueAfter(helper.spawns[0]!.args, "-CurrentExe"), NIGHTLY_EXE);
  });

  it("#4764: updates from '<default>.update-old' only while the default folder is gone (installer exit 7 recovery)", async () => {
    const identity = resolveWindowsInstallIdentity("si.goat.goat2.nightly", NIGHTLY_EXE);
    const env = { LOCALAPPDATA: "C:\\Users\\Jane Doe (Work)\\AppData\\Local" };
    const strandedExe = NIGHTLY_DIR + ".update-old\\GOAT 2 (Nightly).exe";
    const gone = { realpath: (p: string) => p, exists: (p: string) => p !== NIGHTLY_DIR };
    assert.deepEqual(assertDefaultInstallFolder(strandedExe, identity, env, gone), { defaultDir: NIGHTLY_DIR, recovering: true });
    assert.throws(() => assertDefaultInstallFolder(strandedExe, identity, env, { realpath: (p) => p, exists: () => true }), /not in its default folder/u);
    assert.throws(() => assertDefaultInstallFolder(NIGHTLY_DIR + ".update-new\\GOAT 2 (Nightly).exe", identity, env, gone), /not in its default folder/u);
    // The start checks the folders beside the default one, never the running install itself.
    const asked: string[] = [];
    const helper: FakeHelper = {
      ...fakeHelper("ready"),
      paths: gone,
      inspectUpdateFolder: async (folder) => {
        asked.push(folder);
        return "missing";
      },
    };
    await startWindowsUpdateInstall(await request({ execPath: strandedExe }), helper);
    assert.deepEqual(asked, [NIGHTLY_DIR + ".update-new"]);
    assert.equal(valueAfter(helper.spawns[0]!.args, "-CurrentExe"), strandedExe);
    // A foreign folder where the installer would put the new version stops it before GOAT quits.
    const foreign: FakeHelper = { ...fakeHelper("ready"), paths: gone, inspectUpdateFolder: async () => "foreign" };
    await assert.rejects(startWindowsUpdateInstall(await request({ execPath: strandedExe }), foreign), UpdateDiagnostic);
    assert.equal(foreign.spawns.length, 0);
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

  it("#4262: refuses before GOAT quits when a folder beside the install would stop the installer, and names it", async () => {
    for (const blocked of [NIGHTLY_DIR + ".update-new", NIGHTLY_DIR + ".update-old"]) {
      const asked: string[] = [];
      const helper: FakeHelper & WindowsInstallDeps = {
        ...fakeHelper("ready"),
        inspectUpdateFolder: async (folder: string): Promise<WindowsUpdateFolderState> => {
          asked.push(folder);
          return folder === blocked ? "foreign" : "missing";
        },
      };
      const refused = await startWindowsUpdateInstall(await request(), helper).then(
        () => assert.fail("the update must not start"),
        (error: unknown) => error,
      );
      assert.ok(refused instanceof UpdateDiagnostic);
      assert.equal(refused.textId, "updateWindowsLeftover");
      assert.ok(refused.message.includes(blocked), refused.message);
      assert.equal(helper.spawns.length, 0, "nothing started, so GOAT stays open");
      assert.ok(asked.includes(blocked));
    }
  });

  it("hands over when the folders beside the install are missing or the installer's own (it removes those itself)", async () => {
    for (const state of ["missing", "owned"] as const) {
      const helper = { ...fakeHelper("ready"), inspectUpdateFolder: async () => state };
      const req = await request();
      await startWindowsUpdateInstall(req, helper);
      assert.equal(helper.spawns.length, 1);
      assert.equal(valueAfter(helper.spawns[0]!.args, "-ResultPath"), join(req.updatesDir, WINDOWS_HELPER_RESULT_FILENAME));
    }
  });
});

describe("inspectWindowsUpdateFolder", () => {
  it("tells the installer's own folders (marker text, or the empty marker of the first swap installer) from any other", async () => {
    const root = await updatesDir();
    const folder = async (name: string, marker?: string) => {
      const dir = join(root, name);
      await mkdir(dir);
      if (marker !== undefined) await writeFile(join(dir, WINDOWS_UPDATE_FOLDER_MARKER), marker);
      return dir;
    };
    assert.equal(await inspectWindowsUpdateFolder(join(root, "absent")), "missing");
    await writeFile(join(root, "a-file"), "x");
    assert.equal(await inspectWindowsUpdateFolder(join(root, "a-file")), "missing");
    assert.equal(await inspectWindowsUpdateFolder(await folder("ours", WINDOWS_UPDATE_FOLDER_MARKER_TEXT)), "owned");
    assert.equal(await inspectWindowsUpdateFolder(await folder("ours-empty", "")), "owned");
    assert.equal(await inspectWindowsUpdateFolder(await folder("unmarked")), "foreign");
    assert.equal(await inspectWindowsUpdateFolder(await folder("other-text", "my notes")), "foreign");
    assert.equal(await inspectWindowsUpdateFolder(await folder("other-case", WINDOWS_UPDATE_FOLDER_MARKER_TEXT.toUpperCase())), "foreign");
  });
});

describe("readWindowsInstallResult", () => {
  it("reads what the helper wrote after a failed installer run", async () => {
    const dir = await updatesDir();
    const write = (text: string) => writeFile(join(dir, WINDOWS_HELPER_RESULT_FILENAME), text);
    assert.equal(await readWindowsInstallResult(dir), null);
    // ConvertTo-Json -Compress output of the helper's hashtable.
    await write('{"folder":"C:\\\\Users\\\\Jane Doe\\\\AppData\\\\Local\\\\Programs\\\\GOAT 2 (Nightly).update-old","installerExitCode":6}');
    assert.deepEqual(await readWindowsInstallResult(dir), {
      installerExitCode: 6,
      folder: "C:\\Users\\Jane Doe\\AppData\\Local\\Programs\\GOAT 2 (Nightly).update-old",
    });
    await write('\uFEFF{"folder":"","installerExitCode":4}');
    assert.deepEqual(await readWindowsInstallResult(dir), { installerExitCode: 4, folder: null });
    for (const bad of ["not json", "null", '{"installerExitCode":0,"folder":""}', '{"installerExitCode":"6"}', '{"installerExitCode":6.5}']) {
      await write(bad);
      assert.equal(await readWindowsInstallResult(dir), null, bad);
    }
  });

  it("reads the helper's own failures (no installer exit code) with the process that blocked it or the error", async () => {
    const dir = await updatesDir();
    const write = (text: string) => writeFile(join(dir, WINDOWS_HELPER_RESULT_FILENAME), text);
    // ConvertTo-Json -Compress output of the helper's hashtable for each exit that starts the previous app.
    await write('{"installerExitCode":null,"folder":"","helperExitCode":2,"reason":"blocked","blocker":"goat2-host (pid 4242)","detail":""}');
    assert.deepEqual(await readWindowsInstallResult(dir), {
      installerExitCode: null,
      folder: null,
      helperExitCode: 2,
      reason: "blocked",
      blocker: "goat2-host (pid 4242)",
    });
    await write('{"installerExitCode":null,"folder":"","helperExitCode":3,"reason":"setup-missing","blocker":"","detail":""}');
    assert.deepEqual(await readWindowsInstallResult(dir), { installerExitCode: null, folder: null, helperExitCode: 3, reason: "setup-missing" });
    // What this helper writes: no installerExitCode key when the installer did not fail.
    await write('{"folder":"","helperExitCode":3,"reason":"setup-missing","blocker":"","detail":""}');
    assert.deepEqual(await readWindowsInstallResult(dir), { installerExitCode: null, folder: null, helperExitCode: 3, reason: "setup-missing" });
    await write('{"installerExitCode":null,"folder":"","helperExitCode":6,"reason":"installed-missing","blocker":"","detail":""}');
    assert.deepEqual(await readWindowsInstallResult(dir), { installerExitCode: null, folder: null, helperExitCode: 6, reason: "installed-missing" });
    // An error detail is one line without control characters, at most 300 characters.
    await write(JSON.stringify({ installerExitCode: null, folder: "", helperExitCode: 9, reason: "helper-error", blocker: "", detail: "Access is denied.\r\nAt line:1\u0007" + "x".repeat(400) }));
    assert.deepEqual(await readWindowsInstallResult(dir), { installerExitCode: null, folder: null, helperExitCode: 9, reason: "helper-error", detail: "Access is denied." });
    await write(JSON.stringify({ installerExitCode: null, folder: "", helperExitCode: 9, reason: "helper-error", blocker: "", detail: "y".repeat(400) }));
    assert.equal((await readWindowsInstallResult(dir))?.detail?.length, 300);
    // An installer failure now also says it came from the installer (helper exit 5); the folder still counts.
    await write('{"installerExitCode":6,"folder":"C:\\\\P\\\\GOAT 2.update-new","helperExitCode":5,"reason":"installer","blocker":"","detail":""}');
    assert.deepEqual(await readWindowsInstallResult(dir), { installerExitCode: 6, folder: "C:\\P\\GOAT 2.update-new", helperExitCode: 5, reason: "installer" });
    // A reason this version does not know keeps the helper's exit code.
    await write('{"installerExitCode":null,"folder":"","helperExitCode":13,"reason":"later-reason"}');
    assert.deepEqual(await readWindowsInstallResult(dir), { installerExitCode: null, folder: null, helperExitCode: 13 });
    for (const bad of [
      '{"installerExitCode":null,"folder":"","helperExitCode":0,"reason":"blocked"}',
      '{"installerExitCode":null,"folder":"","helperExitCode":2.5,"reason":"blocked"}',
      '{"installerExitCode":null,"folder":"","reason":"blocked"}',
      '{"installerExitCode":null,"helperExitCode":"2"}',
    ]) {
      await write(bad);
      assert.equal(await readWindowsInstallResult(dir), null, bad);
    }
  });
});

describe("WINDOWS_INSTALL_HELPER_SCRIPT", () => {
  it("never evaluates its inputs as code", () => {
    assert.doesNotMatch(WINDOWS_INSTALL_HELPER_SCRIPT, /Invoke-Expression|\biex\b|-Command|cmd(\.exe)?\s+\/c/iu);
    // Path checks never treat brackets in a folder name as wildcards.
    assert.doesNotMatch(WINDOWS_INSTALL_HELPER_SCRIPT, /Test-Path\s+(?!-LiteralPath)/u);
    assert.doesNotMatch(WINDOWS_INSTALL_HELPER_SCRIPT, /Get-ItemProperty\s+(?!-LiteralPath)/u);
  });

  it("#4262: records why the installer failed before it starts the previous version, and forgets an earlier attempt", () => {
    const script = WINDOWS_INSTALL_HELPER_SCRIPT;
    const forget = script.indexOf("[IO.File]::Delete($ResultPath)");
    const install = script.indexOf("running the installer silently");
    assert.ok(forget > 0 && forget < install, "a result of an earlier helper is removed before this one installs");
    const failure = script.slice(script.indexOf("if ($code -ne 0) {"));
    const record = failure.indexOf("Write-Result -HelperExitCode 5 -Reason 'installer' -Dir $installDir -InstallerExitCode $code");
    assert.ok(record > 0 && record < failure.indexOf("Start-Previous"), "the result is written before the previous app starts and reads it");
    // The folder each exit code's message names, in the order the installer checks them (exit 6).
    assert.match(script, /if \(\$Code -eq 6\) \{\s+foreach \(\$suffix in @\('\.update-new', '\.update-old'\)\)/u);
    // Exit 7 names where the old app stays registered (a failed recovery leaves it there too).
    assert.match(script, /\$Code -eq 7\) \{[^}]+Get-RegisteredDir[\s\S]+?\$folder = \$registered \} else \{ \$folder = \$base \+ '\.update-old' \}/u);
    assert.match(script, /\$Code -eq 8\) \{\s+\$folder = \$base\s/u);
  });

  it("records a result for every exit after GOAT quit, before it starts the previous version (no silent failure)", () => {
    const script = WINDOWS_INSTALL_HELPER_SCRIPT;
    const expected: Array<[number, string]> = [[2, "blocked"], [3, "setup-missing"], [4, "installer-timeout"], [5, "installer"], [6, "installed-missing"], [7, "helper-error"], [8, "helper-error"], [9, "helper-error"]];
    for (const [code, reason] of expected) {
      const exit = new RegExp("^\\s*exit " + code + "\\s*$", "mu").exec(script);
      assert.ok(exit, "exit " + code);
      const record = script.indexOf("Write-Result -HelperExitCode " + code + " -Reason '" + reason + "'");
      assert.ok(record > 0 && record < exit.index, "exit " + code + " writes its result first");
      const between = script.slice(record, exit.index);
      assert.doesNotMatch(between, /^\s*exit \d+/mu, "no other exit between the result and exit " + code);
      const blockStart = script.lastIndexOf("{", record);
      assert.doesNotMatch(script.slice(blockStart, record), /Start-Previous/u, "exit " + code + " records before it starts the previous app");
    }
    // The blocker is named with its process name and pid, for the watched processes too.
    assert.match(script, /Write-Result -HelperExitCode 2 -Reason 'blocked' -Blocker \$blocker/u);
    assert.doesNotMatch(script, /return "pid \$\(\$w\.Id\)"/u);
    // The catch block can record even when the install folder was never resolved (Set-StrictMode).
    assert.ok(script.indexOf("$installDir = ''") > 0 && script.indexOf("$installDir = ''") < script.indexOf("$installDir = Get-InstallDir"));
    // Detail and blocker are cut to one short line before they are written.
    assert.match(script, /function Format-Line/u);
  });

  it("#4764: takes the lock before the ready marker, and answers busy instead of waiting behind another helper", () => {
    const script = WINDOWS_INSTALL_HELPER_SCRIPT;
    const lock = script.indexOf("$lock = Open-Lock");
    const busy = script.indexOf("[IO.File]::WriteAllText($ReadyPath, 'busy ' + [string]$PID)");
    const ready = script.indexOf("[IO.File]::WriteAllText($ReadyPath, [string]$PID)");
    assert.ok(lock > 0 && lock < busy && busy < ready, "lock, then busy answer, then the ready marker");
    assert.match(script.slice(busy, ready), /^\s*exit 12\s*$/mu);
    assert.equal(script.match(/Open-Lock/gu)?.length, 2, "the lock is opened once (no wait loop behind another helper)");
  });

  it("#4764: runs setup.exe only for the registered install GOAT ran from, and keeps a signed install signed", () => {
    const script = WINDOWS_INSTALL_HELPER_SCRIPT;
    const install = script.indexOf("running the installer silently");
    const location = script.indexOf("$registered = Get-RegisteredDir\n  $runningDir");
    const signature = script.indexOf("Get-AuthenticodeSignature -LiteralPath $CurrentExe");
    assert.ok(location > 0 && location < install && signature > location && signature < install);
    assert.match(script, /\[string\]::Equals\(\$registered\.TrimEnd\('\\'\), \$runningDir\.TrimEnd\('\\'\), \[StringComparison\]::OrdinalIgnoreCase\)/u);
    // The one other registered folder allowed: the missing "<running>.update-old" an interrupted recovery left, which
    // the installer adopts.
    assert.match(script, /\$runningDir\.TrimEnd\('\\'\) \+ '\.update-old', \[StringComparison\]::OrdinalIgnoreCase\) -and -not \(Test-Path -LiteralPath \$registered\)/u);
    // Only a Valid current signature requires a Valid installer; any trusted signer passes (certificate renewal).
    assert.match(script, /if \(\$null -ne \$currentSignature -and \$currentSignature\.Status -eq 'Valid'\) \{/u);
    assert.match(script, /if \(\$setupStatus -ne 'Valid'\) \{/u);
    assert.doesNotMatch(script, /SignerCertificate/u);
  });

  it("#4766: ends only the sidecars GOAT ships, at their own paths, the terminal daemon included, on a pinned process", () => {
    const script = WINDOWS_INSTALL_HELPER_SCRIPT;
    const sweep = script.slice(script.indexOf("function Test-OwnedPath"), script.indexOf("function Wait-FileShareProbe"));
    assert.ok(sweep.includes("function Stop-OwnedInstallSidecars"), "the sweep and its path test sit together");
    const list = /\$owned = @\(([^)]*)\)/u.exec(sweep);
    assert.ok(list, "the sidecars are named by their path in the install folder");
    const owned = [...(list[1] ?? "").matchAll(/'([^']+)'/gu)].map((match) => match[1]).sort();
    // Everything GOAT itself starts from resources\bin that can outlive the app (scripts/release/package-platform-release.ts
    // stages them there): the host and its screen cells and MCP bridges, goat2-pen, cua-driver and the two helpers it
    // starts, herdr-core (hc.exe: its core and every holder run that file) and the console host its holders start. The
    // CLI a person runs (goat2.exe) is not GOAT's to end.
    assert.deepEqual(owned, [
      "resources\\bin\\conpty\\x64\\OpenConsole.exe",
      "resources\\bin\\cua-cursor-theme.exe",
      "resources\\bin\\cua-driver-uia.exe",
      "resources\\bin\\cua-driver.exe",
      "resources\\bin\\goat2-acp-mcp-bridge.exe",
      "resources\\bin\\goat2-host.exe",
      "resources\\bin\\goat2-pen.exe",
      "resources\\bin\\goat2-screen-cell.exe",
      "resources\\bin\\hc.exe",
    ]);
    // Whole paths only, compared ordinally (no culture rules), on the first look and again on the pinned process: a
    // same-named process of a nested install, a data dir inside the install folder or the system OpenConsole is no
    // sidecar, and keeps blocking the update.
    assert.doesNotMatch(sweep, /ProcessName\.ToLowerInvariant|\$allowed|-contains|-notcontains|StartsWith/u);
    assert.match(sweep, /\[string\]::Equals\(\$candidate, \$Path, \[StringComparison\]::OrdinalIgnoreCase\)/u);
    assert.match(sweep, /-not \(Test-OwnedPath \$paths \$path\)/u);
    assert.match(sweep, /\(Test-OwnedPath \$paths \$handlePath\)/u);
    // Pinned first: the open handle keeps the pid from being reused while the path is read again, and Kill uses it.
    const pin = sweep.indexOf("[void]$p.Handle");
    const reread = sweep.indexOf("$p.MainModule.FileName");
    const kill = sweep.indexOf("$p.Kill()");
    assert.ok(pin > 0 && pin < reread && reread < kill, "handle, then the path again, then Kill");
    // Once, right after the app quit and its grace, as before: ending the host closes the jobs its other children run
    // in, so nothing GOAT started is left to wait for (holding the sweep back for them would time the update out).
    assert.equal(script.match(/Stop-OwnedInstallSidecars \$installDir/gu)?.length, 1);
    assert.match(script, /if \(-not \$sidecarGraceDone -and -not \(Test-Watched \$appPid\)\) \{\s+Start-Sleep -Milliseconds 1500\s+Stop-OwnedInstallSidecars \$installDir\s+\$sidecarGraceDone = \$true/u);
  });
});

describe("the Windows helper launcher (#4764)", () => {
  it("starts the helper on NUL handles outside every job, never with pipes it leaves unread", () => {
    assert.doesNotMatch(WINDOWS_HELPER_LAUNCHER_SCRIPT + WINDOWS_HELPER_SPAWNER_SOURCE, /RedirectStandard|Diagnostics\.Process/u);
    // The launcher source carries no data and no double quote (PowerShell 5.1 re-parses quotes in -Command).
    assert.doesNotMatch(WINDOWS_HELPER_LAUNCHER_SCRIPT, /"/u);
    for (const piece of [
      'CreateFileW("NUL"',
      "PROC_THREAD_ATTRIBUTE_HANDLE_LIST",
      "STARTF_USESTDHANDLES",
      "CREATE_NO_WINDOW",
      "CREATE_NEW_PROCESS_GROUP",
      "flags | CREATE_BREAKAWAY_FROM_JOB",
      "if (error != ERROR_ACCESS_DENIED) throw",
      "IsProcessInJob(pi.hProcess, IntPtr.Zero, out inJob) || inJob",
    ]) {
      assert.ok(WINDOWS_HELPER_SPAWNER_SOURCE.includes(piece), "missing " + piece);
    }
    // The helper stays suspended until it is known to be free of every job (also after a breakaway that worked: nested
    // jobs can keep it), and is ended otherwise.
    const check = WINDOWS_HELPER_SPAWNER_SOURCE.indexOf("IsProcessInJob(pi.hProcess");
    assert.ok(WINDOWS_HELPER_SPAWNER_SOURCE.indexOf("CREATE_SUSPENDED |") > 0 && check < WINDOWS_HELPER_SPAWNER_SOURCE.indexOf("ResumeThread(pi.hThread)"));
    assert.doesNotMatch(WINDOWS_HELPER_SPAWNER_SOURCE, /brokeAway/u);
    assert.ok(check > WINDOWS_HELPER_SPAWNER_SOURCE.lastIndexOf("flags, IntPtr.Zero, workingDirectory"), "checked after both starts, not only the fallback");
  });

  it("reads the helper pid or the launcher's reason", () => {
    assert.deepEqual(parseWindowsLauncherLine("pid 4242\r"), { pid: 4242 });
    assert.deepEqual(parseWindowsLauncherLine("error Windows keeps the update helper in the job GOAT runs in"), { error: "Windows keeps the update helper in the job GOAT runs in" });
    assert.deepEqual(parseWindowsLauncherLine("4242"), { error: "invalid update helper PID" });
    assert.deepEqual(parseWindowsLauncherLine("pid 0"), { error: "invalid update helper PID" });
  });

  it("quotes each argument for CommandLineToArgvW", () => {
    assert.equal(quoteWindowsArguments(["C:\\a b\\", 'say "hi"', "x"]), '"C:\\a b\\\\" "say \\"hi\\"" "x"');
  });

  it("hands program, arguments and spawner through the environment and resolves with the pid", async () => {
    const { EventEmitter } = await import("node:events");
    const { PassThrough } = await import("node:stream");
    const calls: Array<{ file: string; args: readonly string[]; env: NodeJS.ProcessEnv }> = [];
    const fakeSpawn = (answer: string) =>
      ((file: string, args: readonly string[], options: { env: NodeJS.ProcessEnv }) => {
        const child = Object.assign(new EventEmitter(), { stdout: new PassThrough() });
        calls.push({ file, args, env: options.env });
        setImmediate(() => {
          child.stdout.write(answer);
          child.emit("close", 0);
        });
        return child;
      }) as unknown as Parameters<typeof startIndependentWindowsHelper>[3];
    const env = { SystemRoot: "C:\\Windows" };
    assert.equal(await startIndependentWindowsHelper("C:\\p s.exe", ["-File", "C:\\x y.ps1"], env, fakeSpawn("pid 77\r\n")), 77);
    assert.equal(calls[0]!.file, "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
    assert.deepEqual(calls[0]!.args, ["-NoProfile", "-NonInteractive", "-Command", WINDOWS_HELPER_LAUNCHER_SCRIPT]);
    assert.equal(calls[0]!.env["GOAT_UPDATE_PROGRAM"], "C:\\p s.exe");
    assert.equal(calls[0]!.env["GOAT_UPDATE_ARGUMENTS"], '"-File" "C:\\x y.ps1"');
    assert.equal(calls[0]!.env["GOAT_UPDATE_SPAWNER"], WINDOWS_HELPER_SPAWNER_SOURCE);
    await assert.rejects(
      startIndependentWindowsHelper("C:\\p.exe", [], env, fakeSpawn("error Windows keeps the update helper in the job GOAT runs in\r\n")),
      /could not start the update helper: Windows keeps the update helper in the job GOAT runs in/u,
    );
    await assert.rejects(startIndependentWindowsHelper("C:\\p.exe", [], env, fakeSpawn("")), /without reporting an update helper PID/u);
  });

  it("joins split stdout chunks before parsing the helper pid and handles EOF without a trailing newline", async () => {
    const { EventEmitter } = await import("node:events");
    const { PassThrough } = await import("node:stream");
    const fakeChunkedSpawn = (chunks: readonly string[]) =>
      (() => {
        const child = Object.assign(new EventEmitter(), { stdout: new PassThrough() });
        setImmediate(() => {
          for (const chunk of chunks) {
            child.stdout.write(chunk);
          }
          child.stdout.end();
          child.emit("close", 0);
        });
        return child;
      }) as unknown as Parameters<typeof startIndependentWindowsHelper>[3];
    const env = { SystemRoot: "C:\\Windows" };
    assert.equal(await startIndependentWindowsHelper("C:\\p.exe", [], env, fakeChunkedSpawn(["pi", "d ", "77", "\r\n"])), 77);
    assert.equal(await startIndependentWindowsHelper("C:\\p.exe", [], env, fakeChunkedSpawn(["pid ", "88"])), 88);
  });
});

