// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import * as layout from "../keyboardLayout.ts";
import { matchesDictationShortcut } from "./dictationShortcut.ts";

afterEach(() => vi.restoreAllMocks());
const press = (init: KeyboardEventInit) => new KeyboardEvent("keydown", { ctrlKey: true, ...init });

it("reads the letter of the active layout when an IME hides it", () => {
  vi.spyOn(layout, "getKeyboardLayoutMap").mockReturnValue(new Map([["KeyZ", "y"], ["KeyY", "z"]]));
  for (const key of ["Y", "Process"]) {
    expect(matchesDictationShortcut(press({ key, code: "KeyZ", shiftKey: true }), null, "Win32")).toBe(true);
  }
  expect(matchesDictationShortcut(press({ key: "Process", code: "KeyY", shiftKey: true }), null, "Win32")).toBe(false);
});

it("leaves text typed with AltGr alone", () => {
  const altGr = { key: "Dead", code: "KeyE", altKey: true };
  expect(matchesDictationShortcut(press({ ...altGr, modifierAltGraph: true }), "mod+alt+e", "Win32")).toBe(false);
  expect(matchesDictationShortcut(press(altGr), "mod+alt+e", "Win32")).toBe(true);
});

it("defaults to Option+Space on macOS only", () => {
  const optionSpace = press({ key: "\u00a0", code: "Space", ctrlKey: false, altKey: true });
  const ctrlShiftY = press({ key: "Y", code: "KeyY", shiftKey: true });
  expect(["MacIntel", "Win32", "Linux x86_64"].map((platform) => [
    matchesDictationShortcut(optionSpace, null, platform), matchesDictationShortcut(ctrlShiftY, null, platform),
  ])).toEqual([[true, false], [false, true], [false, true]]);
});
