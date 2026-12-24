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
import { WINDOWS_CLI_DIR, windowsCliLaunchers } from "./windows-cli-launcher.ts";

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

/** Stands in for goat2.exe: writes its command line beside itself and ends with code 7. */
async function buildCli(dir: string): Promise<string> {
  const exe = join(dir, "cli.exe");
  const script = join(dir, "cli.nsi");
  const lines = ["Unicode True", "SilentInstall silent", "RequestExecutionLevel user", "OutFile \"" + exe + "\"", "Section", '  FileOpen $0 "$EXEDIR\\ran.txt" w', "  FileWrite $0 $CMDLINE", "  FileClose $0", "  SetErrorLevel 7", "SectionEnd", ""];
  await writeFile(script, lines.join("\n"));
  makensis(script);
  return exe;
}

async function buildSetup(
  root: string,
  stageName = "stage",
  channel: "nightly" | "stable" = "nightly",
  change: (nsi: string) => string = (nsi) => nsi,
): Promise<{ readonly setup: string; readonly warnings: string }> {
  const appName = channel === "nightly" ? APP : "GOAT 2";
  const exeName = appName + ".exe";
  const sleeper = await buildSleeper(root);
  const stage = join(root, stageName);
  await mkdir(join(stage, "resources", "bin"), { recursive: true });
  for (const rel of [exeName, "resources/bin/goat2-host.exe", PEN]) await copyFile(sleeper, join(stage, rel));
  await copyFile(await buildCli(root), join(stage, "resources", "bin", "goat2.exe"));
  await mkdir(join(stage, ...WINDOWS_CLI_DIR.split("\\")), { recursive: true });
  for (const launcher of windowsCliLaunchers()) await writeFile(join(stage, ...launcher.rel.split("\\")), launcher.text);
  await writeFile(join(stage, "resources", "app.asar"), "asar");
  await writeFile(join(stage, "LICENSE.electron.txt"), "license");
  const programs = windowsInstalledPrograms(await collectWindowsUninstallInventory(stage));
  await writeFile(join(stage, ...WINDOWS_UNINSTALL_CLOSE_SCRIPT.split("\\")), buildWindowsUninstallCloseScript(exeName, programs));
  const setup = join(root, stageName === "stage" ? "setup.exe" : "setup-" + stageName.replaceAll("$", "") + ".exe");
  const script = join(root, "installer.nsi");
  await writeFile(
    script,
    change(buildWindowsNsisScript({
      appName,
      exeName,
      version: VERSION,
      channel,
      arch: "x64",
      stageDir: stage,
      outputExePath: setup,
      uninstallInventory: await collectWindowsUninstallInventory(stage),
    })),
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
    assert.equal(userPath(), null, "a setup that failed adds nothing to the PATH");
  });

  // The user PATH. Every value here is what a person may have, so each case compares the whole stored text and its type.
  const CLI = INSTALL + "\\resources\\cli";
  const STABLE = INSTALL.replace(APP, "GOAT 2");
  const STABLE_CLI = STABLE + "\\resources\\cli";
  const userPath = (): string | null => {
    const query = run(["reg", "query", "HKCU\\Environment", "/v", "Path"]);
    return query.code === 0 ? (/(REG_\w+) {4}(.*?)\r?\n/u.exec(query.out)?.slice(1).join(" ") ?? "") : null;
  };
  const setUserPath = async (value: string | null, type = "REG_EXPAND_SZ"): Promise<void> => {
    run(["reg", "delete", "HKCU\\Environment", "/v", "Path", "/f"]);
    if (value === null) return;
    if (type === "REG_SZ") {
      // Imported from a file: a value near the Windows limit does not fit on a command line.
      const file = join(root, "path.reg");
      await writeFile(file, "REGEDIT4\r\n\r\n[HKEY_CURRENT_USER\\Environment]\r\n\"Path\"=\"" + value.replaceAll("\\", "\\\\") + "\"\r\n");
      assert.equal(run(["reg", "import", file]).code, 0);
    } else assert.equal(run(["reg", "add", "HKCU\\Environment", "/v", "Path", "/t", type, "/d", value, "/f"]).code, 0);
  };
  const LONG = ["%USERPROFILE%\\bin", "C:\\" + "a".repeat(1500), ...Array.from({ length: 40 }, (_, i) => "C:\\Program Files (x86)\\Tool " + i + "\\bin"), "%GOAT_UNSET%\\x"].join(";");

  it("adds goat2 to the end of a long user PATH once, and an uninstall gives back exactly what was there", async () => {
    assert.ok(LONG.length > 2048);
    for (const [type, before] of [["REG_EXPAND_SZ", LONG], ["REG_SZ", LONG], ["REG_EXPAND_SZ", "C:\\one"]] as const) {
      await setUserPath(before, type);
      assert.equal(install(), 0);
      assert.equal(userPath(), type + " " + before + ";" + CLI);
      assert.equal(install(), 0, "an update");
      assert.equal(userPath(), type + " " + before + ";" + CLI, "an update adds no second entry");
      assert.equal(await uninstall(), 0);
      assert.equal(userPath(), type + " " + before);
    }
  });

  it("makes the user PATH when there is none and leaves none behind", async () => {
    await setUserPath(null);
    assert.equal(install(), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + CLI);
    // A new program gets the PATH from the registry: cmd finds the launcher, which passes arguments and the exit code on.
    const ran = unix(INSTALL + "\\resources\\bin\\ran.txt");
    assert.equal(run(["cmd", "/c", "goat2", "one", "two words", "50%"]).code, 7);
    assert.match(readFileSync(ran, "utf8"), /goat2\.exe"\s+one "two words" 50%/u);
    // In quotes and from another folder, where %~dp0 on its own names that folder.
    assert.equal(await cmd("cd /d C:\\\r\n\"goat2\" quoted"), 7);
    assert.match(readFileSync(ran, "utf8"), /goat2\.exe"\s+quoted/u);
    await rm(ran);
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), null);
  });

  it("knows its entry in every spelling and removes only that one", async () => {
    assert.equal(install(), 0);
    assert.equal(await cmd("for %%I in (\"" + CLI + "\") do @echo %%~sI> C:\\short.txt"), 0);
    const short = readFileSync(unix("C:\\short.txt"), "utf8").trim();
    assert.match(short, /~.*\\cli$/iu);
    const spellings = [short, CLI + "\\", CLI.toUpperCase(), "\"" + CLI + "\"", "%LOCALAPPDATA%\\Programs\\" + APP + "\\resources\\cli\\"];
    for (const mine of spellings) {
      const before = "C:\\one;" + mine + ";;C:\\two;" + CLI + "x;C:\\other\\resources\\cli";
      await setUserPath(before);
      assert.equal(install(), 0);
      assert.equal(userPath(), "REG_EXPAND_SZ " + before);
      assert.equal(await uninstall(), 0);
      assert.equal(userPath(), "REG_EXPAND_SZ C:\\one;;C:\\two;" + CLI + "x;C:\\other\\resources\\cli");
    }
    // A piece of a quoted entry that has a semicolon in it is not ours.
    const quoted = "\"D:\\x;" + CLI + "\";\"" + CLI + ";D:\\y\";C:\\one";
    await setUserPath(quoted);
    assert.equal(install(), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + quoted + ";" + CLI);
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + quoted);
    // Twice, first and last.
    await setUserPath(CLI + ";C:\\one;" + CLI);
    assert.equal(install(), 0);
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ C:\\one");
  });

  it("leaves a PATH it cannot extend safely as it is, and still installs", async () => {
    const full = "C:\\" + "b".repeat(32_700);
    await setUserPath(full, "REG_SZ");
    assert.equal(install(), 0);
    assert.equal(userPath(), "REG_SZ " + full);
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), "REG_SZ " + full);
    for (const [type, value] of [["REG_DWORD", "7"], ["REG_MULTI_SZ", "C:\\one"]] as const) {
      await setUserPath(value, type);
      const before = userPath();
      assert.equal(install(), 0);
      assert.equal(await uninstall(), 0);
      assert.equal(userPath(), before);
    }
  });

  it("leaves a PATH alone that is no plain text, and reads one without a terminator", async () => {
    const raw = async (hex: string): Promise<void> => {
      const file = join(root, "raw.reg");
      // The 5.00 format holds the bytes as they are; REGEDIT4 would take them for ANSI text.
      await writeFile(file, "\ufeffWindows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Environment]\r\n\"Path\"=hex(1):" + hex + "\r\n", "utf16le");
      assert.equal(run(["reg", "import", file]).code, 0);
    };
    const exported = async (): Promise<string> => {
      const file = join(root, "prefix", "drive_c", "env.reg");
      await rm(file, { force: true });
      assert.equal(run(["reg", "export", "HKCU\\Environment", "C:\\env.reg", "/y"]).code, 0);
      return readFileSync(file, "utf16le");
    };
    assert.equal(install(), 0);
    // An odd number of bytes, and text behind the first terminator.
    for (const hex of ["43,00,3a,00,5c", "43,00,3a,00,00,00,44,00,3a,00,00,00"]) {
      await raw(hex);
      const before = await exported();
      assert.equal(install(), 0);
      assert.equal(await exported(), before, hex);
    }
    await raw("43,00,3a,00,5c,00,61,00");
    assert.equal(install(), 0);
    assert.equal(userPath(), "REG_SZ C:\\a;" + CLI);
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), "REG_SZ C:\\a");
  });

  it("puts the command of a new folder before the one of the folder GOAT was in", async () => {
    await setUserPath("C:\\one");
    assert.equal(install(), 0);
    assert.equal(await cmd("\"Z:" + setup.replaceAll("/", "\\") + "\" /S /D=C:\\moved"), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ C:\\one;C:\\moved\\resources\\cli;" + CLI);
    // The first copy is no longer the registered one, and its uninstall still takes its own entry along.
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ C:\\one;C:\\moved\\resources\\cli");
    assert.equal(await cmd("C:\\moved\\Uninstall.exe /S _?=C:\\moved"), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ C:\\one");
  });

  it("keeps the entry of another channel and of the server, and Release comes before Nightly", async () => {
    const server = "C:\\users\\me\\AppData\\Local\\goat2-host\\bin";
    const { setup: stable } = await buildSetup(root, "stable-stage", "stable");
    await setUserPath(server);
    assert.equal(install(), 0);
    assert.equal(run([stable, "/S"]).code, 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + [server, STABLE_CLI, CLI].join(";"));
    assert.equal(install(), 0);
    assert.equal(run([stable, "/S"]).code, 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + [server, STABLE_CLI, CLI].join(";"));
    assert.equal(await cmd("\"" + STABLE + "\\Uninstall.exe\" /S _?=" + STABLE), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + [server, CLI].join(";"));
    assert.equal(run([stable, "/S"]).code, 0);
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + [server, STABLE_CLI].join(";"));
    assert.equal(await cmd("\"" + STABLE + "\\Uninstall.exe\" /S _?=" + STABLE), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + server);
  });

  /** Puts lines into the PATH edit of setup, in front of the only line that starts so. */
  const inEdit = (before: string, lines: readonly string[]) => (nsi: string): string => {
    const start = nsi.indexOf("Function goat2_path_add\n");
    const at = nsi.indexOf("\n  " + before, start) + 1;
    assert.ok(start > 0 && at > start);
    return nsi.slice(0, at) + lines.map((line) => line + "\n").join("") + nsi.slice(at);
  };

  it("starts over when another program changes the PATH before the write, with everything it was asked to do", async () => {
    const other = "C:\\two;" + CLI + ";%GOAT_UNSET%\\three";
    const { setup: stable } = await buildSetup(root, "stable-changed", "stable", inEdit("IntOp $R5 $0 + 4096\n  System::Call 'kernel32::GlobalAlloc(i 0x40, p R5) p .r4'", [
      '  StrCmp $9 "0" 0 test_changed',
      '  WriteRegExpandStr HKCU "Environment" "Path" "' + other + '"',
      "test_changed:",
    ]));
    await setUserPath("C:\\one");
    assert.equal(install(), 0);
    assert.equal(run([stable, "/S"]).code, 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + other.replace(CLI, STABLE_CLI + ";" + CLI));
    assert.equal(await cmd("\"" + STABLE + "\\Uninstall.exe\" /S _?=" + STABLE), 0);
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ C:\\two;%GOAT_UNSET%\\three");
  });

  it("a second channel waits while the first one is about to write", async () => {
    const TEST_KEY = "HKCU\\Software\\goat2-path-test";
    // The last moment at which a write of the other channel would be lost.
    const { setup: slow } = await buildSetup(root, "stable-slow", "stable", inEdit("System::Call 'advapi32::RegSetValueExW(", [
      '  WriteRegStr HKCU "Software\\goat2-path-test" "at" "write"',
      "  Sleep 4000",
    ]));
    await setUserPath("C:\\one");
    const first = spawn(wine as string, [slow, "/S"], { env, stdio: "ignore" });
    children.push(first);
    const ended = new Promise((done) => first.once("exit", done));
    const deadline = Date.now() + 20_000;
    // discipline-allow: test-wall-clock waits for the first setup to prove it holds the PATH; nothing is timed against it.
    while (reg(TEST_KEY, "at") === null) assert.ok(Date.now() < deadline, "the first setup never came to its write");
    assert.equal(install(), 0);
    assert.equal(await ended, 0);
    assert.equal(userPath(), "REG_EXPAND_SZ " + ["C:\\one", STABLE_CLI, CLI].join(";"));
    assert.equal(await cmd("\"" + STABLE + "\\Uninstall.exe\" /S _?=" + STABLE), 0);
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ C:\\one");
  });

  it("an uninstall that removes nothing keeps the entry", async () => {
    await setUserPath("C:\\one");
    assert.equal(install(), 0);
    const pen = await start(PEN);
    assert.equal(await uninstall(), 9);
    assert.equal(userPath(), "REG_EXPAND_SZ C:\\one;" + CLI);
    await stop(pen, "goat2-pen.exe");
    assert.equal(await uninstall(), 0);
    assert.equal(userPath(), "REG_EXPAND_SZ C:\\one");
  });
});
