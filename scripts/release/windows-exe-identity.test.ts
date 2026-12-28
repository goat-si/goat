// #7235: Electron names the Start Menu shortcut it writes for notifications after the exe's own ProductName
// (shell/browser/notifications/win/windows_toast_activator.cc EnsureShortcut), so the packaged exe has to carry the
// name, icon and AppUserModelID owner the installer shortcut uses. app.setName() does not reach that code.
import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { packDirectoryToAsar } from "../../apps/desktop/scripts/pack-app-asar.ts";
import { readWindowsAsarIntegrity } from "../../apps/desktop/scripts/windows-asar-integrity.ts";
import {
  readWindowsExeIdentity,
  stampWindowsExeIdentity,
  windowsExeIdentityIssues,
  windowsFileVersion,
} from "../../apps/desktop/scripts/windows-exe-identity.ts";
import { desktopChannelIdentity } from "../../apps/desktop/src/app/desktopChannel.ts";
import {
  desktopAppUserModelId,
  desktopToastActivatorClsid,
} from "../../apps/desktop/src/notifications/desktopPlatformIdentity.ts";
import { windowsStartMenuShortcutPath } from "../../apps/desktop/src/notifications/windowsStartMenu.ts";
import { fuseDesktopExecutable, verifyDesktopFuses, withElectronFuseWire } from "./desktop-fuses.ts";
import { packagePlatformRelease } from "./package-platform-release.ts";
import { seedCrossPlatformRepo, TEST_BUILD_VERSION } from "./release-test-fixtures.ts";
import type { CommandRunner } from "./release-types.ts";
import { buildMinimalNsisPeBuffer, buildMinimalPeBuffer, inspectWindowsStagedAppDir } from "./verify-binary-format.ts";
import { buildWindowsNsisScript } from "./windows-nsis-script.ts";

const TEST_SHA = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
const ICON = fileURLToPath(new URL("../../assets/goat2/goat2-windows.ico", import.meta.url));
const NIGHTLY_ICON = fileURLToPath(new URL("../../assets/goat2/nightly/goat2-windows.ico", import.meta.url));
const CHANNELS = [
  { channel: "nightly", version: "0.2.0-nightly.20261203.1", iconPath: NIGHTLY_ICON },
  { channel: "stable", version: "0.2.0", iconPath: ICON },
] as const;

/** A PE exe with the version strings Electron ships, so a stamp has something to replace. */
async function writeStockElectronExe(path: string): Promise<void> {
  await writeFile(path, withElectronFuseWire(buildMinimalPeBuffer("x64"), "windows"));
  await stampWindowsExeIdentity(path, { displayName: "Electron", version: "45.7.0", iconPath: ICON });
}

describe("Windows desktop exe identity (#7235)", () => {
  it("turns a release version into the four numbers Windows stores", () => {
    assert.deepEqual(windowsFileVersion("0.1.0-nightly.20261224.1"), [0, 1, 0, 0]);
    assert.deepEqual(windowsFileVersion("2.10.3"), [2, 10, 3, 0]);
    assert.throws(() => windowsFileVersion("nightly"), /not a release version/u);
    assert.throws(() => windowsFileVersion("1.70000.0"), /not a release version/u);
  });

  it("replaces Electron's name in the exe and keeps the integrity resource and fuses working", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-exe-identity-"));
    try {
      const exe = join(work, "GOAT 2 (Nightly).exe");
      await writeStockElectronExe(exe);
      assert.equal((await readWindowsExeIdentity(exe)).productName, "Electron");
      const expected = { displayName: "GOAT 2 (Nightly)", version: "0.1.0-nightly.20261224.1", iconPath: ICON };
      assert.ok((await windowsExeIdentityIssues(exe, expected)).some((issue) => issue.includes('ProductName is "Electron"')));

      await stampWindowsExeIdentity(exe, expected);
      const src = join(work, "src");
      await mkdir(join(work, "resources"), { recursive: true });
      await mkdir(src);
      await writeFile(join(src, "package.json"), "{}");
      packDirectoryToAsar(src, join(work, "resources", "app.asar"));
      await fuseDesktopExecutable("windows", work, exe);

      const identity = await readWindowsExeIdentity(exe);
      assert.equal(identity.productName, "GOAT 2 (Nightly)");
      assert.equal(identity.fileDescription, "GOAT 2 (Nightly)");
      assert.equal(identity.originalFilename, "GOAT 2 (Nightly).exe");
      assert.equal(identity.productVersion, "0.1.0-nightly.20261224.1");
      assert.deepEqual(await windowsExeIdentityIssues(exe, expected), []);
      assert.equal((await readWindowsAsarIntegrity(exe)).error, undefined);
      assert.deepEqual((await verifyDesktopFuses("windows", work, exe)).issues, []);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  for (const { channel, version, iconPath } of CHANNELS) {
    it(channel + ": the packaged exe, the installer and the running app agree on name, icon, AppUserModelID and shortcut", async () => {
      const work = await mkdtemp(join(tmpdir(), "goat2-exe-parity-"));
      try {
        const { repoRoot, binDir, electronDist, pubKeyFile, serverRuntimeDir } = await seedCrossPlatformRepo(work, "windows", "x64");
        await writeStockElectronExe(join(electronDist, "electron.exe"));
        const stageDir = join(work, "ws");
        const runner: CommandRunner = async (program, args, options) => {
          if (program === process.execPath && args[0]?.endsWith("pack-app-asar.ts")) packDirectoryToAsar(args[1] ?? "", args[2] ?? "");
          else if (program === "pwsh") await writeFile(options?.env?.["GOAT2_ZIP_DST"] ?? "", "PK-zip");
          else if (program === "makensis") {
            const outMatch = /OutFile "([^"]+)"/u.exec(await readFile(args[0] ?? "", "utf8"));
            if (outMatch?.[1]) await writeFile(outMatch[1], buildMinimalNsisPeBuffer("x86"));
          }
          return { exitCode: 0, stdout: "", stderr: "" };
        };
        await packagePlatformRelease({
          platform: "windows", arch: "x64", channel, version, sha: TEST_SHA, binDir, outputDir: join(work, "out"),
          publicKeyFile: pubKeyFile, repoRoot, electronDist, serverRuntimeDir, buildVersion: TEST_BUILD_VERSION, windowsStageDir: stageDir,
        }, runner);

        const identity = desktopChannelIdentity(channel);
        const stagedAppDir = join(stageDir, "app");
        const exe = join(stagedAppDir, identity.displayName + ".exe");
        assert.deepEqual(await windowsExeIdentityIssues(exe, { displayName: identity.displayName, version, iconPath }), []);

        // Electron writes <ProductName>.lnk; the installer and the startup sync must mean the same file.
        const productName = (await readWindowsExeIdentity(exe)).productName ?? "";
        const nsi = await readFile(join(stageDir, "installer.nsi"), "utf8");
        assert.ok(nsi.includes('CreateShortcut "$SMPROGRAMS\\' + productName + '.lnk" "$INSTDIR\\' + productName + '.exe"'));
        assert.ok(windowsStartMenuShortcutPath(identity, "C:\\Roaming")?.endsWith(productName + ".lnk"));
        const aumidKey = "Software\\Classes\\AppUserModelId\\" + desktopAppUserModelId(identity);
        assert.ok(nsi.includes('WriteRegStr HKCU "' + aumidKey + '" "DisplayName" "' + productName + '"'));
        assert.ok(nsi.includes('DeleteRegKey HKCU "Software\\Classes\\CLSID\\' + desktopToastActivatorClsid(identity) + '"'));

        const good = { problems: [] as string[], checks: [] as string[] };
        await inspectWindowsStagedAppDir({ stagedAppDir, channel, arch: "x64", ...good });
        assert.deepEqual(good.problems.filter((problem) => problem.includes("ProductName")), []);
        await stampWindowsExeIdentity(exe, { displayName: "Electron", version, iconPath: ICON });
        const bad = { problems: [] as string[], checks: [] as string[] };
        await inspectWindowsStagedAppDir({ stagedAppDir, channel, arch: "x64", ...bad });
        assert.ok(bad.problems.some((problem) => problem.includes('ProductName is "Electron"')), "the release verifier refuses an unstamped exe");
      } finally {
        await rm(work, { recursive: true, force: true });
      }
    });
  }

  it("refuses to package a Windows app without the GOAT icon", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-exe-noicon-"));
    try {
      const exe = join(work, "GOAT 2.exe");
      await writeFile(exe, buildMinimalPeBuffer("x64"));
      await assert.rejects(() => stampWindowsExeIdentity(exe, { displayName: "GOAT 2", version: "0.2.0", iconPath: join(work, "missing.ico") }), /ENOENT/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });

  it("the uninstaller of one channel leaves the other channel's activator registration alone", () => {
    const params = { version: "0.2.0", arch: "x64" as const, stageDir: "C:\\s", outputExePath: "C:\\o.exe", uninstallInventory: { files: [], dirs: [] } };
    const stable = buildWindowsNsisScript({ ...params, channel: "stable", appName: "GOAT 2", exeName: "GOAT 2.exe" });
    assert.ok(stable.includes(desktopToastActivatorClsid(desktopChannelIdentity("stable"))));
    assert.ok(!stable.includes(desktopToastActivatorClsid(desktopChannelIdentity("nightly"))));
  });
});
