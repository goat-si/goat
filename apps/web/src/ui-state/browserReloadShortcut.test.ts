import { describe, expect, it } from "vitest";
import { browserReloadChord } from "./browserReloadShortcut.ts";

const keys = (key: string, code: string, mods: { meta?: boolean; ctrl?: boolean; shift?: boolean; alt?: boolean }) => ({
  key,
  code,
  metaKey: mods.meta ?? false,
  ctrlKey: mods.ctrl ?? false,
  shiftKey: mods.shift ?? false,
  altKey: mods.alt ?? false,
});

describe("browserReloadChord", () => {
  it("reads Cmd on macOS and Ctrl on Windows and Linux", () => {
    expect(browserReloadChord(keys("r", "KeyR", { meta: true }), "MacIntel")).toBe("refresh");
    expect(browserReloadChord(keys("R", "KeyR", { meta: true, shift: true }), "MacIntel")).toBe("hard-reload");
    expect(browserReloadChord(keys("R", "KeyR", { ctrl: true, shift: true }), "MacIntel")).toBeNull();
    expect(browserReloadChord(keys("R", "KeyR", { meta: true, ctrl: true, shift: true }), "MacIntel")).toBeNull();
    expect(browserReloadChord(keys("R", "KeyR", { ctrl: true, shift: true }), "Win32")).toBe("hard-reload");
    expect(browserReloadChord(keys("r", "KeyR", { ctrl: true }), "Linux x86_64")).toBe("refresh");
    expect(browserReloadChord(keys("R", "KeyR", { meta: true, shift: true }), "Linux x86_64")).toBeNull();
    expect(browserReloadChord(keys("R", "KeyR", { ctrl: true, shift: true, alt: true }), "Win32")).toBeNull();
  });

  it("finds the R key by its code only when the layout types a non-Latin letter there", () => {
    // Korean 2-set types ㄱ on the R key; mid-composition the key reads Process.
    expect(browserReloadChord(keys("ㄱ", "KeyR", { meta: true, shift: true }), "MacIntel")).toBe("hard-reload");
    expect(browserReloadChord(keys("Process", "KeyR", { ctrl: true }), "Win32")).toBe("refresh");
    // Dvorak types p on the R key and r on the O key.
    expect(browserReloadChord(keys("p", "KeyR", { meta: true, shift: true }), "MacIntel")).toBeNull();
    expect(browserReloadChord(keys("r", "KeyO", { meta: true, shift: true }), "MacIntel")).toBe("hard-reload");
  });
});
