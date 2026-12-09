import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { desktopChannelIdentity } from "../app/desktopChannel.ts";
import {
  applyWindowsAppUserModelId,
  canInstallDesktopTray,
  desktopAppUserModelId,
  safeInstallDesktopTray,
  syncWindowsStartMenuShortcutAumid,
  windowsStartMenuShortcutPath,
} from "./desktopPlatformIdentity.ts";

describe("desktopPlatformIdentity", () => {
  it("maps each desktop channel to a distinct Windows AUMID", () => {
    assert.equal(desktopAppUserModelId(desktopChannelIdentity("stable")), "si.goat.goat2");
    assert.equal(desktopAppUserModelId(desktopChannelIdentity("nightly")), "si.goat.goat2.nightly");
    assert.equal(desktopAppUserModelId(desktopChannelIdentity("dev")), "si.goat.goat2.dev");
  });

  it("applies AppUserModelID on Windows only", () => {
    const calls: string[] = [];
    assert.equal(
      applyWindowsAppUserModelId({
        platform: "darwin",
        identity: desktopChannelIdentity("nightly"),
        setAppUserModelId: (id) => {
          calls.push(id);
        },
      }),
      null,
    );
    assert.equal(calls.length, 0);

    assert.equal(
      applyWindowsAppUserModelId({
        platform: "win32",
        identity: desktopChannelIdentity("nightly"),
        setAppUserModelId: (id) => {
          calls.push(id);
        },
      }),
      "si.goat.goat2.nightly",
    );
    assert.deepEqual(calls, ["si.goat.goat2.nightly"]);
  });

  it("uses displayName for the Windows Start Menu shortcut path", () => {
    const shortcutPath = windowsStartMenuShortcutPath(
      desktopChannelIdentity("nightly"),
      "C:\\Users\\jun\\AppData\\Roaming",
    );
    assert.ok(shortcutPath?.includes("GOAT 2 (Nightly).lnk"));
    assert.equal(windowsStartMenuShortcutPath(desktopChannelIdentity("stable"), ""), null);
  });

  it("stamps PKEY_AppUserModel_ID onto a matching Start Menu shortcut when missing or outdated", () => {
    const writes: Array<{
      path: string;
      op: "update";
      opts: { target: string; appUserModelId: string };
    }> = [];
    const writeShortcutLink = (
      path: string,
      op: "update",
      opts: { readonly target: string; readonly appUserModelId: string },
    ) => {
      writes.push({ path, op, opts: { target: opts.target, appUserModelId: opts.appUserModelId } });
      return true;
    };

    const updated = syncWindowsStartMenuShortcutAumid({
      platform: "win32",
      isPackaged: true,
      identity: desktopChannelIdentity("nightly"),
      execPath: "C:\\Users\\jun\\AppData\\Local\\Programs\\GOAT 2 (Nightly)\\GOAT 2 (Nightly).exe",
      appDataDir: "C:\\Users\\jun\\AppData\\Roaming",
      existsSync: () => true,
      readShortcutLink: () => ({
        target: "c:/users/jun/appdata/local/programs/goat 2 (nightly)/goat 2 (nightly).exe",
        appUserModelId: "",
      }),
      writeShortcutLink,
    });
    assert.equal(updated, true);
    assert.equal(writes.length, 1);
    assert.ok(writes[0]?.path.includes("GOAT 2 (Nightly).lnk"));
    assert.equal(writes[0]?.op, "update");
    assert.deepEqual(writes[0]?.opts, {
      target: "C:\\Users\\jun\\AppData\\Local\\Programs\\GOAT 2 (Nightly)\\GOAT 2 (Nightly).exe",
      appUserModelId: "si.goat.goat2.nightly",
    });

    // Already stamped -> no rewrite.
    writes.length = 0;
    assert.equal(
      syncWindowsStartMenuShortcutAumid({
        platform: "win32",
        isPackaged: true,
        identity: desktopChannelIdentity("nightly"),
        execPath: "C:\\Users\\jun\\AppData\\Local\\Programs\\GOAT 2 (Nightly)\\GOAT 2 (Nightly).exe",
        appDataDir: "C:\\Users\\jun\\AppData\\Roaming",
        existsSync: () => true,
        readShortcutLink: () => ({
          target: "C:\\Users\\jun\\AppData\\Local\\Programs\\GOAT 2 (Nightly)\\GOAT 2 (Nightly).exe",
          appUserModelId: "si.goat.goat2.nightly",
        }),
        writeShortcutLink,
      }),
      false,
    );
    assert.equal(writes.length, 0);

    // Shortcut pointing to another exe -> untouched.
    assert.equal(
      syncWindowsStartMenuShortcutAumid({
        platform: "win32",
        isPackaged: true,
        identity: desktopChannelIdentity("nightly"),
        execPath: "C:\\Other\\GOAT 2 (Nightly).exe",
        appDataDir: "C:\\Users\\jun\\AppData\\Roaming",
        existsSync: () => true,
        readShortcutLink: () => ({ target: "C:\\Original\\GOAT 2 (Nightly).exe" }),
        writeShortcutLink,
      }),
      false,
    );
    assert.equal(writes.length, 0);
  });

  it("guards Linux headless tray installation and catches tray errors", () => {
    assert.equal(canInstallDesktopTray("linux", {}), false);
    assert.equal(canInstallDesktopTray("linux", { DISPLAY: "" }), false);
    assert.equal(canInstallDesktopTray("linux", { DISPLAY: ":0" }), true);
    assert.equal(canInstallDesktopTray("linux", { WAYLAND_DISPLAY: "wayland-0" }), true);
    assert.equal(canInstallDesktopTray("darwin", {}), true);
    assert.equal(canInstallDesktopTray("win32", {}), true);

    let installCalls = 0;
    const logs: string[] = [];
    assert.equal(
      safeInstallDesktopTray(
        "linux",
        {},
        () => {
          installCalls += 1;
          return "tray";
        },
        (msg) => {
          logs.push(msg);
        },
      ),
      null,
    );
    assert.equal(installCalls, 0);
    assert.equal(logs.length, 1);

    let failCalls = 0;
    assert.equal(
      safeInstallDesktopTray(
        "linux",
        { DISPLAY: ":0" },
        () => {
          failCalls += 1;
          throw new Error("no SNI");
        },
        (msg) => {
          logs.push(msg);
        },
      ),
      null,
    );
    assert.equal(failCalls, 1);
    assert.equal(logs.length, 2);
  });
});
