import { describe, expect, it } from "vitest";
import { matchMuxShortcut, muxShortcutLabel } from "../mux/muxShortcuts.ts";
import { matchTerminalsChord, terminalsChordLabel, zoomSlot, type ChordEventLike } from "./terminalsKeys.ts";

const key = (code: string, mods: Partial<ChordEventLike> = {}): ChordEventLike => ({ code, metaKey: true, ctrlKey: false, altKey: false, shiftKey: false, ...mods });

describe("Terminals chords", () => {
  it("uses the Threads multiplexer's keys for the same actions (muscle memory)", () => {
    const pairs: Array<[ChordEventLike, string, string]> = [
      [key("KeyT", { altKey: true }), "newTerminal", "quickTerminal"],
      [key("KeyD"), "splitRight", "splitTerminal"],
      [key("KeyD", { shiftKey: true }), "splitDown", "splitTerminalDown"],
      [key("Enter", { shiftKey: true }), "zoom", "zoom"],
      [key("KeyW"), "closePane", "closePane"],
    ];
    for (const [event, chord, mux] of pairs) {
      expect(matchTerminalsChord(event, "MacIntel")).toBe(chord);
      expect(matchMuxShortcut(event, "MacIntel")).toBe(mux);
      expect(terminalsChordLabel(chord as never, "MacIntel")).toBe(muxShortcutLabel(mux as never, "MacIntel"));
      expect(terminalsChordLabel(chord as never, "Win32")).toBe(muxShortcutLabel(mux as never, "Win32"));
    }
  });

  it("ignores repeats, IME composition, other modifiers and the other platform's modifier", () => {
    expect(matchTerminalsChord({ ...key("KeyD"), repeat: true }, "MacIntel")).toBeNull();
    expect(matchTerminalsChord({ ...key("KeyD"), isComposing: true }, "MacIntel")).toBeNull();
    expect(matchTerminalsChord(key("KeyW", { altKey: true }), "MacIntel")).toBeNull();
    expect(matchTerminalsChord(key("KeyD"), "Win32")).toBeNull();
    expect(matchTerminalsChord(key("KeyD", { metaKey: false, ctrlKey: true }), "Win32")).toBe("splitRight");
  });

  it("numbers the zoomed pane in reading order", () => {
    expect(zoomSlot(["a", "b", "c"], "b")).toEqual({ index: 2, total: 3 });
    expect(zoomSlot(["a"], "a")).toBeNull();
    expect(zoomSlot(["a", "b"], null)).toBeNull();
  });
});
