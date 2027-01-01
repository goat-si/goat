import { describe, expect, it } from "vitest";
import { compileResolvedKeybindingsConfig, DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { shouldYieldTerminalKeyEvent } from "./terminalKeyYield.ts";

const key = (
  keyName: string,
  mods: Partial<{ code: string; metaKey: boolean; ctrlKey: boolean; altKey: boolean; shiftKey: boolean; repeat: boolean }> = {},
) => ({
  key: keyName,
  code: mods.code ?? keyName,
  metaKey: mods.metaKey ?? false,
  ctrlKey: mods.ctrlKey ?? false,
  altKey: mods.altKey ?? false,
  shiftKey: mods.shiftKey ?? false,
  repeat: mods.repeat ?? false,
});

describe("shouldYieldTerminalKeyEvent", () => {
  it("yields F6 / Shift+F6 / Mod+F6 workspace focus chords including key repeat", () => {
    for (const platform of ["MacIntel", "Linux x86_64"]) {
      const mod = platform === "MacIntel" ? { metaKey: true } : { ctrlKey: true };
      expect(shouldYieldTerminalKeyEvent(key("F6"), DEFAULT_RESOLVED_KEYBINDINGS, {}, platform)).toBe(true);
      expect(shouldYieldTerminalKeyEvent(key("F6", { repeat: true }), DEFAULT_RESOLVED_KEYBINDINGS, {}, platform)).toBe(true);
      expect(shouldYieldTerminalKeyEvent(key("F6", { shiftKey: true }), DEFAULT_RESOLVED_KEYBINDINGS, {}, platform)).toBe(true);
      expect(shouldYieldTerminalKeyEvent(key("F6", mod), DEFAULT_RESOLVED_KEYBINDINGS, {}, platform)).toBe(true);
      expect(shouldYieldTerminalKeyEvent(key("F6", { ...mod, shiftKey: true }), DEFAULT_RESOLVED_KEYBINDINGS, {}, platform)).toBe(true);
    }
  });

  it("yields workspace/right-panel/terminalFocus chords while preserving PTY control keys", () => {
    const mac = "MacIntel";
    for (const event of [
      key("b", { code: "KeyB", metaKey: true, altKey: true }),
      key("b", { code: "KeyB", metaKey: true }),
      key("o", { code: "KeyO", metaKey: true }),
      key("\\", { code: "Backslash", metaKey: true }),
      key("j", { code: "KeyJ", metaKey: true, shiftKey: true }),
      key("t", { code: "KeyT", metaKey: true, shiftKey: true }),
      key("j", { code: "KeyJ", metaKey: true }),
      key("d", { code: "KeyD", metaKey: true }),
      key("n", { code: "KeyN", metaKey: true }),
      key("[", { code: "BracketLeft", metaKey: true, shiftKey: true }),
    ]) {
      expect(shouldYieldTerminalKeyEvent(event, DEFAULT_RESOLVED_KEYBINDINGS, {}, mac)).toBe(true);
    }
    expect(shouldYieldTerminalKeyEvent(key("1", { code: "Digit1", metaKey: true }), DEFAULT_RESOLVED_KEYBINDINGS, { isDesktop: true, isWeb: false, modelPickerOpen: false }, mac)).toBe(true);

    const withMax = [...DEFAULT_RESOLVED_KEYBINDINGS, ...compileResolvedKeybindingsConfig([{ key: "mod+shift+y", command: "rightPanel.toggleMaximized" }])];
    expect(shouldYieldTerminalKeyEvent(key("y", { code: "KeyY", metaKey: true, shiftKey: true }), withMax, {}, mac)).toBe(true);

    for (const [event, platform] of [
      [key("b", { code: "KeyB", ctrlKey: true }), "Linux x86_64"],
      [key("o", { code: "KeyO", ctrlKey: true }), "Linux x86_64"],
      [key("\\", { code: "Backslash", ctrlKey: true }), "Linux x86_64"],
      [key("c", { code: "KeyC", ctrlKey: true }), "Linux x86_64"],
      [key("Escape"), mac],
      [key("a", { code: "KeyA" }), mac],
    ] as const) {
      expect(shouldYieldTerminalKeyEvent(event, DEFAULT_RESOLVED_KEYBINDINGS, {}, platform)).toBe(false);
    }
  });
});
