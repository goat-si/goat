import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  getDesktopLoginItemState,
  isPackagedLoginItemTargetSafe,
  resolveWindowsLoginItemTarget,
  setDesktopLoginItemEnabled,
  type ElectronLoginItemSettingsInput,
  type ElectronLoginItemSettingsSnapshot,
  type LoginItemIpcDeps,
} from "./loginItemSettings.ts";

function makeDeps(overrides: Partial<LoginItemIpcDeps<unknown>> = {}) {
  let stored: ElectronLoginItemSettingsSnapshot = {
    openAtLogin: false,
    executableWillLaunchAtLogin: false,
  };
  const getCalls: Array<unknown> = [];
  const setCalls: Array<ElectronLoginItemSettingsInput> = [];
  const logs: string[] = [];

  const deps: LoginItemIpcDeps<unknown> = {
    trustedInvoke: () => true,
    platform: "win32",
    isPackaged: true,
    defaultApp: false,
    execPath: "C:\\Users\\alice\\AppData\\Local\\Programs\\GOAT 2 (Nightly)\\GOAT 2 (Nightly).exe",
    existsSync: () => false,
    readLoginItem: (options) => {
      getCalls.push(options);
      return stored;
    },
    writeLoginItem: (options) => {
      setCalls.push(options);
      stored = {
        openAtLogin: options.openAtLogin,
        executableWillLaunchAtLogin: options.openAtLogin,
      };
    },
    log: (line) => logs.push(line),
    ...overrides,
  };

  return {
    deps,
    getCalls,
    setCalls,
    logs,
    setStored: (next: ElectronLoginItemSettingsSnapshot) => {
      stored = next;
    },
  };
}

describe("resolveWindowsLoginItemTarget", () => {
  it("uses Update.exe --processStart with quoted exe name when running from a Squirrel app-* directory", () => {
    const exe = "C:\\Users\\alice\\AppData\\Local\\GOAT2\\app-1.2.3\\GOAT 2.exe";
    const updateExe = "C:\\Users\\alice\\AppData\\Local\\GOAT2\\Update.exe";
    assert.deepEqual(
      resolveWindowsLoginItemTarget({
        execPath: exe,
        existsSync: (candidate) => candidate === updateExe,
      }),
      { path: updateExe, args: ["--processStart", '"GOAT 2.exe"'] },
    );

    const noSpaceExe = "C:\\Users\\alice\\AppData\\Local\\GOAT2\\app-1.2.3\\goat2.exe";
    assert.deepEqual(
      resolveWindowsLoginItemTarget({
        execPath: noSpaceExe,
        existsSync: (candidate) => candidate === updateExe,
      }),
      { path: updateExe, args: ["--processStart", "goat2.exe"] },
    );
  });

  it("does not misidentify a sibling Update.exe outside a Squirrel app-* folder", () => {
    const exe = "C:\\Users\\alice\\AppData\\Local\\Programs\\GOAT 2\\GOAT 2.exe";
    assert.deepEqual(
      resolveWindowsLoginItemTarget({ execPath: exe, existsSync: () => true }),
      { path: exe, args: [] },
    );
  });
});

describe("isPackagedLoginItemTargetSafe", () => {
  it("blocks unpackaged runs, defaultApp runs, and raw Electron binaries", () => {
    assert.deepEqual(
      isPackagedLoginItemTargetSafe({
        platform: "win32",
        isPackaged: false,
        defaultApp: false,
        execPath: "C:\\repo\\node_modules\\electron\\dist\\electron.exe",
      }),
      { supported: false, reason: "unpackaged" },
    );
    assert.deepEqual(
      isPackagedLoginItemTargetSafe({
        platform: "win32",
        isPackaged: true,
        defaultApp: true,
        execPath: "C:\\Program Files\\GOAT 2\\GOAT 2.exe",
      }),
      { supported: false, reason: "unpackaged" },
    );
    assert.deepEqual(
      isPackagedLoginItemTargetSafe({
        platform: "win32",
        isPackaged: true,
        defaultApp: false,
        execPath: "C:\\Users\\alice\\AppData\\Local\\electron\\electron.exe",
      }),
      { supported: false, reason: "unpackaged" },
    );
    assert.deepEqual(
      isPackagedLoginItemTargetSafe({
        platform: "darwin",
        isPackaged: true,
        defaultApp: false,
        execPath: "/repo/node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
      }),
      { supported: false, reason: "unpackaged" },
    );
  });
});

describe("desktop login item IPC handlers", () => {
  it("reports disabled_by_os when Windows Startup Apps disables the registered entry", () => {
    const ctx = makeDeps();
    ctx.setStored({ openAtLogin: true, executableWillLaunchAtLogin: false });
    const state = getDesktopLoginItemState({}, ctx.deps);
    assert.deepEqual(state, {
      supported: true,
      enabled: true,
      systemState: "disabled_by_os",
      unsupportedReason: null,
      ok: true,
      errorCode: null,
    });
  });

  it("detects when Windows silently refuses to persist openAtLogin", () => {
    const ctx = makeDeps({
      writeLoginItem: () => {
        // Simulates OS policy silently ignoring the registry write.
      },
    });
    const res = setDesktopLoginItemEnabled({}, true, ctx.deps);
    assert.deepEqual(res, {
      supported: true,
      enabled: false,
      systemState: "disabled",
      unsupportedReason: null,
      ok: false,
      errorCode: "os_refused",
    });
  });

  it("supports packaged macOS via openAtLogin without Windows path/args and surfaces requires_approval", () => {
    let macState: ElectronLoginItemSettingsSnapshot = { openAtLogin: false, status: "not-registered" };
    const ctx = makeDeps({
      platform: "darwin",
      execPath: "/Applications/GOAT 2.app/Contents/MacOS/GOAT 2",
      readLoginItem: (options) => {
        assert.equal(options, undefined);
        return macState;
      },
      writeLoginItem: (options) => {
        assert.deepEqual(options, { openAtLogin: options.openAtLogin });
        assert.equal("path" in options, false);
        assert.equal("args" in options, false);
        macState = options.openAtLogin
          ? { openAtLogin: false, status: "requires-approval" }
          : { openAtLogin: false, status: "not-registered" };
      },
    });

    const enabled = setDesktopLoginItemEnabled({}, true, ctx.deps);
    assert.deepEqual(enabled, {
      supported: true,
      enabled: true,
      systemState: "requires_approval",
      unsupportedReason: null,
      ok: true,
      errorCode: null,
    });

    const disabled = setDesktopLoginItemEnabled({}, false, ctx.deps);
    assert.deepEqual(disabled, {
      supported: true,
      enabled: false,
      systemState: "disabled",
      unsupportedReason: null,
      ok: true,
      errorCode: null,
    });
  });

  it("never calls Electron login-item APIs in unpackaged dev mode or on Linux", () => {
    const devCtx = makeDeps({ isPackaged: false });
    const devRead = getDesktopLoginItemState({}, devCtx.deps);
    assert.deepEqual(devRead, {
      supported: false,
      enabled: false,
      systemState: null,
      unsupportedReason: "unpackaged",
      ok: true,
      errorCode: null,
    });
    const devWrite = setDesktopLoginItemEnabled({}, true, devCtx.deps);
    assert.equal(devWrite.ok, false);
    assert.equal(devWrite.errorCode, "unpackaged");
    assert.equal(devCtx.getCalls.length, 0);
    assert.equal(devCtx.setCalls.length, 0);

    const linuxCtx = makeDeps({ platform: "linux", execPath: "/opt/goat2/goat2" });
    assert.equal(getDesktopLoginItemState({}, linuxCtx.deps).unsupportedReason, "unsupported_platform");
    assert.equal(setDesktopLoginItemEnabled({}, true, linuxCtx.deps).errorCode, "unsupported_platform");
    assert.equal(linuxCtx.getCalls.length, 0);
    assert.equal(linuxCtx.setCalls.length, 0);
  });

  it("rejects untrusted senders and non-boolean inputs without touching OS state", () => {
    const untrusted = makeDeps({ trustedInvoke: () => false });
    assert.equal(getDesktopLoginItemState({}, untrusted.deps).errorCode, "untrusted");
    assert.equal(setDesktopLoginItemEnabled({}, true, untrusted.deps).errorCode, "untrusted");
    assert.equal(untrusted.getCalls.length, 0);
    assert.equal(untrusted.setCalls.length, 0);

    const invalid = makeDeps();
    assert.equal(setDesktopLoginItemEnabled({}, "yes", invalid.deps).errorCode, "invalid_input");
    assert.equal(invalid.setCalls.length, 0);
  });
});
