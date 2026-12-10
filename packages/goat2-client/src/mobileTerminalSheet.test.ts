import { describe, expect, it } from "vitest";
import {
  homeRelativeCd,
  isHomeRelative,
  machineChips,
  RECENT_FOLDER_LIMIT,
  recentFolderChips,
  resolveTerminalSheetFolder,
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

  it("reaches ~ through the shell (never a guessed home path) and refuses paths that need quoting", () => {
    expect(homeRelativeCd("~")).toBe("cd ~\r");
    expect(homeRelativeCd("~/")).toBe("cd ~\r");
    expect(homeRelativeCd("~/code/app")).toBe("cd ~/code/app\r");
    expect(homeRelativeCd("~/my code")).toBeNull();
    expect(homeRelativeCd("~/x;rm -rf y")).toBeNull();
    expect(homeRelativeCd("~/../etc")).toBeNull();
    expect(homeRelativeCd("/srv")).toBeNull();
    expect(isHomeRelative("~/a")).toBe(true);
    expect(isHomeRelative("/a")).toBe(false);
  });
});
