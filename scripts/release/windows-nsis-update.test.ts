import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  WINDOWS_UPDATE_FOLDER_MARKER as DESKTOP_MARKER,
  WINDOWS_UPDATE_FOLDER_MARKER_TEXT as DESKTOP_MARKER_TEXT,
} from "../../apps/desktop/src/updates/windowsUpdateInstaller.ts";
import { WINDOWS_UPDATE_FOLDER_MARKER as MARKER, WINDOWS_UPDATE_FOLDER_MARKER_TEXT as MARKER_TEXT } from "./windows-nsis-script.ts";
import { DEFAULT_DIR, EXE, KILLED, NEW_DIR, NEW_INSTALL, NEW_VERSION, OLD_DIR, OLD_FILES, OLD_INSTALL, OLD_VERSION, PHOTOS, STALE_FILES, TEMP, addPhotos, assertOldInstallKept, assertUpdated, emptyDisk, installedDisk, markerText, run, script, sorted, textsOf } from "./windows-nsis-test-model.ts";

describe("Windows NSIS installer run with /S", () => {
  it("the desktop updater knows the installer's marker (it refuses before quitting where the installer would)", () => {
    assert.equal(DESKTOP_MARKER, MARKER);
    assert.equal(DESKTOP_MARKER_TEXT, MARKER_TEXT);
  });

  it("installs fresh when nothing is installed and records the install folder", () => {
    const disk = emptyDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), NEW_INSTALL);
    assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(disk.registry.get("DisplayVersion"), NEW_VERSION);
    assert.equal(disk.shortcut, true);
  });

  it("replaces an existing install as a whole: no file of the old version survives", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("#4262: an install holding files no uninstaller knows is replaced without leaving a folder beside it, and the next update runs", () => {
    const disk = installedDisk(DEFAULT_DIR, STALE_FILES);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("#4262: removes an old folder an earlier run marked, files no uninstaller knows included", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, ...STALE_FILES], undefined, MARKER_TEXT]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("removes an interrupted update's folder whose marker was created but never written", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[NEW_DIR, [MARKER, "Uninstall.exe", "resources\\app.asar"], "current", ""]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("writes its marker text into both folders before the swap", () => {
    const disk = installedDisk();
    // Killed at the first Delete, right after the swap: the old folder beside the install is marked, and the new
    // install still carries the marker it got as update-new.
    assert.equal(run(disk, "Install", DEFAULT_DIR, { killAfterDeletes: 0 }), KILLED);
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT);
    assert.equal(markerText(disk, DEFAULT_DIR), MARKER_TEXT);
  });

  it("killed while removing the old folder: the folder stays marked and the next run removes it", () => {
    const disk = installedDisk(DEFAULT_DIR, STALE_FILES);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { killAfterDeletes: 3 }), KILLED);
    assert.ok(disk.folders.has(OLD_DIR), "the kill left the old folder");
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("a file in use keeps the old folder marked, and the next run removes it", () => {
    const disk = installedDisk(DEFAULT_DIR, STALE_FILES);
    const busy = OLD_DIR + "\\" + STALE_FILES[0];
    assert.equal(run(disk, "Install", DEFAULT_DIR, { locked: [busy] }), 0);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), [MARKER, STALE_FILES[0] as string].sort());
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("removes a link inside a marked folder as a link and never deletes what it points to", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, ...STALE_FILES], undefined, MARKER_TEXT]]);
    addPhotos(disk);
    disk.links.set(OLD_DIR + "\\resources\\forge-helper\\cache", PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk, [PHOTOS]);
    assert.deepEqual(sorted(disk.folders.get(PHOTOS)), ["holiday.jpg"]);
    assert.equal(disk.links.size, 0);
  });
  it("removes a leftover that is itself a link as a link, even when the folder it points to carries the marker", () => {
    const disk = installedDisk();
    addPhotos(disk, ["holiday.jpg", MARKER]);
    textsOf(disk, disk.folders.get(PHOTOS) as Set<string>).set(MARKER, MARKER_TEXT);
    disk.links.set(OLD_DIR, PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk, [PHOTOS]);
    assert.deepEqual(sorted(disk.folders.get(PHOTOS)), ["holiday.jpg", MARKER].sort());
  });
  it("never follows a link inside a marked folder that cannot be removed; the folder stays marked", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, ...STALE_FILES], undefined, MARKER_TEXT]]);
    addPhotos(disk);
    const link = OLD_DIR + "\\resources\\forge-helper\\cache";
    disk.links.set(link, PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { linkRemovalFails: [link] }), 6, "the leftover stays in the way");
    assert.deepEqual(sorted(disk.folders.get(PHOTOS)), ["holiday.jpg"], "nothing the link points to is deleted");
    assert.ok(disk.links.has(link));
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT, "the folder stays marked for a later run");
    assertOldInstallKept(disk);
  });
  it("never follows a leftover that is itself a link when the link cannot be removed", () => {
    const disk = installedDisk();
    addPhotos(disk, ["holiday.jpg", MARKER]);
    textsOf(disk, disk.folders.get(PHOTOS) as Set<string>).set(MARKER, MARKER_TEXT);
    disk.links.set(OLD_DIR, PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { linkRemovalFails: [OLD_DIR] }), 6);
    assert.deepEqual(sorted(disk.folders.get(PHOTOS)), ["holiday.jpg", MARKER].sort());
  });
  it("touches nothing through a leftover link it cannot remove, not even the marker the folder it points to holds", () => {
    const disk = installedDisk();
    addPhotos(disk, [MARKER]);
    textsOf(disk, disk.folders.get(PHOTOS) as Set<string>).set(MARKER, MARKER_TEXT);
    disk.links.set(OLD_DIR, PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { linkRemovalFails: [OLD_DIR], killAfterDeletes: 0 }), 6);
    assert.equal(markerText(disk, PHOTOS), MARKER_TEXT);
  });
  it("never opens a folder whose attributes cannot be read", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, ...STALE_FILES], undefined, MARKER_TEXT]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { unreadableAttributes: [OLD_DIR + "\\resources"] }), 6);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), [MARKER, ...STALE_FILES].sort());
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT);
  });
  it("never touches a folder beside the install whose marker file holds other text, and stops (exit 6)", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, "photo.jpg"], undefined, "my notes"]]);
    assert.equal(run(disk, "Install"), 6);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), [MARKER, "photo.jpg"].sort());
    assertOldInstallKept(disk);
  });
  it("the marker text is compared case-sensitively", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, "photo.jpg"], undefined, MARKER_TEXT.toUpperCase()]]);
    assert.equal(run(disk, "Install"), 6);
    assert.ok(disk.folders.has(OLD_DIR));
  });
  it("never touches a folder beside the install that this installer did not make, and stops (exit 6)", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[NEW_DIR, ["Uninstall.exe", "photo.jpg"], "shipped"]]);
    assert.equal(run(disk, "Install"), 6);
    assert.deepEqual(sorted(disk.folders.get(NEW_DIR)), ["Uninstall.exe", "photo.jpg"]);
    assertOldInstallKept(disk);
    const message = script().split("\n").find((line) => line.includes("MessageBox") && line.includes(".update-new"));
    assert.ok(message?.includes("$INSTDIR.update-new"), "the message names the folder: " + message);
  });
  it("leaves the old install untouched and exits 4 while GOAT still runs from it", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { inUse: [DEFAULT_DIR] }), 4);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
    assert.equal(markerText(disk, DEFAULT_DIR), undefined, "the install that stays is not marked");
  });
  it("removes a marked leftover of a shipped install and keeps the uninstall entry when the update then fails", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, "Uninstall.exe", ...OLD_FILES], "shipped", ""]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { inUse: [DEFAULT_DIR] }), 4);
    assertOldInstallKept(disk);
    assert.equal(disk.folders.has(OLD_DIR), false);
  });
  it("restores the old install and exits 5 when the new folder cannot be moved in", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { renameFails: [NEW_DIR + " -> " + DEFAULT_DIR] }), 5);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
  });
  it("#4764: retries each swap rename a scanner holds for a moment, and the update completes", () => {
    const disk = installedDisk();
    const code = run(disk, "Install", undefined, {
      renameFailsTimes: { [DEFAULT_DIR + " -> " + OLD_DIR]: 3, [NEW_DIR + " -> " + DEFAULT_DIR]: 5 },
    });
    assert.equal(code, 0);
    assertUpdated(disk);
  });
  it("#4764: retries moving the old install back after a failed swap (exit 5, not 7)", () => {
    const disk = installedDisk();
    const code = run(disk, "Install", undefined, {
      renameFails: [NEW_DIR + " -> " + DEFAULT_DIR],
      renameFailsTimes: { [OLD_DIR + " -> " + DEFAULT_DIR]: 4 },
    });
    assert.equal(code, 5);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
  });
  it("exits 3 without touching the old install when unpacking fails", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { unpackFailsIn: NEW_DIR }), 3);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
  });
  it("updates where GOAT is registered, and refuses (exit 8) to touch a folder chosen with /D=", () => {
    const custom = "D:\\Tools";
    const disk = installedDisk(custom, ["my-script.ps1"]);
    assert.equal(run(disk, "Install"), 8);
    assert.deepEqual(sorted(disk.folders.get(custom)), [...OLD_INSTALL, "my-script.ps1"].sort());
    assert.deepEqual([...disk.folders.keys()], [custom], "no second install in the default folder");
    assert.equal(disk.registry.get("InstallLocation"), custom);
    assert.equal(disk.registry.get("DisplayVersion"), OLD_VERSION);
    assert.equal(disk.shortcut, true);
  });
  it("registers the old app where it is (exit 7) when it cannot be moved back, and the next run moves it back and updates", () => {
    const disk = installedDisk();
    const code = run(disk, "Install", undefined, {
      renameFails: [NEW_DIR + " -> " + DEFAULT_DIR, OLD_DIR + " -> " + DEFAULT_DIR],
    });
    assert.equal(code, 7);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), OLD_INSTALL, "the old app is complete and unmarked");
    assert.equal(disk.registry.get("InstallLocation"), OLD_DIR);
    assert.equal(disk.registry.get("DisplayVersion"), OLD_VERSION);
    assert.ok(disk.folders.has(NEW_DIR), "the unpacked update is kept");
    // #4764: the next run starts from the registered folder beside the default one, moves it back and updates.
    assert.equal(run(disk, "Install"), 0);
    assertUpdated(disk);
  });
  it("#4764: a recovery run that still cannot move the old app back exits 7 again and keeps it registered where it is", () => {
    const disk = installedDisk(OLD_DIR);
    assert.equal(run(disk, "Install", undefined, { renameFails: [OLD_DIR + " -> " + DEFAULT_DIR] }), 7);
    assertOldInstallKept(disk, OLD_DIR);
    assert.deepEqual([...disk.folders.keys()], [OLD_DIR]);
    // Killed right after the move back: the registry already names the default folder, so the next run updates it.
    const killed = installedDisk(OLD_DIR);
    assert.equal(run(killed, "Install", undefined, { killAfterDeletes: 0 }), KILLED);
    assert.equal(killed.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(run(killed, "Install"), 0);
    assertUpdated(killed);
  });
  it("#4764: a recovery run killed between moving the app back and registering it is finished by the next run", () => {
    const disk = installedDisk(OLD_DIR);
    assert.equal(run(disk, "Install", undefined, { killAfterRenames: 1 }), KILLED);
    assert.equal(disk.registry.get("InstallLocation"), OLD_DIR, "killed before the registry names the default folder");
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
    assert.equal(run(disk, "Install"), 0);
    assertUpdated(disk);
  });
  it("#4764: never treats the folder beside the install as a recovery when the default folder exists (exit 8)", () => {
    const disk = installedDisk(OLD_DIR, [], [[DEFAULT_DIR, [...OLD_FILES, "Uninstall.exe"], "shipped"]]);
    assert.equal(run(disk, "Install"), 8);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), OLD_INSTALL);
    assert.equal(disk.registry.get("InstallLocation"), OLD_DIR);
  });
  it("#4764: a recovery run moves the old app back, then stops (exit 6) at a folder beside it that is not its own", () => {
    const disk = installedDisk(OLD_DIR, [], [[NEW_DIR, ["notes.txt"]]]);
    assert.equal(run(disk, "Install"), 6);
    assertOldInstallKept(disk);
    assert.deepEqual(sorted(disk.folders.get(NEW_DIR)), ["notes.txt"], "a folder this installer did not make is never touched");
    assert.equal(disk.folders.has(OLD_DIR), false);
  });
  it("uninstalls exactly what an update installed", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    // A normal uninstall runs from a copy in %TEMP%, so it deletes Uninstall.exe and then the empty folder.
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(disk.folders.has(DEFAULT_DIR), false);
    assert.equal(disk.registry.size, 0);
    assert.equal(disk.registryKeys.size, 0);
    assert.equal(disk.shortcut, false);
  });
  it("uninstall closes install-owned desktop and host processes before removing the install", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const appExe = DEFAULT_DIR + "\\" + EXE;
    const hostExe = DEFAULT_DIR + "\\resources\\bin\\goat2-host.exe";
    assert.equal(
      run(disk, "Uninstall", DEFAULT_DIR, { ownedProcesses: true, locked: [appExe, hostExe] }),
      0,
    );
    assert.equal(disk.folders.has(DEFAULT_DIR), false);
    assert.equal(disk.registryKeys.size, 0);
    assert.equal(disk.shortcut, false);
  });
  it("uninstall exits 9 before unregistering or deleting files when install-owned processes survive", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const before = sorted(disk.folders.get(DEFAULT_DIR));
    const appExe = DEFAULT_DIR + "\\" + EXE;
    const hostExe = DEFAULT_DIR + "\\resources\\bin\\goat2-host.exe";
    assert.equal(
      run(disk, "Uninstall", DEFAULT_DIR, { ownedProcesses: true, closeOwnedProcesses: false, locked: [appExe, hostExe] }),
      9,
    );
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), before);
    assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(disk.shortcut, true);
  });
  it("uninstall exits 9 and keeps registration when any installed file stays locked", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const lockedFile = DEFAULT_DIR + "\\resources\\app.asar";
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR, { locked: [lockedFile] }), 9);
    assert.equal(disk.folders.get(DEFAULT_DIR)?.has("resources\\app.asar"), true);
    assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(disk.shortcut, true);
  });
  it("a failed uninstall restores the uninstaller and close helper so closing the lock allows a retry", () => {
    const disk = installedDisk(); assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR, { locked: [DEFAULT_DIR + "\\resources\\app.asar"] }), 9);
    assert.deepEqual([disk.folders.get(DEFAULT_DIR)?.has("Uninstall.exe"), disk.folders.get(DEFAULT_DIR)?.has("resources\\goat2-uninstall-close.ps1")], [true, true]);
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.deepEqual([disk.folders.has(DEFAULT_DIR), disk.registryKeys.size], [false, 0]);
  });
  it("the uninstaller chooses the native x64 PowerShell through SysNative when it exists", () => {
    assert.match(script(), /[$]WINDIR\\SysNative\\WindowsPowerShell\\v1\.0\\powershell\.exe/u); assert.match(script(), /nsExec::ExecToStack \/TIMEOUT=\d+ '"?[$]1"? -NoProfile/u);
  });
  it("uninstall removes only the channel protocol command that points at this install", () => {
    const disk = emptyDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const root = "Software\\Classes\\goat2-nightly";
    const commandKey = root + "\\shell\\open\\command";
    assert.equal(disk.registryKeys.get(root)?.get("URL Protocol"), "");
    assert.equal(disk.registryKeys.get(commandKey)?.get(""), `"${DEFAULT_DIR}\\${EXE}" -- "%1"`);
    disk.registryKeys.set(commandKey, new Map([["", `"${DEFAULT_DIR}\\${EXE}" "%1"`]]));
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.equal([...disk.registryKeys.keys()].some((key) => key === root || key.startsWith(root + "\\")), false);

    const foreign = emptyDisk();
    assert.equal(run(foreign, "Install", DEFAULT_DIR), 0);
    foreign.registryKeys.set(commandKey, new Map([["", `"C:\\Other\\${EXE}" "%1"`]]));
    assert.equal(run(foreign, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(foreign.registryKeys.get(commandKey)?.get(""), `"C:\\Other\\${EXE}" "%1"`);
  });
  it("registers the channel AppUserModelId key on install and removes it on uninstall", () => {
    const disk = emptyDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const aumidKey = "Software\\Classes\\AppUserModelId\\si.goat.goat2.nightly";
    assert.equal(disk.registryKeys.get(aumidKey)?.get("DisplayName"), "GOAT 2 (Nightly)");
    assert.equal(disk.registryKeys.get(aumidKey)?.get("IconUri"), `${DEFAULT_DIR}\\GOAT 2 (Nightly).exe`);
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(disk.registryKeys.has(aumidKey), false);
  });
  it("#5740: _?=$INSTDIR runs in place, exits 0, and leaves only the locked uninstaller", () => {
    const running = (DEFAULT_DIR + "\\Uninstall.exe").toLowerCase();
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR, {}, running), 0);
    assert.deepEqual([sorted(disk.folders.get(DEFAULT_DIR)), disk.registryKeys.size, disk.shortcut], [["Uninstall.exe"], 0, false]);
    const slash = installedDisk();
    assert.equal(run(slash, "Install", DEFAULT_DIR), 0);
    assert.equal(run(slash, "Uninstall", DEFAULT_DIR + "\\", {}, running), 0);
    assert.deepEqual([sorted(slash.folders.get(DEFAULT_DIR)), slash.registryKeys.size], [["Uninstall.exe"], 0]);
  });
  it("#5740: %TEMP% uninstall still exits 9 when Uninstall.exe is locked; in-place still exits 9 on an app file or subdirectory", () => {
    const running = DEFAULT_DIR + "\\Uninstall.exe";
    const temp = installedDisk();
    assert.equal(run(temp, "Install", DEFAULT_DIR), 0);
    assert.equal(run(temp, "Uninstall", DEFAULT_DIR, { locked: [running] }), 9);
    assert.equal(temp.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(temp.shortcut, true);
    assert.deepEqual([temp.folders.get(DEFAULT_DIR)?.has("Uninstall.exe"), temp.folders.get(DEFAULT_DIR)?.has("resources\\goat2-uninstall-close.ps1")], [true, true]);
    const locked = installedDisk();
    assert.equal(run(locked, "Install", DEFAULT_DIR), 0);
    assert.equal(run(locked, "Uninstall", DEFAULT_DIR, { locked: [DEFAULT_DIR + "\\resources\\app.asar"] }, running), 9);
    assert.equal(locked.folders.get(DEFAULT_DIR)?.has("resources\\app.asar"), true);
    assert.equal(locked.registry.get("InstallLocation"), DEFAULT_DIR);
    const stray = installedDisk();
    assert.equal(run(stray, "Install", DEFAULT_DIR), 0);
    stray.folders.get(DEFAULT_DIR)?.add("resources\\stray.txt");
    assert.equal(run(stray, "Uninstall", DEFAULT_DIR, {}, running), 9);
    assert.equal(stray.folders.get(DEFAULT_DIR)?.has("resources\\stray.txt"), true);
    assert.equal(stray.registry.get("InstallLocation"), DEFAULT_DIR);
  });
});
