// Real-Windows end-to-end check of the desktop updater's Windows path: the NSIS installer from
// buildWindowsNsisScript and the PowerShell helper from apps/desktop/src/updates/windowsUpdateInstaller.ts, run for
// real against a probe app. The probe installs as "GOAT 2 Probe (E2E)" with registry entries, a URL scheme and a setup
// lock of its own and leaves the user PATH alone (windows-probe-installer.ts), so a GOAT install on the same machine is
// never touched. Windows only; needs makensis (a portable NSIS zip is enough) and the .NET Framework C# compiler that
// ships with Windows.
//
//   node scripts/release/windows-update-e2e.ts --makensis <path to makensis.exe>
//
// Scratch: %USERPROFILE%\.cache\goat2\scratch\windows-update\e2e (wiped at start). Removes the probe install at the end.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { copyFile, lstat, mkdir, readdir, readFile, rm, stat, symlink, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";
import {
  createNodeInPlaceUpdateDeps,
  helperEnvironment,
} from "../../apps/desktop/src/updates/applyVerifiedUpdate.ts";
import {
  buildWindowsHelperArgs,
  parseWindowsHelperJobReport,
  readWindowsInstallResult,
  resolveWindowsPowerShell,
  startWindowsUpdateInstall,
  WINDOWS_HELPER_LOCK_FILENAME,
  WINDOWS_HELPER_LOG_FILENAME,
  WINDOWS_HELPER_RESULT_FILENAME,
  WINDOWS_HELPER_SCRIPT_FILENAME,
  WINDOWS_INSTALL_HELPER_SCRIPT,
  type WindowsInstallIdentity,
} from "../../apps/desktop/src/updates/windowsUpdateInstaller.ts";
import { UpdateDiagnostic } from "../../apps/desktop/src/updates/UpdateDiagnostic.ts";
import {
  buildWindowsNsisScript,
  buildWindowsUninstallCloseScript,
  collectWindowsUninstallInventory,
  windowsInstalledPrograms,
  WINDOWS_UNINSTALL_CLOSE_SCRIPT,
  WINDOWS_UPDATE_FOLDER_MARKER,
  WINDOWS_UPDATE_FOLDER_MARKER_TEXT,
} from "./windows-nsis-script.ts";
import { isolateInstallerScript } from "./windows-probe-installer.ts";

const APP = "GOAT 2 Probe (E2E)";
const IDENTITY: WindowsInstallIdentity = { appName: APP, exeName: APP + ".exe", regKey: "GOAT2UpdateProbe" };
const PROBE = { regKey: IDENTITY.regKey, id: "goat2-update-probe", clsid: "{5E0B9C52-7B0D-4E0C-9D55-60A7E2E20001}" };
const UNINSTALL_KEY = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\" + IDENTITY.regKey;

function argValue(flag: string): string {
  const index = process.argv.indexOf(flag);
  const value = index >= 0 ? process.argv[index + 1] : undefined;
  if (value === undefined) throw new Error("missing " + flag);
  return value;
}

/** Runs a program with an argv array and resolves with its exit code. */
function run(file: string, args: readonly string[], timeoutMs = 300_000): Promise<number> {
  return new Promise((resolveRun, reject) => {
    const child = spawn(file, [...args], { stdio: "ignore", windowsHide: true });
    const timer = setTimeout(() => {
      child.kill();
      reject(new Error(file + " did not finish within " + timeoutMs + " ms"));
    }, timeoutMs);
    child.once("error", reject);
    child.once("exit", (code) => {
      clearTimeout(timer);
      resolveRun(code ?? -1);
    });
  });
}

function runOutput(file: string, args: readonly string[]): Promise<{ code: number; stdout: string }> {
  return new Promise((resolveRun, reject) => {
    const child = spawn(file, [...args], { stdio: ["ignore", "pipe", "ignore"], windowsHide: true });
    const stdoutChunks: string[] = [];
    child.stdout.on("data", (chunk) => { stdoutChunks.push(String(chunk)); });
    child.once("error", reject);
    child.once("exit", (code) => resolveRun({ code: code ?? -1, stdout: stdoutChunks.join("") }));
  });
}

async function waitFor<T>(what: string, probe: () => Promise<T | undefined>, timeoutMs: number): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = await probe();
    if (value !== undefined) return value;
    if (Date.now() > deadline) throw new Error("timed out after " + timeoutMs + " ms waiting for " + what);
    await new Promise((r) => setTimeout(r, 250));
  }
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function kill(pid: number): void {
  try {
    process.kill(pid);
  } catch {
    // Already gone.
  }
}

async function listTree(root: string, rel = ""): Promise<string[]> {
  const out: string[] = [];
  for (const entry of await readdir(join(root, rel), { withFileTypes: true })) {
    const child = rel === "" ? entry.name : rel + "\\" + entry.name;
    if (entry.isDirectory()) out.push(...(await listTree(root, child)));
    else out.push(child);
  }
  return out.sort();
}

async function regValue(name: string): Promise<string | undefined> {
  const { code, stdout } = await runOutput("reg.exe", ["query", UNINSTALL_KEY, "/v", name]);
  if (code !== 0) return undefined;
  const match = new RegExp("\\s" + name + "\\s+REG_\\w+\\s+(.*)").exec(stdout);
  return match?.[1]?.trim();
}

const PROBE_SOURCE = [
  "using System; using System.IO; using System.Threading;",
  "class Probe {",
  "  static int Main(string[] args) {",
  '    string role = args.Length > 0 ? args[0] : "app";',
  '    int pid = System.Diagnostics.Process.GetCurrentProcess().Id;',
  '    File.WriteAllText(Path.Combine(@"MARKERS", role + "-VERSION-" + pid + ".txt"), Environment.GetEnvironmentVariable("GOAT2_DATA_DIR") ?? "");',
  "    Thread.Sleep(600000);",
  "    return 0;",
  "  }",
  "}",
].join("\r\n");
const FAILING_SETUP_SOURCE = "class FailingSetup { static int Main(string[] args) { return 7; } }";

async function compile(csc: string, source: string, outExe: string): Promise<void> {
  const sourcePath = outExe + ".cs";
  await mkdir(join(outExe, ".."), { recursive: true });
  await writeFile(sourcePath, source);
  assert.equal(await run(csc, ["/nologo", "/target:winexe", "/out:" + outExe, sourcePath]), 0, "csc " + outExe);
}

async function markers(markerDir: string, prefix: string): Promise<number[]> {
  const names = await readdir(markerDir).catch(() => [] as string[]);
  return names
    .filter((name) => name.startsWith(prefix + "-"))
    .map((name) => Number.parseInt(name.slice(prefix.length + 1), 10))
    .filter((pid) => Number.isInteger(pid));
}

async function waitForNewMarker(markerDir: string, prefix: string, known: readonly number[], timeoutMs: number): Promise<number> {
  return waitFor(
    prefix + " to start",
    async () => (await markers(markerDir, prefix)).find((pid) => !known.includes(pid) && alive(pid)),
    timeoutMs,
  );
}

async function main(): Promise<void> {
  if (process.platform !== "win32") throw new Error("windows-update-e2e runs on Windows only");
  const makensis = argValue("--makensis");
  const localAppData = process.env["LOCALAPPDATA"];
  const systemRoot = process.env["SystemRoot"] ?? "C:\\Windows";
  assert.ok(localAppData, "LOCALAPPDATA is not set");
  const csc = join(systemRoot, "Microsoft.NET", "Framework64", "v4.0.30319", "csc.exe");
  assert.ok(existsSync(csc), "the .NET Framework C# compiler is missing: " + csc);

  const scratch = join(homedir(), ".cache", "goat2", "scratch", "windows-update", "e2e");
  const installDir = join(localAppData, "Programs", APP);
  const installedExe = join(installDir, IDENTITY.exeName);
  const markerDir = join(scratch, "markers");
  const updatesDir = join(scratch, "user data (x)", "updates");
  const dataDir = join(scratch, "GOAT data [QA]");
  const started: number[] = [];

  const cleanup = async () => {
    for (const name of await readdir(markerDir).catch(() => [] as string[])) {
      const pid = Number.parseInt(name.split("-").pop() ?? "", 10);
      if (Number.isInteger(pid)) kill(pid);
    }
    for (const pid of started) kill(pid);
    await new Promise((r) => setTimeout(r, 1_000));
    if (existsSync(join(installDir, "Uninstall.exe"))) {
      await run(join(installDir, "Uninstall.exe"), ["/S"]);
      await waitFor("the probe uninstall", async () => (existsSync(installDir) ? undefined : true), 60_000).catch(() => undefined);
    }
    for (const leftover of [installDir, installDir + ".update-new", installDir + ".update-old"]) {
      await rm(leftover, { recursive: true, force: true });
    }
    await run("reg.exe", ["delete", UNINSTALL_KEY, "/f"]).catch(() => undefined);
    const appData = process.env["APPDATA"];
    if (appData) await rm(join(appData, "Microsoft", "Windows", "Start Menu", "Programs", APP + ".lnk"), { force: true });
  };

  await cleanup();
  await rm(scratch, { recursive: true, force: true });
  await mkdir(markerDir, { recursive: true });
  await mkdir(join(updatesDir, "cache"), { recursive: true });
  try {
    // Two probe releases: v1 holds a file v2 no longer ships.
    const setups: Record<string, string> = {};
    for (const version of ["1", "2"]) {
      const exe = join(scratch, "build", "v" + version, "probe.exe");
      await compile(csc, PROBE_SOURCE.replaceAll("MARKERS", markerDir).replaceAll("VERSION", "v" + version), exe);
      const stage = join(scratch, "stage" + version, "app");
      await mkdir(join(stage, "resources", "bin"), { recursive: true });
      await copyFile(exe, join(stage, IDENTITY.exeName));
      await copyFile(exe, join(stage, "resources", "bin", "probe-host.exe"));
      // #4766: herdr-core and the console host its holders start, where a GOAT install ships them.
      await mkdir(join(stage, "resources", "bin", "conpty", "x64"), { recursive: true });
      await copyFile(exe, join(stage, "resources", "bin", "hc.exe"));
      await copyFile(exe, join(stage, "resources", "bin", "conpty", "x64", "OpenConsole.exe"));
      await writeFile(join(stage, "resources", version === "1" ? "old-only.dll" : "new-only.dll"), "v" + version);
      const setup = join(updatesDir, "cache", "GOAT-2-probe-" + version + ".0.0-win-x64-setup.exe");
      const programs = windowsInstalledPrograms(await collectWindowsUninstallInventory(stage));
      await writeFile(join(stage, ...WINDOWS_UNINSTALL_CLOSE_SCRIPT.split("\\")), buildWindowsUninstallCloseScript(IDENTITY.exeName, programs));
      const nsi = isolateInstallerScript(buildWindowsNsisScript({
        appName: APP,
        exeName: IDENTITY.exeName,
        version: version + ".0.0",
        channel: "nightly",
        arch: process.arch === "arm64" ? "arm64" : "x64",
        stageDir: stage,
        outputExePath: setup,
        uninstallInventory: await collectWindowsUninstallInventory(stage),
      }), PROBE);
      const nsiPath = join(scratch, "probe-" + version + ".nsi");
      await writeFile(nsiPath, nsi);
      assert.equal(await run(makensis, ["/V2", nsiPath]), 0, "makensis v" + version);
      setups[version] = setup;
    }
    const failingSetup = join(updatesDir, "cache", "failing-setup.exe");
    await compile(csc, FAILING_SETUP_SOURCE, failingSetup);
    const shippedFiles = ["resources\\bin\\probe-host.exe", "resources\\bin\\hc.exe", "resources\\bin\\conpty\\x64\\OpenConsole.exe", WINDOWS_UNINSTALL_CLOSE_SCRIPT];
    const v1Files = [IDENTITY.exeName, "Uninstall.exe", ...shippedFiles, "resources\\old-only.dll"].sort();
    const v2Files = [IDENTITY.exeName, "Uninstall.exe", ...shippedFiles, "resources\\new-only.dll"].sort();

    // 0. Fresh silent install.
    assert.equal(await run(setups["1"] as string, ["/S"]), 0, "fresh install exit code");
    assert.deepEqual(await listTree(installDir), v1Files);
    assert.equal(await regValue("DisplayVersion"), "1.0.0");
    console.log("PASS 0 fresh /S install");

    // 1. One-click update: the app and its host run from the install folder; the helper waits for both, installs
    //    v2 silently and starts it.
    const app = spawn(installedExe, [], { detached: true, stdio: "ignore" });
    const host = spawn(join(installDir, "resources", "bin", "probe-host.exe"), ["host"], { detached: true, stdio: "ignore" });
    started.push(app.pid as number, host.pid as number);
    const appV1 = await waitForNewMarker(markerDir, "app-v1", [], 30_000);
    const hostV1 = await waitForNewMarker(markerDir, "host-v1", [], 30_000);
    const handoff = await startWindowsUpdateInstall(
      {
        setupPath: setups["2"] as string,
        expectedSetupSha256: createHash("sha256").update(await readFile(setups["2"] as string)).digest("hex"),
        updatesDir,
        processId: appV1,
        hostProcessId: hostV1,
        execPath: installedExe,
        identity: IDENTITY,
        relaunchDataDir: dataDir,
        env: helperEnvironment(process.env),
        waitSeconds: 120,
      },
      createNodeInPlaceUpdateDeps(),
    );
    assert.ok(handoff.helperPid !== undefined && alive(handoff.helperPid), "the helper runs after the hand-off");
    await new Promise((r) => setTimeout(r, 3_000));
    assert.deepEqual(await listTree(installDir), v1Files, "nothing changes while the app runs");
    kill(appV1);
    await new Promise((r) => setTimeout(r, 3_000));
    assert.deepEqual(await listTree(installDir), v1Files, "nothing changes while the host runs");
    kill(hostV1);
    const appV2 = await waitForNewMarker(markerDir, "app-v2", [], 120_000);
    assert.equal(await readFile(join(markerDir, "app-v2-" + appV2 + ".txt"), "utf8"), dataDir);
    await waitFor("the helper to exit", async () => (alive(handoff.helperPid as number) ? undefined : true), 30_000);
    assert.deepEqual(await listTree(installDir), v2Files, "no file of v1 survives");
    assert.equal(existsSync(installDir + ".update-new") || existsSync(installDir + ".update-old"), false);
    assert.equal(await regValue("DisplayVersion"), "2.0.0");
    assert.equal(await regValue("InstallLocation"), installDir);
    assert.match(await readFile(join(updatesDir, WINDOWS_HELPER_LOG_FILENAME), "utf8"), /update installed; starting the new version/);
    console.log("PASS 1 update: waited for app and host, installed v2 silently, started v2 in the original data folder");

    // 2. The installer refuses while the app runs and changes nothing.
    assert.equal(await run(setups["1"] as string, ["/S"]), 4, "installer exit code while the app runs");
    assert.deepEqual(await listTree(installDir), v2Files);
    assert.equal(await regValue("DisplayVersion"), "2.0.0");
    assert.equal(existsSync(installDir + ".update-new"), false);
    console.log("PASS 2 installer exits 4 and keeps the install while the app runs");

    const powershell = resolveWindowsPowerShell(process.env);
    // Starts the helper directly (short wait bounds) and resolves once it wrote its ready marker, i.e. it has recorded
    // the processes it waits for; the returned promise is its exit code.
    const runHelper = async (setupPath: string, waitPids: number[], waitSeconds: number) => {
      const readyPath = join(updatesDir, "e2e.ready");
      const goPath = join(updatesDir, "e2e.go");
      await rm(readyPath, { force: true });
      // startWindowsUpdateInstall removes its own per-start script once the helper answered (#4764): write one here.
      const scriptPath = join(updatesDir, WINDOWS_HELPER_SCRIPT_FILENAME);
      await writeFile(scriptPath, "\uFEFF" + WINDOWS_INSTALL_HELPER_SCRIPT.replaceAll("\n", "\r\n"), "utf8");
      const exit = run(
        powershell,
        buildWindowsHelperArgs({
          scriptPath,
          setupPath,
          expectedSetupSha256: createHash("sha256").update(await readFile(setupPath)).digest("hex"),
          waitPids,
          identity: IDENTITY,
          currentExe: installedExe,
          logPath: join(updatesDir, WINDOWS_HELPER_LOG_FILENAME),
          readyPath,
          goPath,
          lockPath: join(updatesDir, WINDOWS_HELPER_LOCK_FILENAME),
          resultPath: join(updatesDir, WINDOWS_HELPER_RESULT_FILENAME),
          waitSeconds,
          relaunchDataDir: dataDir,
        }),
      );
      // The helper first reports its job and waits for GOAT's go (#5892); this harness lets every job pass.
      const marker = () => readFile(readyPath, "utf8").catch(() => "");
      const helper = await waitFor("the helper's job report", async () => parseWindowsHelperJobReport((await marker()).trim()) ?? undefined, 60_000);
      await writeFile(goPath, "go " + helper.pid, "utf8");
      await waitFor("the helper's ready marker", async () => ((await marker()).trim() === String(helper.pid) ? true : undefined), 60_000);
      await rm(goPath, { force: true });
      return { exit };
    };

    // 3. A process other than the app keeps running from the install folder: the helper gives up, leaves the install,
    //    and starts the app again because the app itself has quit.
    const stray = spawn(join(installDir, "resources", "bin", "probe-host.exe"), ["host"], { detached: true, stdio: "ignore" });
    started.push(stray.pid as number);
    const strayPid = await waitForNewMarker(markerDir, "host-v2", [], 30_000);
    const timedOut = await runHelper(setups["1"] as string, [appV2], 5);
    kill(appV2);
    assert.equal(await timedOut.exit, 2, "helper exit code when the folder stays busy");
    const relaunched = await waitForNewMarker(markerDir, "app-v2", [appV2], 30_000);
    assert.deepEqual(await listTree(installDir), v2Files);
    kill(strayPid);
    console.log("PASS 3 helper times out on a busy folder, keeps the install and starts the app again");

    // 4. The installer fails: the helper keeps the install and starts the previous app.
    const failed = await runHelper(failingSetup, [relaunched], 30);
    kill(relaunched);
    assert.equal(await failed.exit, 5, "helper exit code when the installer fails");
    const afterFailure = await waitForNewMarker(markerDir, "app-v2", [appV2, relaunched], 30_000);
    assert.equal(await readFile(join(markerDir, "app-v2-" + afterFailure + ".txt"), "utf8"), dataDir);
    kill(afterFailure);
    assert.deepEqual(await listTree(installDir), v2Files);
    assert.match(await readFile(join(updatesDir, WINDOWS_HELPER_LOG_FILENAME), "utf8"), /exit code 7/);
    assert.deepEqual(await readWindowsInstallResult(updatesDir), {
      installerExitCode: 7,
      folder: installDir + ".update-old",
      helperExitCode: 5,
      reason: "installer",
    });
    console.log("PASS 4 failed installer: install kept, previous app started again in the original data folder");

    // 6. #4262: files no uninstaller knows (left in the helper folders by an earlier in-place install) never leave a
    //    folder beside the install, and the next update runs.
    const oldDir = installDir + ".update-old";
    const newDir = installDir + ".update-new";
    const stale = ["resources\\forge-helper\\node_modules\\old-dep\\index.js", "resources\\forge-helper\\stale.js"];
    for (const rel of stale) {
      await mkdir(join(installDir, rel, ".."), { recursive: true });
      await writeFile(join(installDir, rel), "stale");
    }
    assert.equal(await run(setups["1"] as string, ["/S"]), 0, "update over an install holding unknown files");
    assert.deepEqual(await listTree(installDir), v1Files);
    assert.equal(existsSync(oldDir) || existsSync(newDir), false, "nothing is left beside the install");
    console.log("PASS 6 #4262 unknown files in the old install leave no folder beside it");

    // 7. A folder an earlier run marked is removed with files no uninstaller knows; a junction inside it is removed as
    //    a link and what it points to stays; an empty marker (first swap installer) counts as marked.
    const photos = join(scratch, "photos (keep)");
    await mkdir(photos, { recursive: true });
    await writeFile(join(photos, "holiday.jpg"), "keep me");
    await mkdir(join(oldDir, "resources", "forge-helper"), { recursive: true });
    await writeFile(join(oldDir, WINDOWS_UPDATE_FOLDER_MARKER), WINDOWS_UPDATE_FOLDER_MARKER_TEXT);
    await writeFile(join(oldDir, "resources", "forge-helper", "left.js"), "stale");
    await symlink(photos, join(oldDir, "resources", "forge-helper", "cache"), "junction");
    assert.ok((await lstat(join(oldDir, "resources", "forge-helper", "cache"))).isSymbolicLink(), "a junction was made");
    await mkdir(join(newDir, "resources"), { recursive: true });
    await writeFile(join(newDir, WINDOWS_UPDATE_FOLDER_MARKER), "");
    await writeFile(join(newDir, "resources", "half-unpacked.asar"), "x");
    assert.equal(await run(setups["2"] as string, ["/S"]), 0, "update with marked leftovers beside the install");
    assert.deepEqual(await listTree(installDir), v2Files);
    assert.equal(existsSync(oldDir) || existsSync(newDir), false, "marked leftovers are removed");
    assert.equal(await readFile(join(photos, "holiday.jpg"), "utf8"), "keep me", "nothing a junction points to is deleted");
    console.log("PASS 7 marked leftovers removed, junction target kept");

    // 8. A folder the installer did not make: the desktop refuses before quitting and names it; run anyway, the
    //    installer exits 6 without touching it and the helper records the folder for the app to show.
    await mkdir(oldDir, { recursive: true });
    await writeFile(join(oldDir, "notes.txt"), "mine");
    const refused = await startWindowsUpdateInstall(
      {
        setupPath: setups["1"] as string,
        expectedSetupSha256: createHash("sha256").update(await readFile(setups["1"] as string)).digest("hex"),
        updatesDir,
        processId: process.pid,
        execPath: installedExe,
        identity: IDENTITY,
        env: helperEnvironment(process.env),
      },
      createNodeInPlaceUpdateDeps(),
    ).then(
      () => assert.fail("the update must be refused before GOAT quits"),
      (error: unknown) => error,
    );
    assert.ok(refused instanceof UpdateDiagnostic && refused.message.includes(oldDir), String(refused));
    assert.equal(await run(setups["1"] as string, ["/S"]), 6, "installer exit code with an unmarked folder beside the install");
    assert.deepEqual(await listTree(oldDir), ["notes.txt"]);
    assert.deepEqual(await listTree(installDir), v2Files);
    const appBefore = spawn(installedExe, [], { detached: true, stdio: "ignore" });
    started.push(appBefore.pid as number);
    const appRunning = await waitForNewMarker(markerDir, "app-v2", [appV2, relaunched, afterFailure], 30_000);
    const blocked = await runHelper(setups["1"] as string, [appRunning], 30);
    kill(appRunning);
    assert.equal(await blocked.exit, 5, "helper exit code when the installer exits 6");
    const afterBlocked = await waitForNewMarker(markerDir, "app-v2", [appV2, relaunched, afterFailure, appRunning], 30_000);
    kill(afterBlocked);
    assert.deepEqual(await readWindowsInstallResult(updatesDir), { installerExitCode: 6, folder: oldDir, helperExitCode: 5, reason: "installer" });
    assert.deepEqual(await listTree(oldDir), ["notes.txt"]);
    await rm(oldDir, { recursive: true, force: true });
    console.log("PASS 8 unmarked folder: refused before quitting, installer exit 6, helper recorded the folder");

    // 9. #4766: herdr-core (resources\bin\hc.exe: its core and holders) and the console host its holders start keep
    //    running from the install folder after the app quits (a core from before #4766, or one started from the bundled
    //    hc). The helper ends them by their shipped paths. A same-named hc.exe in another folder under the install folder
    //    is not GOAT's: it keeps running and is named as what blocks the update; without it the update installs.
    const shippedHc = join(installDir, "resources", "bin", "hc.exe");
    const shippedConsole = join(installDir, "resources", "bin", "conpty", "x64", "OpenConsole.exe");
    const nestedDir = join(installDir, "resources", "nested");
    await mkdir(nestedDir, { recursive: true });
    await copyFile(shippedHc, join(nestedDir, "hc.exe"));
    const startProbe = async (file: string, role: string, known: readonly number[]) => {
      const child = spawn(file, [role], { detached: true, stdio: "ignore" });
      started.push(child.pid as number);
      return waitForNewMarker(markerDir, role + "-v2", known, 30_000);
    };
    const appsSoFar = [appV2, relaunched, afterFailure, appRunning, afterBlocked];
    const appKept = await startProbe(installedExe, "app", appsSoFar);
    const core = await startProbe(shippedHc, "hc", []);
    const consoleHost = await startProbe(shippedConsole, "console", []);
    const nested = await startProbe(join(nestedDir, "hc.exe"), "nested", []);
    const kept = await runHelper(setups["1"] as string, [appKept], 10);
    kill(appKept);
    assert.equal(await kept.exit, 2, "a same-named process outside the shipped paths still blocks the update");
    assert.equal(alive(core) || alive(consoleHost), false, "the shipped hc and OpenConsole were ended");
    assert.ok(alive(nested), "the nested hc.exe is not GOAT's and keeps running");
    const keptResult = await readWindowsInstallResult(updatesDir);
    assert.equal(keptResult?.helperExitCode, 2);
    assert.equal(keptResult?.reason, "blocked");
    assert.equal(keptResult?.blocker, "hc (pid " + nested + ")", "the person is told what still runs");
    assert.deepEqual(await listTree(installDir), [...v2Files, "resources\\nested\\hc.exe"].sort());
    const keptRelaunch = await waitForNewMarker(markerDir, "app-v2", [...appsSoFar, appKept], 30_000);
    kill(keptRelaunch);
    kill(nested);
    await waitFor("the nested hc to exit", async () => (alive(nested) ? undefined : true), 30_000);
    // Windows can hold the file of a program that just ended for a moment.
    await rm(nestedDir, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
    const appSwept = await startProbe(installedExe, "app", [...appsSoFar, appKept, keptRelaunch]);
    const coreAgain = await startProbe(shippedHc, "hc", [core]);
    const consoleAgain = await startProbe(shippedConsole, "console", [consoleHost]);
    const swept = await runHelper(setups["1"] as string, [appSwept], 60);
    kill(appSwept);
    assert.equal(await swept.exit, 0, "the update installs once only the shipped sidecars ran");
    assert.equal(alive(coreAgain) || alive(consoleAgain), false, "the shipped hc and OpenConsole were ended");
    assert.deepEqual(await listTree(installDir), v1Files);
    assert.equal(await regValue("DisplayVersion"), "1.0.0");
    const sweepLog = await readFile(join(updatesDir, WINDOWS_HELPER_LOG_FILENAME), "utf8");
    assert.match(sweepLog, /stopping lingering owned sidecar .*\\resources\\bin\\hc\.exe \(pid \d+\)/);
    assert.match(sweepLog, /stopping lingering owned sidecar .*\\conpty\\x64\\OpenConsole\.exe \(pid \d+\)/);
    assert.doesNotMatch(sweepLog, /stopping lingering owned sidecar .*\\resources\\nested\\/);
    kill(await waitForNewMarker(markerDir, "app-v1", [appV1], 30_000));
    console.log("PASS 9 #4766 shipped hc and OpenConsole ended by path, a nested hc.exe left and named, then installed");

    // 5. Uninstall removes what the update installed.
    await new Promise((r) => setTimeout(r, 1_000));
    assert.equal(await run(join(installDir, "Uninstall.exe"), ["/S"]), 0);
    await waitFor("the uninstall to remove the folder", async () => (existsSync(installDir) ? undefined : true), 60_000);
    assert.equal(await regValue("DisplayVersion"), undefined);
    console.log("PASS 5 uninstall removes the updated install and its uninstall entry");
    console.log("helper log:\n" + (await readFile(join(updatesDir, WINDOWS_HELPER_LOG_FILENAME), "utf8")));
    await stat(scratch);
  } finally {
    await cleanup();
    await rm(scratch, { recursive: true, force: true });
  }
}

await main();
