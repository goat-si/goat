import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { desktopChannelIdentity } from "../app/desktopChannel.ts";
import {
  applyWindowsAppUserModelId,
  canInstallDesktopTray,
  desktopAppUserModelId,
  desktopToastActivatorClsid,
  safeInstallDesktopTray,
} from "./desktopPlatformIdentity.ts";
import {
  maintainWindowsStartMenu,
  removeStaleElectronShortcut,
  repairUpdateFolderShortcuts,
  type ShortcutDetailsLike,
  syncWindowsStartMenuShortcutAumid,
  windowsShortcutFolders,
  windowsStartMenuShortcutPath,
} from "./windowsStartMenu.ts";

describe("desktopPlatformIdentity", () => {
  it("maps each desktop channel to a distinct Windows AUMID", () => {
    assert.equal(desktopAppUserModelId(desktopChannelIdentity("stable")), "si.goat.goat2");
    assert.equal(desktopAppUserModelId(desktopChannelIdentity("nightly")), "si.goat.goat2.nightly");
    assert.equal(desktopAppUserModelId(desktopChannelIdentity("dev")), "si.goat.goat2.dev");
  });

  it("gives each channel its own fixed toast activator CLSID", () => {
    const ids = (["stable", "nightly", "dev"] as const).map((channel) => desktopToastActivatorClsid(desktopChannelIdentity(channel)));
    for (const id of ids) assert.match(id, /^\{[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}\}$/u);
    assert.equal(new Set(ids).size, 3);
  });

  it("applies AppUserModelID and the toast activator CLSID on Windows only", () => {
    const calls: string[] = [];
    const setToastActivatorCLSID = (id: string) => {
      calls.push(id);
    };
    assert.equal(
      applyWindowsAppUserModelId({
        platform: "darwin",
        identity: desktopChannelIdentity("nightly"),
        setAppUserModelId: (id) => {
          calls.push(id);
        },
        setToastActivatorCLSID,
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
        setToastActivatorCLSID,
      }),
      "si.goat.goat2.nightly",
    );
    assert.deepEqual(calls, ["si.goat.goat2.nightly", desktopToastActivatorClsid(desktopChannelIdentity("nightly"))]);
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
    const toastActivatorClsid = desktopToastActivatorClsid(desktopChannelIdentity("nightly"));
    const writes: Array<{
      path: string;
      op: "update";
      opts: { target: string; appUserModelId: string; toastActivatorClsid: string };
    }> = [];
    const writeShortcutLink = (
      path: string,
      op: "update",
      opts: { readonly target: string; readonly appUserModelId: string; readonly toastActivatorClsid: string },
    ) => {
      writes.push({ path, op, opts: { ...opts } });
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
      toastActivatorClsid,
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
          toastActivatorClsid: toastActivatorClsid.toLowerCase(),
        }),
        writeShortcutLink,
      }),
      false,
    );
    assert.equal(writes.length, 0);

    // Right AUMID but a random CLSID an earlier Electron run wrote -> rewritten once.
    assert.equal(
      syncWindowsStartMenuShortcutAumid({
        platform: "win32",
        isPackaged: true,
        identity: desktopChannelIdentity("nightly"),
        execPath: "C:\\GOAT 2 (Nightly).exe",
        appDataDir: "C:\\Users\\jun\\AppData\\Roaming",
        existsSync: () => true,
        readShortcutLink: () => ({
          target: "C:\\GOAT 2 (Nightly).exe",
          appUserModelId: "si.goat.goat2.nightly",
          toastActivatorClsid: "{FE9EC762-8AE2-4520-A0C6-27C6D9E00E1D}",
        }),
        writeShortcutLink,
      }),
      true,
    );
    assert.equal(writes[0]?.opts.toastActivatorClsid, toastActivatorClsid);
    writes.length = 0;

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

  describe("removeStaleElectronShortcut (#7235)", () => {
    const execPath = "C:\\Users\\jun\\AppData\\Local\\Programs\\GOAT 2 (Nightly)\\GOAT 2 (Nightly).exe";
    const ours = { target: execPath, appUserModelId: "si.goat.goat2.nightly" };
    const run = (over: Partial<Parameters<typeof removeStaleElectronShortcut>[0]> = {}) => {
      const removed: string[] = [];
      const logs: string[] = [];
      const result = removeStaleElectronShortcut({
        platform: "win32",
        identity: desktopChannelIdentity("nightly"),
        execPath,
        appDataDir: "C:\\Users\\jun\\AppData\\Roaming",
        existsSync: () => true,
        readShortcutLink: () => ours,
        removeFile: (path) => {
          removed.push(path);
        },
        log: (line) => {
          logs.push(line);
        },
        ...over,
      });
      return { result, removed, logs };
    };

    it("removes Electron.lnk when both its target and its AppUserModelID are this app's", () => {
      const { result, removed } = run();
      assert.equal(result, true);
      assert.equal(removed.length, 1);
      assert.match(removed[0] ?? "", /Start Menu[\\/]Programs[\\/]Electron\.lnk$/u);
      assert.equal(run({ readShortcutLink: () => ({ ...ours, target: execPath.toUpperCase().replaceAll("\\", "/") }) }).result, true);
    });

    it("never touches a shortcut that is not provably this app's", () => {
      const foreign = [
        { target: "C:\\Other\\electron.exe", appUserModelId: "com.example.other" },
        { target: "C:\\Other\\electron.exe", appUserModelId: "si.goat.goat2.nightly" },
        { target: execPath, appUserModelId: "com.example.other" },
        { target: execPath, appUserModelId: "si.goat.goat2" },
        { target: execPath, appUserModelId: "" },
        { target: execPath },
        { target: "", appUserModelId: "si.goat.goat2.nightly" },
        { appUserModelId: "si.goat.goat2.nightly" },
        {},
      ];
      for (const link of foreign) {
        const { result, removed } = run({ readShortcutLink: () => link });
        assert.deepEqual([result, removed], [false, []], JSON.stringify(link));
      }
    });

    it("does nothing off Windows, without APPDATA, without the file, or when the link cannot be read or removed", () => {
      assert.deepEqual(run({ platform: "darwin" }).removed, []);
      assert.deepEqual(run({ appDataDir: undefined }).removed, []);
      assert.deepEqual(run({ existsSync: () => false }).removed, []);
      const unreadable = run({ readShortcutLink: () => { throw new Error("bad link"); } });
      assert.deepEqual([unreadable.result, unreadable.removed, unreadable.logs.length], [false, [], 1]);
      const locked = run({ removeFile: () => { throw new Error("EBUSY"); } });
      assert.deepEqual([locked.result, locked.logs.length], [false, 1]);
    });

    for (const isPackaged of [true, false]) {
      it(isPackaged ? "a packaged app stamps its shortcut and cleans up at startup" : "an unpackaged run cleans up at startup and again on quit", () => {
        const links = new Map(["GOAT 2 (Nightly).lnk", "Electron.lnk"].map((name) => [name, { ...ours, toastActivatorClsid: "" }]));
        const nameOf = (path: string) => path.split(/[\\/]/u).at(-1) ?? "";
        const quit: Array<() => void> = [];
        const written: string[] = [];
        maintainWindowsStartMenu(
          {
            app: { isPackaged, getPath: () => "C:\\Desktop", once: (_event, listener) => quit.push(listener) },
            shell: {
              readShortcutLink: (path) => links.get(nameOf(path)) ?? {},
              writeShortcutLink: (path) => written.push(nameOf(path)) > 0,
            },
          },
          desktopChannelIdentity("nightly"),
          () => undefined,
          {
            platform: "win32",
            execPath,
            appDataDir: "C:\\Roaming",
            existsSync: (path) => links.has(nameOf(String(path))),
            listFolder: () => [...links.keys()],
            removeFile: (path) => void links.delete(nameOf(path)),
          },
        );
        assert.deepEqual([...links.keys()], ["GOAT 2 (Nightly).lnk"]);
        assert.deepEqual(written, isPackaged ? ["GOAT 2 (Nightly).lnk"] : []);
        assert.equal(quit.length, isPackaged ? 0 : 1);
        links.set("Electron.lnk", { ...ours, toastActivatorClsid: "" });
        for (const listener of quit) listener();
        assert.equal(links.has("Electron.lnk"), isPackaged);
      });
    }
  });

  describe("repairUpdateFolderShortcuts", () => {
    const dir = "C:\\Users\\jun\\AppData\\Local\\Programs\\GOAT 2 (Nightly)";
    const exe = "GOAT 2 (Nightly).exe";
    const repair = (links: Record<string, ShortcutDetailsLike>, over: Partial<Parameters<typeof repairUpdateFolderShortcuts>[0]> = {}) => {
      const writes: Array<[string, unknown]> = [];
      const logs: string[] = [];
      const count = repairUpdateFolderShortcuts({
        platform: "win32",
        isPackaged: true,
        execPath: dir + "\\" + exe,
        folders: ["TaskBar"],
        listFolder: () => Object.keys(links),
        readShortcutLink: (path) => links[path.split(/[\\/]/u).at(-1) ?? ""] ?? {},
        writeShortcutLink: (path, _operation, options) => writes.push([path.split(/[\\/]/u).at(-1) ?? "", options]) > 0,
        log: (line) => void logs.push(line),
        ...over,
      });
      return { count, writes, logs };
    };

    it("points a pin that names an update folder back at this exe, with its icon and working folder", () => {
      const { count, writes } = repair({
        "GOAT.lnk": { target: dir.toUpperCase() + ".UPDATE-OLD\\" + exe, cwd: dir + ".update-old", icon: dir + ".update-old\\resources\\icon.ico", iconIndex: 2 },
        "New.LNK": { target: dir + ".update-new\\" + exe, cwd: "D:\\Work", icon: "D:\\mine.ico" },
      });
      assert.equal(count, 2);
      assert.deepEqual(writes, [
        ["GOAT.lnk", { target: dir + "\\" + exe, cwd: dir, icon: dir + "\\resources\\icon.ico", iconIndex: 2 }],
        ["New.LNK", { target: dir + "\\" + exe }],
      ]);
    });

    it("keeps the rest of a path whose letters change length in lower case", () => {
      const home = "C:\\Users\\\u0130lker\\Programs\\GOAT 2";
      const { writes } = repair(
        { "GOAT.lnk": { target: home + ".update-old\\GOAT 2.exe", icon: home + ".update-old\\resources\\icon.ico" } },
        { execPath: home + "\\GOAT 2.exe" },
      );
      assert.deepEqual(writes, [["GOAT.lnk", { target: home + "\\GOAT 2.exe", icon: home + "\\resources\\icon.ico", iconIndex: 0 }]]);
    });

    it("never writes a healthy shortcut or one it cannot prove is this app's", () => {
      const { writes } = repair({
        "Healthy.lnk": { target: dir + "\\" + exe },
        "Stable.lnk": { target: "C:\\Users\\jun\\AppData\\Local\\Programs\\GOAT 2.update-old\\GOAT 2.exe" },
        "Tool.lnk": { target: dir + ".update-old\\other.exe" },
        "Longer.lnk": { target: dir + ".update-older\\" + exe },
        "Empty.lnk": {},
        "notes.txt": { target: dir + ".update-old\\" + exe },
      });
      assert.deepEqual(writes, []);
    });

    it("does nothing off Windows, unpackaged or while GOAT itself runs from the update folder, and survives a bad link", () => {
      const stale = { "GOAT.lnk": { target: dir + ".update-old\\" + exe } };
      assert.equal(repair(stale, { platform: "darwin" }).count, 0);
      assert.equal(repair(stale, { isPackaged: false }).count, 0);
      assert.equal(repair(stale, { execPath: dir + ".update-old\\" + exe }).count, 0);
      assert.equal(repair(stale, { listFolder: () => { throw new Error("ENOENT"); } }).count, 0);
      const bad = repair(stale, { readShortcutLink: () => { throw new Error("bad link"); } });
      assert.deepEqual([bad.count, bad.logs.length], [0, 1]);
    });

    it("looks at the Start Menu, taskbar and Start pins and the desktop", () => {
      const folders = windowsShortcutFolders("C:\\Roaming", "D:\\OneDrive\\Desktop").map((path) => path.replaceAll("/", "\\"));
      assert.deepEqual(folders, [
        "C:\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs",
        "C:\\Roaming\\Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar",
        "C:\\Roaming\\Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\StartMenu",
        "D:\\OneDrive\\Desktop",
      ]);
      assert.deepEqual(windowsShortcutFolders(undefined, undefined), []);
    });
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
