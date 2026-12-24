import assert from "node:assert/strict";
import { type ChildProcess, spawn, spawnSync } from "node:child_process";
import { closeSync, existsSync, openSync, readFileSync } from "node:fs";
import { copyFile, cp, mkdir, mkdtemp, readdir, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, it } from "node:test";
import { cleanHostTestEnv } from "../../apps/desktop/src/test-fixtures/cleanTestEnv.ts";
import {
  buildWindowsNsisScript,
  buildWindowsUninstallCloseScript,
  collectWindowsUninstallInventory,
  windowsInstalledPrograms,
  WINDOWS_UNINSTALL_CLOSE_SCRIPT,
} from "./windows-nsis-script.ts";

// The generated installer, compiled by the real makensis and, with GOAT2_NSIS_WINE=<wine>, run under Wine: file locks,
// shortcuts and registry entries that the section model (windows-nsis-test-model.ts) only imitates. Needs makensis on
// PATH, and for the Wine part an X display (xvfb-run). Wine has no PowerShell, which is the restricted machine the
// uninstaller must also work on. The Wine part installs under names of its own in a prefix it creates and deletes.
const APP = "GOAT 2 (Nightly)";
const EXE = APP + ".exe";
const PEN = "resources/bin/goat2-pen.exe";
const VERSION = "0.2.0-nightly.20261224.1";
const wine = process.env["GOAT2_NSIS_WINE"];
const hasMakensis = spawnSync("makensis", ["-VERSION"], { stdio: "ignore" }).status === 0;

function makensis(script: string): string {
  const run = spawnSync("makensis", ["-V2", script], { encoding: "utf8" });
  assert.equal(run.status, 0, run.stdout + run.stderr);
  return run.stdout + run.stderr;
}

/** A program that shows nothing and ends by itself after ten minutes. */
async function buildSleeper(dir: string): Promise<string> {
  const exe = join(dir, "sleeper.exe");
  const script = join(dir, "sleeper.nsi");
  const lines = ["Unicode True", "SilentInstall silent", "RequestExecutionLevel user", "OutFile \"" + exe + "\"", "Section", "Sleep 600000", "SectionEnd", ""];
  await writeFile(script, lines.join("\n"));
  makensis(script);
  return exe;
}

async function buildSetup(root: string, stageName = "stage"): Promise<{ readonly setup: string; readonly warnings: string }> {
  const sleeper = await buildSleeper(root);
  const stage = join(root, stageName);
  await mkdir(join(stage, "resources", "bin"), { recursive: true });
  for (const rel of [EXE, "resources/bin/goat2-host.exe", PEN]) await copyFile(sleeper, join(stage, rel));
  await writeFile(join(stage, "resources", "app.asar"), "asar");
  await writeFile(join(stage, "LICENSE.electron.txt"), "license");
  const programs = windowsInstalledPrograms(await collectWindowsUninstallInventory(stage));
  await writeFile(join(stage, ...WINDOWS_UNINSTALL_CLOSE_SCRIPT.split("\\")), buildWindowsUninstallCloseScript(EXE, programs));
  const setup = join(root, "setup.exe");
  const script = join(root, "installer.nsi");
  await writeFile(
    script,
    buildWindowsNsisScript({
      appName: APP,
      exeName: EXE,
      version: VERSION,
      channel: "nightly",
      arch: "x64",
      stageDir: stage,
      outputExePath: setup,
      uninstallInventory: await collectWindowsUninstallInventory(stage),
    }),
  );
  return { setup, warnings: makensis(script) };
}

describe("the generated installer compiles", { skip: hasMakensis ? false : "needs makensis" }, () => {
  it("packs a stage whose path holds a dollar sign and leaves no variable or function unresolved", async () => {
    const root = await mkdtemp(join(tmpdir(), "goat2-nsis-compile-"));
    try {
      const { setup, warnings } = await buildSetup(root, "sta$INSTDIRge");
      assert.ok((await stat(setup)).size > 0);
      assert.doesNotMatch(warnings, /unknown variable|not referenced|not used: |uninstaller.*install function/iu, warnings);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });
});

describe("the generated installer under Wine", { skip: hasMakensis && wine ? false : "needs makensis and GOAT2_NSIS_WINE" }, () => {
  const INSTALL = "C:\\users\\" + (process.env["USER"] ?? "") + "\\AppData\\Local\\Programs\\" + APP;
  const UNINSTALL_KEY = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\GOAT2Nightly";
  const AUMID_KEY = "HKCU\\Software\\Classes\\AppUserModelId\\si.goat.goat2.nightly";
  const RUN_KEY = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
  const AUMID = "si.goat.goat2.nightly";
  let root = "";
  let setup = "";
  let env: NodeJS.ProcessEnv = {};
  const children: ChildProcess[] = [];
  const wineserver = join(dirname(wine ?? ""), "wineserver");

  const unix = (path: string): string => join(root, "prefix", "drive_c", ...path.slice("C:\\".length).split("\\"));
  const programs = (): string => unix("C:\\users\\" + (process.env["USER"] ?? "") + "\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs");
  const run = (args: readonly string[]): { readonly code: number | null; readonly out: string } => {
    // Output goes to a file: a service Wine starts on the way would keep a pipe open and this call waiting.
    const path = join(root, "output.txt");
    const output = openSync(path, "w");
    try {
      const child = spawnSync(wine as string, [...args], { env, stdio: ["ignore", output, "ignore"], timeout: 120_000 });
      assert.equal(child.error, undefined, args[0]);
      return { code: child.status, out: readFileSync(path, "utf8") };
    } finally {
      closeSync(output);
    }
  };
  /** Runs a command line through cmd.exe: _?= must stay unquoted, which wine's own argument quoting breaks. */
  const cmd = async (line: string): Promise<number | null> => {
    const file = join(root, "run.bat");
    await writeFile(file, "@echo off\r\n" + line + "\r\nexit /b %ERRORLEVEL%\r\n");
    return run(["cmd", "/c", file]).code;
  };
  const install = (): number | null => run([setup, "/S"]).code;
  const uninstall = (): Promise<number | null> => cmd("\"" + INSTALL + "\\Uninstall.exe\" /S _?=" + INSTALL);
  const reg = (key: string, name: string): string | null => {
    const query = run(["reg", "query", key, "/v", name]);
    return query.code === 0 ? (/REG_SZ\s+(.*?)\s*$/mu.exec(query.out)?.[1] ?? "") : null;
  };
  const files = async (): Promise<string[]> =>
    existsSync(unix(INSTALL)) ? (await readdir(unix(INSTALL), { recursive: true, withFileTypes: true })).filter((e) => e.isFile()).map((e) => e.name).sort() : [];
  const start = async (rel: string): Promise<ChildProcess> => {
    const child = spawn(wine as string, [INSTALL + "\\" + rel.replaceAll("/", "\\")], { env, stdio: "ignore" });
    children.push(child);
    const image = rel.split("/").at(-1) as string;
    const deadline = Date.now() + 20_000;
    // discipline-allow: test-wall-clock waits for the program to prove it started; nothing is timed against it.
    while (!run(["tasklist"]).out.includes(image)) assert.ok(Date.now() < deadline, image + " did not start");
    return child;
  };
  const stop = async (child: ChildProcess, image: string): Promise<void> => {
    run(["taskkill", "/F", "/IM", image]);
    if (child.exitCode === null && child.signalCode === null) await new Promise((done) => child.once("exit", done));
  };

  before(async () => {
    root = await mkdtemp(join(tmpdir(), "goat2-nsis-wine-"));
    env = cleanHostTestEnv({ WINEPREFIX: join(root, "prefix"), WINEDEBUG: "-all", WINEDLLOVERRIDES: "mscoree,mshtml=" });
    // One server for the whole run; it ends every Wine process of the prefix when it is stopped.
    spawnSync(wineserver, ["-p"], { env, stdio: "ignore" });
    assert.equal(run(["wineboot", "-i"]).code, 0);
    ({ setup } = await buildSetup(root));
    // Another copy of GOAT, in a folder of its own.
    await cp(join(root, "stage"), join(root, "prefix", "drive_c", "other"), { recursive: true });
  });
  after(async () => {
    spawnSync(wineserver, ["-k"], { env, stdio: "ignore", timeout: 30_000 });
    for (const child of children) child.kill("SIGKILL");
    await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  });

  it("uninstalls without PowerShell when nothing runs", async () => {
    assert.equal(install(), 0);
    assert.equal(reg(UNINSTALL_KEY, "InstallLocation"), INSTALL);
    assert.equal(await uninstall(), 0);
    assert.deepEqual(await files(), ["Uninstall.exe"]);
    assert.equal(reg(UNINSTALL_KEY, "InstallLocation"), null);
    assert.equal(existsSync(join(programs(), APP + ".lnk")), false);
  });

  it("exits 9 with every file in place while one bundled helper runs, and uninstalls once it ended", async () => {
    assert.equal(install(), 0);
    const all = await files();
    const pen = await start(PEN);
    const code = await uninstall();
    assert.ok(run(["tasklist"]).out.includes("goat2-pen.exe"), "the helper ended by itself, so this run proves nothing");
    assert.equal(code, 9);
    assert.deepEqual(await files(), all, "nothing was removed");
    assert.equal(reg(UNINSTALL_KEY, "InstallLocation"), INSTALL);
    await stop(pen, "goat2-pen.exe");
    assert.equal(await uninstall(), 0);
    assert.deepEqual(await files(), ["Uninstall.exe"]);
  });

  it("an update keeps a healthy Start Menu shortcut byte for byte and rewrites one that points elsewhere", async () => {
    assert.equal(install(), 0);
    const link = join(programs(), APP + ".lnk");
    const healthy = await stat(link);
    assert.equal(install(), 0);
    assert.equal((await stat(link)).mtimeMs, healthy.mtimeMs, "the update rewrote a healthy shortcut");
    const vbs = join(root, "link.vbs");
    const retarget = async (name: string, target: string): Promise<void> => {
      await writeFile(vbs, 'Set l = CreateObject("WScript.Shell").CreateShortcut(WScript.Arguments(0))\r\nl.TargetPath = WScript.Arguments(1)\r\nl.Save\r\n');
      const path = "C:\\users\\" + (process.env["USER"] ?? "") + "\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\" + name;
      assert.equal(run(["cscript", "//nologo", vbs, path, target]).code, 0);
    };
    await retarget(APP + ".lnk", "C:\\other\\" + EXE);
    const stale = await stat(link);
    assert.equal(install(), 0);
    assert.notEqual((await stat(link)).mtimeMs, stale.mtimeMs, "the update kept a shortcut to another folder");

    // Uninstall: our Electron.lnk goes, another app's stays, and so does a shortcut whose program still exists.
    await retarget("Electron.lnk", INSTALL + "\\" + EXE);
    await retarget(APP + ".lnk", "C:\\other\\" + EXE);
    assert.equal(await uninstall(), 0);
    assert.equal(existsSync(join(programs(), "Electron.lnk")), false);
    assert.equal(existsSync(link), true, "the shortcut of the copy that stays was removed");
    await rm(link);
  });

  it("removes only the entries that name this install", async () => {
    const entries = (exe: string): void => {
      for (const args of [
        [RUN_KEY, "/v", AUMID, "/d", "\"" + exe + "\""],
        [AUMID_KEY, "/v", "IconUri", "/d", exe],
        ["HKCU\\Software\\Classes\\goat2-nightly\\shell\\open\\command", "/ve", "/d", "\"" + exe + "\" -- \"%1\""],
      ]) assert.equal(run(["reg", "add", ...args, "/f"]).code, 0);
    };
    const present = (): boolean[] => [
      reg(RUN_KEY, AUMID) !== null,
      reg(AUMID_KEY, "IconUri") !== null,
      run(["reg", "query", "HKCU\\Software\\Classes\\goat2-nightly"]).code === 0,
    ];
    assert.equal(install(), 0);
    entries(INSTALL + "\\" + EXE);
    assert.equal(await uninstall(), 0);
    assert.deepEqual(present(), [false, false, false]);
    assert.equal(install(), 0);
    for (const exe of ["C:\\other\\" + EXE, "E:\\gone\\" + EXE]) {
      if (!existsSync(unix(INSTALL + "\\" + EXE))) assert.equal(install(), 0);
      entries(exe);
      assert.equal(await uninstall(), 0);
      assert.deepEqual(present(), [true, true, true], exe);
    }
  });

  it("a first install that cannot write one file exits 3, registers nothing and keeps the person's own file", async () => {
    const tools = join(root, "prefix", "drive_c", "tools");
    // A folder where a file of the package belongs.
    await mkdir(join(tools, "LICENSE.electron.txt"), { recursive: true });
    await writeFile(join(tools, "mine.txt"), "mine");
    assert.equal(await cmd("\"" + "Z:" + setup.replaceAll("/", "\\") + "\" /S /D=C:\\tools"), 3);
    assert.deepEqual((await readdir(tools)).sort(), ["LICENSE.electron.txt", "mine.txt"]);
    assert.equal(reg(UNINSTALL_KEY, "InstallLocation"), null);
  });
});
