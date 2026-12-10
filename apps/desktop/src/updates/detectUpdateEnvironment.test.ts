import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { DESKTOP_TEXT_EN } from "../i18n/desktopText.ts";
import {
  detectDesktopUpdateInstallationNotice,
  detectDesktopUpdateRuntimeInfo,
  detectUpdateEnvironment,
  resolveInitialDesktopUpdateChannel,
  resolveMacAppBundlePath,
} from "./detectUpdateEnvironment.ts";

function makeErrno(code: string): NodeJS.ErrnoException {
  return Object.assign(new Error(code), { code });
}

describe("detectUpdateEnvironment", () => {
  it("detects a read-only volume when access reports writable but creation fails", () => {
    const notice = detectDesktopUpdateInstallationNotice({
      platform: "darwin",
      isPackaged: true,
      appBundlePath: "/Volumes/GOAT/GOAT 2.app",
      probes: {
        accessSync: () => undefined,
        probeDirectoryWritable: () => { throw makeErrno("EROFS"); },
      },
    });
    assert.match(notice ?? "", /read-only disk/i);
  });
  it("extracts macOS .app bundle paths cleanly", () => {
    assert.equal(
      resolveMacAppBundlePath("/Applications/GOAT 2.app/Contents/MacOS/GOAT 2"),
      "/Applications/GOAT 2.app",
    );
    assert.equal(resolveMacAppBundlePath("/Applications/GOAT 2.app"), "/Applications/GOAT 2.app");
    assert.equal(resolveMacAppBundlePath("/usr/local/bin/electron"), null);
    assert.equal(resolveMacAppBundlePath(""), null);
  });

  it("detects darwin x64 under Rosetta arm64 translation and native architectures", () => {
    assert.deepEqual(
      detectDesktopUpdateRuntimeInfo({
        platform: "darwin",
        arch: "x64",
        runningUnderARM64Translation: true,
      }),
      { hostArch: "arm64", appArch: "x64", runningUnderArm64Translation: true },
    );

    assert.deepEqual(
      detectDesktopUpdateRuntimeInfo({
        platform: "darwin",
        arch: "arm64",
        runningUnderARM64Translation: false,
      }),
      { hostArch: "arm64", appArch: "arm64", runningUnderArm64Translation: false },
    );

    assert.deepEqual(
      detectDesktopUpdateRuntimeInfo({
        platform: "linux",
        arch: "x64",
        runningUnderARM64Translation: false,
      }),
      { hostArch: "x64", appArch: "x64", runningUnderArm64Translation: false },
    );
  });

  it("classifies translocated, read-only-volume, needs-admin, writable, and non-darwin installations", () => {
    const okProbes = {
      accessSync: () => undefined,
      probeDirectoryWritable: () => undefined,
    };

    // Writable /Applications bundle -> no notice
    assert.equal(
      detectDesktopUpdateInstallationNotice({
        platform: "darwin",
        isPackaged: true,
        execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
        probes: okProbes,
      }),
      undefined,
    );

    // Translocated bundle (including case-insensitive APFS path and without probing FS writes)
    let probeCalled = false;
    const translocated = detectDesktopUpdateInstallationNotice({
      platform: "darwin",
      isPackaged: true,
      execPath: "/private/var/folders/xx/apptranslocation/abc/d/GOAT 2.app/Contents/MacOS/GOAT 2",
      probes: {
        accessSync: () => { probeCalled = true; },
        probeDirectoryWritable: () => { probeCalled = true; },
      },
    });
    assert.match(translocated ?? "", /where it was downloaded/i);
    assert.equal(probeCalled, false, "AppTranslocation detection should short-circuit before running filesystem write probes");

    // Read-only volume via EROFS from accessSync
    const readOnly = detectDesktopUpdateInstallationNotice({
      platform: "darwin",
      isPackaged: true,
      execPath: "/Volumes/GOAT 2/GOAT 2.app/Contents/MacOS/GOAT 2",
      probes: {
        accessSync: () => {
          throw makeErrno("EROFS");
        },
        probeDirectoryWritable: () => undefined,
      },
    });
    assert.match(readOnly ?? "", /read-only disk/i);

    // Needs admin via EACCES on parent directory
    const needsAdmin = detectDesktopUpdateInstallationNotice({
      platform: "darwin",
      isPackaged: true,
      execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
      probes: {
        accessSync: (target) => {
          if (target === "/Applications") throw makeErrno("EACCES");
        },
        probeDirectoryWritable: () => undefined,
      },
    });
    assert.match(needsAdmin ?? "", /administrator/i);

    // L7: Linux read-only system directory emits guidance; unpackaged builds return undefined
    const linuxReadOnly = detectDesktopUpdateInstallationNotice({
      platform: "linux",
      isPackaged: true,
      execPath: "/opt/goat2/goat2",
      probes: {
        accessSync: () => {
          throw makeErrno("EACCES");
        },
      },
    });
    assert.match(linuxReadOnly ?? "", /read-only|package manager/i);
    assert.equal(
      detectDesktopUpdateInstallationNotice({
        platform: "darwin",
        isPackaged: false,
        execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
        probes: {
          accessSync: () => {
            throw makeErrno("EROFS");
          },
        },
      }),
      undefined,
    );
  });

  it("resolves initial channel respecting Dev lock-in and valid saved channel preferences", () => {
    assert.equal(
      resolveInitialDesktopUpdateChannel({
        appVersion: "1.0.0",
        bundleId: "si.goat.goat2.dev",
        savedChannel: "latest",
      }),
      "dev",
    );
    assert.equal(
      resolveInitialDesktopUpdateChannel({
        appVersion: "1.0.0-dev.42",
        savedChannel: "nightly",
      }),
      "dev",
    );
    assert.equal(
      resolveInitialDesktopUpdateChannel({
        appVersion: "1.0.0",
        savedChannel: "nightly",
      }),
      "nightly",
    );
    assert.equal(
      resolveInitialDesktopUpdateChannel({
        appVersion: "1.0.0-nightly.20261201.1",
        savedChannel: "invalid",
      }),
      "nightly",
    );
    assert.equal(
      resolveInitialDesktopUpdateChannel({
        appVersion: "1.0.0",
        savedChannel: "dev",
      }),
      "latest",
    );
    for (const savedChannel of ["latest", "dev", "nightly", undefined]) {
      assert.equal(
        resolveInitialDesktopUpdateChannel({ appVersion: "0.0.2100", bundleId: "si.goat.goat2.nightly", savedChannel }),
        "nightly",
      );
    }
  });

  it("assembles full detected environment", () => {
    const env = detectUpdateEnvironment({
      appVersion: "1.0.0",
      savedChannel: "nightly",
      platform: "darwin",
      arch: "x64",
      runningUnderARM64Translation: true,
      isPackaged: true,
      execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
      probes: {
        accessSync: () => undefined,
        probeDirectoryWritable: () => undefined,
      },
    });
    assert.equal(env.channel, "nightly");
    assert.deepEqual(env.runtimeInfo, {
      hostArch: "arm64",
      appArch: "x64",
      runningUnderArm64Translation: true,
    });
    assert.equal(env.installationNotice, undefined);
  });

  it("#4764: says up front, before any download, that a Windows install in a custom folder cannot update itself", () => {
    const env = { LOCALAPPDATA: "C:\\Users\\Jane\\AppData\\Local" };
    const windowsPaths = { realpath: (path: string) => path, exists: () => true };
    const notice = (execPath: string, extra: { isPackaged?: boolean; bundleId?: string } = {}) =>
      detectDesktopUpdateInstallationNotice({ platform: "win32", isPackaged: true, execPath, bundleId: "si.goat.goat2", env, windowsPaths, ...extra });
    assert.equal(notice("D:\\Tools\\GOAT 2\\GOAT 2.exe"), DESKTOP_TEXT_EN.updateInstallWindowsCustomFolder);
    assert.equal(notice("C:\\Users\\Jane\\AppData\\Local\\Programs\\GOAT 2\\GOAT 2.exe"), undefined);
    assert.equal(notice("c:\\users\\jane\\appdata\\local\\programs\\goat 2\\GOAT 2.exe"), undefined);
    // Development builds and unpackaged runs do not install updates.
    assert.equal(notice("D:\\Tools\\GOAT 2\\GOAT 2.exe", { isPackaged: false }), undefined);
    assert.equal(notice("D:\\dev\\electron.exe", { bundleId: "si.goat.goat2.dev" }), undefined);
  });
});
