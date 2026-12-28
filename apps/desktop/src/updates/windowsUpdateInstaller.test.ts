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
  isWindowsHelperLockHeld,
  parseWindowsHelperJobReport,
  parseWindowsLauncherLine,
  quoteWindowsArguments,
  readWindowsInstallResult,
  resolveWindowsInstallIdentity,
  resolveWindowsPowerShell,
  startIndependentWindowsHelper,
  startWindowsHelperOutsideJob,
  startWindowsUpdateInstall,
  WINDOWS_HELPER_RESULT_FILENAME,
  WINDOWS_HELPER_LAUNCHER_SCRIPT,
  WINDOWS_HELPER_OUTSIDE_JOB_SCRIPT,
  WINDOWS_HELPER_SPAWNER_SOURCE,
  WINDOWS_INSTALL_HELPER_SCRIPT,
  WINDOWS_JOB_LIMIT_KILL_ON_JOB_CLOSE,
  WINDOWS_UPDATE_FOLDER_MARKER,
  WINDOWS_UPDATE_FOLDER_MARKER_TEXT,
  windowsHelperJobVerdict,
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
  /** The "go <pid>" GOAT wrote for this helper, once it did. */
  readonly go: string[];
}

/**
 * A fake runner standing in for powershell.exe, answering the way the script does: its job report ("job <pid> " +
 * jobFacts) first, then, only once GOAT wrote "go <pid>", its pid (or "busy <pid>").
 */
function fakeHelper(behavior: "ready" | "silent" | "stale-marker" | "spawn-fails" | "busy", pid = 4711, jobFacts = "none"): FakeHelper {
  const spawns: FakeHelper["spawns"] = [];
  const kills: number[] = [];
  const go: string[] = [];
  return {
    spawns,
    kills,
    go,
    isHelperLockHeld: async () => false,
    async spawnDetached(file, args, env) {
      if (behavior === "spawn-fails") throw new Error("spawn EACCES");
      // What PowerShell parses: the script file as it is when the helper starts.
      spawns.push({ file, args: [...args], env, script: await readFile(valueAfter(args, "-File"), "utf8") });
      const readyPath = valueAfter(args, "-ReadyPath");
      const goPath = valueAfter(args, "-GoPath");
      if (behavior === "silent") return pid;
      if (behavior === "stale-marker") {
        await writeFile(readyPath, "job 999 none");
        return pid;
      }
      await writeFile(readyPath, "job " + String(pid) + " " + jobFacts);
      void (async () => {
        const until = Date.now() + 2_000;
        while (Date.now() < until) {
          const text = await readFile(goPath, "utf8").catch(() => "");
          if (text.length > 0) {
            go.push(text);
            if (text === "go " + String(pid)) await writeFile(readyPath, behavior === "busy" ? "busy " + String(pid) : String(pid)).catch(() => undefined);
            return;
          }
          // discipline-allow: test-fixed-sleep bounded poll for GOAT's go file (2 s deadline), not a fixed wait before a read
          await new Promise((resolveDelay) => setTimeout(resolveDelay, 10));
        }
      })();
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
      goPath: "C:\\u d\\x.go",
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
    assert.equal(valueAfter(args, "-GoPath"), "C:\\u d\\x.go");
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
          goPath: "g",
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
    assert.deepEqual(helper.go, ["go 4711"]);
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
    assert.equal(valueAfter(spawn.args, "-GoPath"), valueAfter(spawn.args, "-File").replace(/\.ps1$/u, ".go"));
    assert.equal(valueAfter(spawn.args, "-Activation"), "foreground");
    assert.deepEqual((await readdir(req.updatesDir)).filter((name) => /\.(ready|ps1|go)$/u.test(name)), []);
  });

  // #5892: explorer.exe itself ran in a job that allows no breakaway, so every helper stayed in it and every update
  // failed with "Windows keeps the update helper in the job GOAT runs in".
  it("#5892: a helper left in the job GOAT itself was started in (explorer.exe's, no kill on close) installs", async () => {
    const req = await request();
    const helper = fakeHelper("ready", 4711, "0x00000000 1");
    const started = await startWindowsUpdateInstall(req, helper);
    assert.equal(started.helperPid, 4711);
    assert.deepEqual(helper.go, ["go 4711"]);
    assert.deepEqual(helper.kills, []);
  });

  it("#5892: a helper kept in a kill-on-close job GOAT's processes made is ended before it locks anything; GOAT stays open", async () => {
    const req = await request();
    const helper = fakeHelper("ready", 4711, "0x00002000 0");
    await assert.rejects(
      startWindowsUpdateInstall(req, helper),
      /Error: GOAT could not start the update: Windows keeps the update helper in a job GOAT's own processes made, so it would end with GOAT \(job 4711 0x00002000 0\); quit GOAT and run the new installer from the release page instead\. Your installed version was not changed\.$/u,
    );
    assert.deepEqual(helper.kills, [4711]);
    assert.deepEqual(helper.go, [], "never let go on");
    assert.deepEqual((await readdir(req.updatesDir)).filter((name) => /\.(ready|ps1|go)$/u.test(name)), []);
    // The helper never took install-helper.lock, so the next start is not refused as another update.
    assert.equal(await isWindowsHelperLockHeld(join(req.updatesDir, "install-helper.lock")), false);
    const retry = fakeHelper("ready", 4712, "none");
    assert.equal((await startWindowsUpdateInstall(req, retry)).helperPid, 4712);
  });

  it("#5892: a helper that left every job (breakaway worked) installs", async () => {
    const helper = fakeHelper("ready", 4711, "none");
    assert.equal((await startWindowsUpdateInstall(await request(), helper)).helperPid, 4711);
    assert.deepEqual(helper.go, ["go 4711"]);
  });

  it("#5892: a helper that could not read its job, or whose job GOAT runs in kills on close, is refused", async () => {
    for (const [facts, reason] of [
      ["unreadable", /did not let the update helper read the job it runs in/u],
      ["0x00002000 1", /GOAT runs in a Windows job that ends every process in it when the job closes/u],
    ] as const) {
      const helper = fakeHelper("ready", 4711, facts);
      await assert.rejects(startWindowsUpdateInstall(await request(), helper), reason);
      assert.deepEqual(helper.kills, [4711]);
      assert.deepEqual(helper.go, []);
    }
  });

  it("a helper GOAT's job would end is replaced by one started outside that job", async () => {
    for (const facts of ["0x00002000 1", "0x00002000 0", "unreadable"]) {
      const req = await request();
      const inside = fakeHelper("ready", 4711, facts);
      const outside = fakeHelper("ready", 4712, "none");
      const started = await startWindowsUpdateInstall(req, { ...inside, spawnOutsideJob: outside.spawnDetached });
      assert.equal(started.helperPid, 4712, facts);
      assert.deepEqual(inside.kills, [4711], "the first helper is ended, never let go on");
      assert.deepEqual(inside.go, []);
      assert.deepEqual(outside.go, ["go 4712"]);
      assert.notEqual(valueAfter(inside.spawns[0]!.args, "-File"), valueAfter(outside.spawns[0]!.args, "-File"));
      assert.equal(started.cancelPath, valueAfter(outside.spawns[0]!.args, "-ReadyPath") + ".cancel");
      assert.deepEqual((await readdir(req.updatesDir)).filter((name) => /\.(ready|ps1|go)$/u.test(name)), []);
    }
  });

  it("a helper that may stay is never started a second time", async () => {
    const outside = fakeHelper("ready", 4712, "none");
    const helper = fakeHelper("ready", 4711, "0x00000800 1");
    assert.equal((await startWindowsUpdateInstall(await request(), { ...helper, spawnOutsideJob: outside.spawnDetached })).helperPid, 4711);
    assert.equal(outside.spawns.length, 0);
  });

  it("says why both starts failed, keeps GOAT open and leaves nothing that blocks a retry", async () => {
    const req = await request();
    const inside = fakeHelper("ready", 4711, "0x00002000 1");
    // The real launcher, so its own wording is what the person reads.
    const { EventEmitter } = await import("node:events");
    const { PassThrough } = await import("node:stream");
    const refusing = (() => {
      const child = Object.assign(new EventEmitter(), { stdout: new PassThrough() });
      setImmediate(() => { child.stdout.write("error Access denied\r\n"); child.emit("close", 1); });
      return child;
    }) as unknown as Parameters<typeof startWindowsHelperOutsideJob>[3];
    const outside = { spawnOutsideJob: (file: string, args: readonly string[], env: NodeJS.ProcessEnv) => startWindowsHelperOutsideJob(file, args, env, refusing) };
    await assert.rejects(startWindowsUpdateInstall(req, { ...inside, ...outside }), (error: Error) => {
      assert.match(error.message, /ends every process in it when the job closes/u);
      assert.match(error.message, /outside that job failed too: .*Access denied/u);
      assert.match(error.message, /quit GOAT and run the new installer from the release page/u);
      assert.equal(error.message.split("run the new installer").length, 2, "the advice is said once");
      assert.equal(error.message.split("was not changed").length, 2);
      assert.doesNotMatch(error.message, /Failed to open verified desktop update installer/u);
      return true;
    });
    assert.deepEqual((await readdir(req.updatesDir)).filter((name) => /\.(ready|ps1|go)$/u.test(name)), []);
    assert.equal((await startWindowsUpdateInstall(req, fakeHelper("ready", 4713, "none"))).helperPid, 4713);
  });

  it("another update found by the second start is reported as that", async () => {
    const inside = fakeHelper("ready", 4711, "0x00002000 1");
    const outside = fakeHelper("busy", 4712, "none");
    await assert.rejects(
      startWindowsUpdateInstall(await request(), { ...inside, spawnOutsideJob: outside.spawnDetached }),
      /Error: GOAT could not start the update: another update is already being installed/u,
    );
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
    assert.deepEqual((await readdir(req.updatesDir)).filter((name) => /\.(ready|ps1|go)$/u.test(name)), []);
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
    await assert.rejects(startWindowsUpdateInstall(await request(), helper), /could not start the update: spawn EACCES/u);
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

  it("keeps the app open if a file occupies either swap path", async () => {
    const root = await updatesDir();
    for (const suffix of [".update-old", ".update-new"]) {
      const file = join(root, "app" + suffix);
      await writeFile(file, "keep");
      const helper = {
        ...fakeHelper("ready"),
        inspectUpdateFolder: async (path: string) =>
          path.endsWith(suffix) ? inspectWindowsUpdateFolder(file) : "missing" as const,
      };
      await assert.rejects(startWindowsUpdateInstall(await request(), helper), UpdateDiagnostic);
      assert.equal(helper.spawns.length, 0);
      assert.equal(await readFile(file, "utf8"), "keep");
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
    assert.equal(await inspectWindowsUpdateFolder(join(root, "a-file")), "foreign");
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

  it("does not install GOAT again after an uninstall, and leaves it closed while another setup works on its files", () => {
    const script = WINDOWS_INSTALL_HELPER_SCRIPT;
    const atStart = script.indexOf("$registeredAtStart = Get-RegisteredDir");
    const waiting = script.indexOf("# W6: Wait directly on captured SYNCHRONIZE handles first.");
    const gone = script.indexOf("if ((Get-RegisteredDir) -eq '' -and ($registeredAtStart -ne '' -or -not (Test-Path -LiteralPath $CurrentExe -PathType Leaf))) {");
    const install = script.indexOf("running the installer silently");
    assert.ok(atStart > 0 && atStart < waiting && waiting < gone && gone < install, "read before the wait, compared after it, before setup runs");
    const stop = script.slice(gone, script.indexOf("}", gone));
    assert.match(stop, /Release-Lock\s+exit 0/u);
    assert.doesNotMatch(stop, /Start-Previous|Start-App/u);
    assert.match(script, /if \(\$code -ne 11\) \{ Start-Previous \}/u);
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

  it("#5892: reports its job and waits for GOAT's go before it locks, waits for or installs anything", () => {
    const script = WINDOWS_INSTALL_HELPER_SCRIPT;
    assert.match(script, /\[Parameter\(Mandatory = \$true\)\]\[string\]\$GoPath,/u);
    const probe = script.indexOf("[Goat2HelperJob]::Facts($jobAppPid)");
    const report = script.indexOf("[IO.File]::WriteAllText($ReadyPath, 'job ' + [string]$PID + ' ' + $jobFacts)");
    const go = script.indexOf("while ($go -ne ('go ' + [string]$PID))");
    const lock = script.indexOf("$lock = Open-Lock");
    assert.ok(probe > 0 && probe < report && report < go && go < lock, "probe, report, go, then the lock");
    assert.ok(lock < script.indexOf("$watched = @()") && lock < script.indexOf("running the installer silently"));
    // A helper GOAT never lets go on gives up by itself, holding nothing.
    assert.match(script.slice(go, lock), /if \(\[DateTime\]::UtcNow -ge \$goDeadline\) \{[^}]+exit 13\s+\}/u);
    // The probe reads only this process's own immediate job (a NULL handle) through public kernel32 calls.
    for (const piece of ["IsProcessInJob(GetCurrentProcess(), IntPtr.Zero", "QueryLimits(IntPtr.Zero, JobObjectExtendedLimitInformation", "QueryList(IntPtr.Zero, JobObjectBasicProcessIdList", "ERROR_MORE_DATA = 234"]) {
      assert.ok(script.includes(piece), "missing " + piece);
    }
    // The job is not trusted when it cannot be read: the report stays "unreadable".
    assert.ok(script.indexOf("$jobFacts = 'unreadable'") < probe);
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
    // stages them there): the host and its screen cells and MCP bridges, goat2-pen and goat2-pen-rust (whichever Pen the
    // Labs switch selects), cua-driver and the two helpers it
    // starts, herdr-core (hc.exe: its core and every holder run that file) and the console host its holders start. The
    // CLI a person runs (goat2.exe) is not GOAT's to end.
    assert.deepEqual(owned, [
      "resources\\bin\\aside-acp.exe",
      "resources\\bin\\conpty\\x64\\OpenConsole.exe",
      "resources\\bin\\cua-cursor-theme.exe",
      "resources\\bin\\cua-driver-uia.exe",
      "resources\\bin\\cua-driver.exe",
      "resources\\bin\\goat2-acp-mcp-bridge.exe",
      "resources\\bin\\goat2-host.exe",
      "resources\\bin\\goat2-pen-rust.exe",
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
  it("starts the helper on NUL handles out of every job that lets it leave, never with pipes it leaves unread", () => {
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
    ]) {
      assert.ok(WINDOWS_HELPER_SPAWNER_SOURCE.includes(piece), "missing " + piece);
    }
    // #5892: a job that kept the helper is judged from the helper's own report (windowsHelperJobVerdict), so the
    // launcher no longer ends every helper an enclosing job (explorer.exe's) keeps.
    assert.doesNotMatch(WINDOWS_HELPER_SPAWNER_SOURCE, /IsProcessInJob|Windows keeps the update helper/u);
    const resume = WINDOWS_HELPER_SPAWNER_SOURCE.indexOf("ResumeThread(pi.hThread)");
    assert.ok(WINDOWS_HELPER_SPAWNER_SOURCE.indexOf("CREATE_SUSPENDED |") > 0 && resume > WINDOWS_HELPER_SPAWNER_SOURCE.lastIndexOf("flags, IntPtr.Zero, workingDirectory"));
    assert.doesNotMatch(WINDOWS_HELPER_SPAWNER_SOURCE, /brokeAway/u);
  });

  it("#5892: reads the helper's job report and lets it go on only outside a job GOAT's tree made or one killing on close", () => {
    assert.deepEqual(parseWindowsHelperJobReport("job 4711 none"), { pid: 4711, facts: { kind: "none" } });
    assert.deepEqual(parseWindowsHelperJobReport("job 4711 unreadable"), { pid: 4711, facts: { kind: "unreadable" } });
    assert.deepEqual(parseWindowsHelperJobReport("job 4711 0x00002800 1"), { pid: 4711, facts: { kind: "job", limitFlags: 0x2800, holdsApp: true } });
    for (const other of ["4711", "busy 4711", "job 0 none", "job 4711 0x2000 1", "job 4711 0x00002000 2", "job 4711 none extra"]) {
      assert.equal(parseWindowsHelperJobReport(other), null, other);
    }
    const job = (limitFlags: number, holdsApp: boolean) => ({ kind: "job", limitFlags, holdsApp }) as const;
    assert.equal(windowsHelperJobVerdict({ kind: "none" }), null);
    // explorer.exe's job, which GOAT was started in, with no kill on close: GOAT quitting closes none of its handles.
    assert.equal(windowsHelperJobVerdict(job(0, true)), null);
    assert.equal(windowsHelperJobVerdict(job(0x0800, true)), null);
    assert.match(windowsHelperJobVerdict(job(WINDOWS_JOB_LIMIT_KILL_ON_JOB_CLOSE, true)) ?? "", /ends every process in it when the job closes/u);
    // A job without GOAT's own process was made inside GOAT's tree; its enclosing jobs are unseen, so even one that
    // does not kill on close is refused.
    for (const flags of [WINDOWS_JOB_LIMIT_KILL_ON_JOB_CLOSE, 0]) {
      assert.match(windowsHelperJobVerdict(job(flags, false)) ?? "", /a job GOAT's own processes made/u);
    }
    assert.match(windowsHelperJobVerdict({ kind: "unreadable" }) ?? "", /cannot tell whether it would end with GOAT/u);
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

  it("the start outside the job goes through Windows' process service, with GOAT's environment and no window", async () => {
    const { EventEmitter } = await import("node:events");
    const { PassThrough } = await import("node:stream");
    const calls: Array<{ args: readonly string[]; env: NodeJS.ProcessEnv }> = [];
    const spawnFake = ((_file: string, args: readonly string[], options: { env: NodeJS.ProcessEnv }) => {
      const child = Object.assign(new EventEmitter(), { stdout: new PassThrough() });
      calls.push({ args, env: options.env });
      setImmediate(() => { child.stdout.write("pid 91\r\n"); child.emit("close", 0); });
      return child;
    }) as unknown as Parameters<typeof startWindowsHelperOutsideJob>[3];
    assert.equal(await startWindowsHelperOutsideJob("C:\\p s.exe", ["-File", "C:\\x y.ps1"], { SystemRoot: "C:\\Windows" }, spawnFake), 91);
    assert.deepEqual(calls[0]!.args, ["-NoProfile", "-NonInteractive", "-Command", WINDOWS_HELPER_OUTSIDE_JOB_SCRIPT]);
    assert.equal(calls[0]!.env["GOAT_UPDATE_PROGRAM"], "C:\\p s.exe");
    assert.equal(calls[0]!.env["GOAT_UPDATE_ARGUMENTS"], '"-File" "C:\\x y.ps1"');
    const script = WINDOWS_HELPER_OUTSIDE_JOB_SCRIPT;
    assert.doesNotMatch(script, /"/u, "PowerShell 5.1 parses quotes in -Command again");
    assert.match(script, /Win32_Process -MethodName Create/u);
    assert.match(script, /ShowWindow=\[uint16\]0/u);
    assert.match(script, /EnvironmentVariables=/u);
    assert.ok(script.indexOf("Remove-Item Env:GOAT_UPDATE_PROGRAM") < script.indexOf("Get-ChildItem Env:"), "the helper gets none of the launcher's own variables");
    assert.match(script, /ReturnValue -ne 0/u);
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

