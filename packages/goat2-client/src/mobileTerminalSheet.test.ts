import { describe, expect, it } from "vitest";
import {
  defaultLauncherMachineId,
  homeRelativeCd,
  isAbsoluteFolder,
  isHomeRelative,
  machineChips,
  RECENT_MACHINE_LIMIT,
  RECENT_FOLDER_LIMIT,
  recentFolderChips,
  resolveTerminalSheetFolder,
  TERMINAL_MACHINE_SEARCH_MIN,
  terminalLauncherMachines,
  terminalsChipCount,
} from "./mobileTerminalSheet.ts";

describe("unified + sheet", () => {
  it("lists online machines first and disables offline ones", () => {
    const chips = machineChips([
      { id: "m1", label: "Zed", online: false },
      { id: "m2", label: "Air", online: true },
      { id: "m3", label: "Box", online: true },
    ]);
    expect(chips.map((chip) => [chip.id, chip.disabled])).toEqual([["m2", false], ["m3", false], ["m1", true]]);
  });

  it("keeps at most 6 recent folders, newest first, de-duplicated, then home", () => {
    const folders = Array.from({ length: 9 }, (_, index) => ({ path: "/w/p" + index, usedAt: index }));
    folders.push({ path: "/w/p8/", usedAt: 1 });
    const chips = recentFolderChips(folders);
    expect(RECENT_FOLDER_LIMIT).toBe(6);
    expect(chips.slice(0, 6).map((chip) => chip.path)).toEqual(["/w/p8", "/w/p7", "/w/p6", "/w/p5", "/w/p4", "/w/p3"]);
    expect(chips[6]).toEqual({ path: "~", label: "~" });
    expect(chips).toHaveLength(7);
    expect(chips[0]?.label).toBe("p8");
  });

  it("does not list home twice", () => {
    expect(recentFolderChips([{ path: "~", usedAt: 1 }]).map((chip) => chip.path)).toEqual(["~"]);
  });

  it("accepts an absolute or home-relative custom folder, trims it, refuses anything else", () => {
    expect(resolveTerminalSheetFolder("  /srv/app  ")).toEqual({ ok: true, path: "/srv/app" });
    expect(resolveTerminalSheetFolder("~/code")).toEqual({ ok: true, path: "~/code" });
    expect(resolveTerminalSheetFolder("C:\\work")).toEqual({ ok: true, path: "C:\\work" });
    expect(resolveTerminalSheetFolder("relative/path")).toEqual({ ok: false, reason: "not-absolute" });
    expect(resolveTerminalSheetFolder("   ")).toEqual({ ok: false, reason: "empty" });
  });

  it("counts live terminals for the Threads chip; exited ones do not count", () => {
    expect(terminalsChipCount([{ status: "running" }, { status: "starting" }, { status: "exited" }, { status: "error" }])).toBe(2);
  });

  it("quotes home-relative paths and rejects traversal and control characters", () => {
    expect(homeRelativeCd("~")).toBe("cd ~\r");
    expect(homeRelativeCd("~/")).toBe("cd ~\r");
    expect(homeRelativeCd("~/code/app")).toBe("cd ~/'code/app'\r");
    expect(homeRelativeCd("~/my code")).toBe("cd ~/'my code'\r");
    expect(homeRelativeCd("~/a'b/$x/`cmd`")).toBe("cd ~/'a'\\''b/$x/`cmd`'\r");
    for (const char of ["\r", "\n", "\0", "\x01", "\x7f"]) expect(homeRelativeCd(`~/a${char}b`)).toBeNull();
    expect(homeRelativeCd("~/../etc")).toBeNull();
    expect(homeRelativeCd("/srv")).toBeNull();
    expect(isHomeRelative("~/a")).toBe(true);
    expect(isHomeRelative("/a")).toBe(false);
    expect(isAbsoluteFolder("/srv/app")).toBe(true);
    expect(isAbsoluteFolder("C:\\work")).toBe(true);
    expect(isAbsoluteFolder("\\\\server\\share")).toBe(true);
    expect(isAbsoluteFolder("~")).toBe(false);
    expect(isAbsoluteFolder("~/code")).toBe(false);
    expect(isAbsoluteFolder("code/app")).toBe(false);
  });
});

describe("terminal launcher for many machines", () => {
  const fleet = Array.from({ length: 12 }, (_, index) => ({
    id: "m" + String(index),
    label: "box-" + String(index).padStart(2, "0"),
    online: index % 3 !== 0,
    lastUsedAt: 0,
  }));

  it("shows no search and no Recent section for a couple of machines", () => {
    const list = terminalLauncherMachines({ machines: fleet.slice(0, 2), lastPickedId: "m1", query: "zzz" });
    expect(list.searchVisible).toBe(false);
    expect(list.recent).toEqual([]);
    expect(list.others.map((row) => row.id)).toEqual(["m1", "m0"]);
    expect(list.others[1]?.disabled).toBe(true);
  });

  it("pins the last picked machine and the most recently used ones on top, at most three", () => {
    const machines = fleet.map((machine) =>
      machine.id === "m4" ? { ...machine, lastUsedAt: 50 } : machine.id === "m7" ? { ...machine, lastUsedAt: 90 } : machine.id === "m2" ? { ...machine, lastUsedAt: 10 } : machine.id === "m5" ? { ...machine, lastUsedAt: 5 } : machine,
    );
    const list = terminalLauncherMachines({ machines, lastPickedId: "m9", query: "" });
    expect(fleet.length).toBeGreaterThanOrEqual(TERMINAL_MACHINE_SEARCH_MIN);
    expect(list.searchVisible).toBe(true);
    expect(list.recent.map((row) => row.id)).toEqual(["m9", "m7", "m4"]);
    expect(list.recent).toHaveLength(RECENT_MACHINE_LIMIT);
    expect(list.recent[0]?.disabled).toBe(true);
    expect(list.others.some((row) => list.recent.some((pinned) => pinned.id === row.id))).toBe(false);
    expect(list.others.length + list.recent.length).toBe(fleet.length);
    const firstOffline = list.others.findIndex((row) => !row.online);
    expect(list.others.slice(firstOffline).every((row) => !row.online)).toBe(true);
  });

  it("search narrows every machine by name, case and Unicode form aside, and drops the Recent section", () => {
    const machines = [...fleet, { id: "k", label: "Café 맥북", online: true, lastUsedAt: 99 }];
    expect(terminalLauncherMachines({ machines, lastPickedId: null, query: "BOX-1" }).others.map((row) => row.id)).toEqual(["m10", "m11"]);
    const korean = terminalLauncherMachines({ machines, lastPickedId: null, query: "cafe\u0301 맥" });
    expect(korean.recent).toEqual([]);
    expect(korean.others.map((row) => row.id)).toEqual(["k"]);
    expect(terminalLauncherMachines({ machines, lastPickedId: null, query: "nothing" }).others).toEqual([]);
  });

  it("starts on the last picked online machine, else the most recently used online one", () => {
    const machines = fleet.map((machine) => (machine.id === "m5" ? { ...machine, lastUsedAt: 7 } : machine));
    expect(defaultLauncherMachineId(machines, "m4")).toBe("m4");
    expect(defaultLauncherMachineId(machines, "m3")).toBe("m5");
    expect(defaultLauncherMachineId(fleet, null)).toBe("m1");
    expect(defaultLauncherMachineId(fleet.filter((machine) => !machine.online), null)).toBeNull();
  });
});
