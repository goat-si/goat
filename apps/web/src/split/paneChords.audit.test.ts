// The pane chords are matched in code, outside the editable keybindings, so nothing else warns when a default takes one.
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { expect, it } from "vitest";
import { matchTerminalsChord } from "../terminals/terminalsKeys.ts";
import { matchMuxShortcut } from "../mux/muxShortcuts.ts";
import { matchPaneChord, matchSplitPickerChord } from "./paneChords.ts";

const press = (code: string, shiftKey: boolean, altKey = true) => ({ code, key: code, metaKey: true, ctrlKey: false, altKey, shiftKey });
const CHORDS = [
  { code: "Backslash", key: "\\", shift: false, alt: true },
  { code: "Equal", key: "=", shift: true, alt: false },
  ...["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].flatMap((code) => [false, true].map((shift) => ({ code, key: code.toLowerCase(), shift, alt: true }))),
];

it("no default keybinding uses a pane chord", () => {
  const taken = CHORDS.flatMap((chord) => DEFAULT_RESOLVED_KEYBINDINGS.filter(({ shortcut }) =>
    shortcut.key === chord.key && shortcut.modKey && shortcut.altKey === chord.alt && shortcut.shiftKey === chord.shift).map((rule) => rule.command));
  expect(DEFAULT_RESOLVED_KEYBINDINGS.some(({ shortcut }) => shortcut.modKey && shortcut.key === "b" && shortcut.altKey)).toBe(true);
  expect(taken).toEqual([]);
});

it("each pane chord has one meaning in the multiplexer and none in the Terminals-only table", () => {
  for (const chord of CHORDS) {
    const event = press(chord.code, chord.shift, chord.alt);
    expect(Number(matchPaneChord(event, "MacIntel") !== null) + Number(matchSplitPickerChord(event, "MacIntel"))).toBe(1);
    expect(matchTerminalsChord(event, "MacIntel")).toBeNull();
  }
  expect(matchMuxShortcut(press("ArrowUp", false), "MacIntel")).toBe("focus.up");
  expect(matchMuxShortcut(press("ArrowUp", true), "MacIntel")).toBe("swap.up");
  // The chords the panes must leave alone: diff, previous and next thread, right panel.
  for (const event of [press("KeyD", false, false), press("BracketLeft", true, false), press("BracketRight", true, false), press("Backslash", false, false), press("KeyB", false)]) expect(matchPaneChord(event, "MacIntel")).toBeNull();
});
