import { afterEach, expect, it, vi } from "vitest";
import { getKeyboardLayoutMap, trackKeyboardLayout } from "./keyboardLayout";
import { shortcutKeyFromEvent } from "./keybindings";

let stop: (() => void) | undefined;
afterEach(() => { stop?.(); stop = undefined; });

const DVORAK = new Map([["KeyN", "b"]]);
// Option+B on a Dvorak keyboard: macOS turns the key into a symbol, and the physical key is QWERTY's N.
const optionB = { key: "\u222b", code: "KeyN", altKey: true, shiftKey: false };

it("resolves an Option shortcut by the letter printed on the key once the layout is tracked", async () => {
  expect(shortcutKeyFromEvent(optionB, "MacIntel")).not.toBe("b");
  stop = trackKeyboardLayout({ getLayoutMap: () => Promise.resolve(DVORAK) }, new EventTarget());
  await vi.waitFor(() => expect(getKeyboardLayoutMap()).toBe(DVORAK));
  expect(shortcutKeyFromEvent(optionB, "MacIntel")).toBe("b");
});

it("changes nothing when the layout names no Latin letter, as a Korean input source does", async () => {
  const untracked = shortcutKeyFromEvent(optionB, "MacIntel");
  const korean = new Map([["KeyN", "\u315c"]]);
  stop = trackKeyboardLayout({ getLayoutMap: () => Promise.resolve(korean) }, new EventTarget());
  await vi.waitFor(() => expect(getKeyboardLayoutMap()).toBe(korean));
  expect(shortcutKeyFromEvent(optionB, "MacIntel")).toBe(untracked);
});
