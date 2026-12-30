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

  it("detects native architectures", () => {
    for (const [platform, arch] of [["darwin", "arm64"], ["linux", "x64"]] as const) {
      assert.deepEqual(
        detectDesktopUpdateRuntimeInfo({ platform, arch, runningUnderARM64Translation: false }),
        { hostArch: arch, appArch: arch, runningUnderArm64Translation: false },
      );
    }
  });

  it("classifies translocated, read-only-volume, needs-admin, writable, and non-darwin installations", () => {
    const mac = {
      platform: "darwin", isPackaged: true, execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
    } as const;
    const deny = (code: string) => () => { throw makeErrno(code); };
    let probeCalled = false;
    const translocated = detectDesktopUpdateInstallationNotice({
      ...mac,
      execPath: "/private/var/folders/xx/apptranslocation/abc/d/GOAT 2.app/Contents/MacOS/GOAT 2",
      probes: {
        accessSync: () => { probeCalled = true; },
        probeDirectoryWritable: () => { probeCalled = true; },
      },
    });
    assert.match(translocated ?? "", /where it was downloaded/i);
    assert.equal(probeCalled, false, "AppTranslocation detection should short-circuit before running filesystem write probes");

    const readOnly = detectDesktopUpdateInstallationNotice({
      ...mac, execPath: "/Volumes/GOAT 2/GOAT 2.app/Contents/MacOS/GOAT 2",
      probes: { accessSync: deny("EROFS"), probeDirectoryWritable: () => undefined },
    });
    assert.match(readOnly ?? "", /read-only disk/i);
    const needsAdmin = detectDesktopUpdateInstallationNotice({
      ...mac,
      probes: {
        accessSync: (target) => { if (target === "/Applications") throw makeErrno("EACCES"); },
        probeDirectoryWritable: () => undefined,
      },
    });
    assert.match(needsAdmin ?? "", /administrator/i);
    const linuxReadOnly = detectDesktopUpdateInstallationNotice({
      platform: "linux", isPackaged: true, execPath: "/opt/goat2/goat2",
      probes: { accessSync: deny("EACCES") },
    });
    assert.match(linuxReadOnly ?? "", /read-only|package manager/i);
    assert.equal(detectDesktopUpdateInstallationNotice({
      ...mac, isPackaged: false, probes: { accessSync: deny("EROFS") },
    }), undefined);
  });

  it("resolves initial channel respecting Dev lock-in and valid saved channel preferences", () => {
    for (const [input, expected] of [
      [{ appVersion: "1.0.0", bundleId: "si.goat.goat2.dev", savedChannel: "latest" }, "dev"],
      [{ appVersion: "1.0.0-dev.42", savedChannel: "nightly" }, "dev"],
      [{ appVersion: "1.0.0-nightly.20261201.1", savedChannel: "invalid" }, "nightly"],
      [{ appVersion: "1.0.0", savedChannel: "dev" }, "latest"],
    ] as const) {
      assert.equal(resolveInitialDesktopUpdateChannel(input), expected);
    }
    for (const savedChannel of ["latest", "dev", "nightly", undefined]) {
      assert.equal(
        resolveInitialDesktopUpdateChannel({ appVersion: "0.0.2100", bundleId: "si.goat.goat2.nightly", savedChannel }),
        "nightly",
      );
    }
  });

  it("keeps the saved channel and reports Rosetta translation on a writable Mac install", () => {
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
