// @vitest-environment jsdom
import { act, createElement } from "react";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { parseKeybindingShortcut } from "@goat2/client/keybinding-shortcut";
import { afterEach, expect, it } from "vitest";
import { createTestDom } from "../test/virtualListLayout.ts";
import { readVoicePreferences, useVoicePreferences, writeVoicePreferences } from "../voice/voicePreferences.ts";
import { DictationShortcutRows } from "./DictationShortcutRows.tsx";
import { dictationShortcutProblem } from "./dictationShortcutRules.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const { cleanup, render } = createTestDom();
afterEach(() => { cleanup(); localStorage.clear(); });

function Rows() {
  const prefs = useVoicePreferences();
  return createElement(DictationShortcutRows, {
    shortcut: prefs.shortcut, mode: prefs.shortcutMode, onChange: (patch) => writeVoicePreferences({ ...prefs, ...patch }),
  });
}

it("records, refuses and resets the dictation shortcut", () => {
  localStorage.setItem("goat2:voice-preferences:v1", JSON.stringify({ pushToTalkEnabled: true }));
  const host = render(createElement(Rows));
  const recorder = host.querySelector<HTMLButtonElement>("[data-voice-ptt-shortcut]")!;
  const reset = host.querySelector<HTMLButtonElement>("[data-voice-shortcut-reset]")!;
  const press = (init: KeyboardEventInit) =>
    act(() => { recorder.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init })); });
  const record = (init: KeyboardEventInit) => { act(() => recorder.click()); press(init); };
  expect(recorder.textContent).toBe("Ctrl+Shift+Y");
  expect(reset.disabled).toBe(true);

  act(() => recorder.click());
  press({ key: "Control", code: "ControlLeft", ctrlKey: true });
  press({ key: "Shift", code: "ShiftLeft", ctrlKey: true, shiftKey: true });
  expect(recorder.textContent).toBe("Ctrl+Shift+…");
  expect(readVoicePreferences().shortcut).toBeNull();
  press({ key: "Process", code: "KeyG", ctrlKey: true, shiftKey: true });
  expect(readVoicePreferences().shortcut).toBe("mod+shift+g");
  expect(recorder.textContent).toBe("Ctrl+Shift+G");

  const refused: ReadonlyArray<readonly [KeyboardEventInit, string]> = [
    [{ key: "g", code: "KeyG" }, "Add Ctrl / Alt"],
    [{ key: "Enter", code: "Enter", ctrlKey: true }, "can't be used"],
    [{ key: " ", code: "Space", altKey: true }, "can't be used"],
    [{ key: "F8", code: "F8" }, "can't be used"],
    [{ key: "s", code: "KeyS", ctrlKey: true, altKey: true }, "can't be used"],
    [{ key: "\\", code: "Backslash", ctrlKey: true }, "can't be used"],
    [{ key: "@", code: "KeyQ", ctrlKey: true, altKey: true, modifierAltGraph: true }, "can't be used"],
    [{ key: "k", code: "KeyK", ctrlKey: true }, "already used"],
  ];
  for (const [init, message] of refused) {
    record(init);
    expect(host.querySelector("[data-voice-shortcut-problem]")?.textContent).toContain(message);
    expect(readVoicePreferences().shortcut).toBe("mod+shift+g");
  }
  press({ key: "Escape", code: "Escape" });
  expect(host.querySelector("[data-voice-shortcut-problem]")).toBeNull();
  expect(recorder.textContent).toBe("Ctrl+Shift+G");

  act(() => reset.click());
  expect(readVoicePreferences().shortcut).toBeNull();
  expect(recorder.textContent).toBe("Ctrl+Shift+Y");
  const mode = host.querySelector<HTMLSelectElement>("[data-voice-shortcut-mode]")!;
  act(() => { mode.value = "toggle"; mode.dispatchEvent(new Event("change", { bubbles: true })); });
  expect(readVoicePreferences().shortcutMode).toBe("toggle");
});

it.each([
  ["Win32", "mod+shift+y", null], ["MacIntel", "alt+space", null], ["MacIntel", "mod+shift+y", null], ["Win32", "alt+j", null],
  ["MacIntel", "alt+e", "modifier"], ["Win32", "alt+p", "reserved"], ["Win32", "ctrl+alt+.", "reserved"], ["Win32", "mod+.", "reserved"], ["MacIntel", "ctrl+.", "reserved"],
  ["MacIntel", "ctrl+h", "reserved"], ["Win32", "mod++", "reserved"], ["MacIntel", "mod+shift+l", "reserved"],
  ["Win32", "ctrl+tab", "reserved"], ["Win32", "alt+r", "taken"], ["Win32", "mod+1", "taken"],
])("on %s %s is %s", (platform, keys, problem) => {
  expect(dictationShortcutProblem(parseKeybindingShortcut(keys)!, DEFAULT_RESOLVED_KEYBINDINGS, platform)).toBe(problem);
});
