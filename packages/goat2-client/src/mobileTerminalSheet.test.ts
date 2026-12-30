import { describe, expect, it } from "vitest";
import {
  homeRelativeCd,
  isAbsoluteFolder,
  isHomeRelative,
  resolveTerminalSheetFolder,
} from "./mobileTerminalSheet.ts";

describe("terminal folder validation", () => {
  it("accepts an absolute or home-relative custom folder, trims it, refuses anything else", () => {
    expect(resolveTerminalSheetFolder("  /srv/app  ")).toEqual({ ok: true, path: "/srv/app" });
    expect(resolveTerminalSheetFolder("~/code")).toEqual({ ok: true, path: "~/code" });
    expect(resolveTerminalSheetFolder("C:\\work")).toEqual({ ok: true, path: "C:\\work" });
    expect(resolveTerminalSheetFolder("relative/path")).toEqual({ ok: false, reason: "not-absolute" });
    expect(resolveTerminalSheetFolder("   ")).toEqual({ ok: false, reason: "empty" });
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
