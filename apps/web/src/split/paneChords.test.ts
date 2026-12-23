import { describe, expect, it } from "vitest";
import { EQUALIZE_KEYS, matchPaneChord, matchSplitPickerChord, paneChordLabel, SPLIT_PICKER_KEYS, swapPaneKeys } from "./paneChords.ts";

const press = (code: string, mods: Partial<Record<"metaKey" | "ctrlKey" | "altKey" | "shiftKey" | "repeat" | "isComposing", boolean>> = {}, altGraph = false) => ({
  code, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...mods, getModifierState: () => altGraph,
});

describe("pane chords", () => {
  it("reads focus, swap and equalize with Cmd on macOS and Ctrl elsewhere", () => {
    expect(matchPaneChord(press("ArrowLeft", { metaKey: true, altKey: true }), "MacIntel")).toEqual({ kind: "focus", direction: "left" });
    expect(matchPaneChord(press("ArrowDown", { ctrlKey: true, altKey: true, shiftKey: true }), "Win32")).toEqual({ kind: "swap", direction: "down" });
    expect(matchPaneChord(press("Equal", { metaKey: true, shiftKey: true }), "MacIntel")).toEqual({ kind: "equalize" });
    expect(matchSplitPickerChord(press("Backslash", { metaKey: true, altKey: true }), "MacIntel")).toBe(true);
  });

  it("leaves neighbouring chords alone", () => {
    for (const event of [
      press("ArrowLeft", { metaKey: true }),
      press("ArrowLeft", { altKey: true }),
      press("ArrowLeft", { ctrlKey: true, altKey: true }),
      press("Equal", { metaKey: true }),
      press("BracketLeft", { metaKey: true, shiftKey: true }),
      press("KeyD", { metaKey: true }),
      press("ArrowLeft", { metaKey: true, altKey: true, repeat: true }),
      press("ArrowLeft", { metaKey: true, altKey: true, isComposing: true }),
    ]) expect(matchPaneChord(event, "MacIntel")).toBeNull();
    expect(matchSplitPickerChord(press("Backslash", { metaKey: true }), "MacIntel")).toBe(false);
  });

  it("never takes a character typed with AltGr", () => {
    expect(matchSplitPickerChord(press("Backslash", { ctrlKey: true, altKey: true }, true), "Win32")).toBe(false);
    expect(matchPaneChord(press("ArrowLeft", { ctrlKey: true, altKey: true }, true), "Linux x86_64")).toBeNull();
  });

  it("writes each chord the way the platform does", () => {
    expect(paneChordLabel(EQUALIZE_KEYS, "MacIntel")).toBe("\u2318\u21e7=");
    expect(paneChordLabel(SPLIT_PICKER_KEYS, "MacIntel")).toBe("\u2318\u2325\\");
    expect(paneChordLabel(swapPaneKeys("left"), "Win32")).toBe("Ctrl+Alt+Shift+\u2190");
  });
});
