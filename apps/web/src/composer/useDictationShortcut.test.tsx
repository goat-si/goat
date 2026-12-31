// @vitest-environment jsdom
import { act, createElement, createRef, useRef, useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { createTestDom } from "../test/virtualListLayout.ts";
import { DEFAULT_VOICE_PREFERENCES, writeVoicePreferences } from "../voice/voicePreferences.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { useDictationShortcut } from "./useDictationShortcut.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const { cleanup, render } = createTestDom();
afterEach(() => { cleanup(); localStorage.clear(); });

/** `slow` still shows its recording after stop, as the control does until the microphone has flushed. */
function Composer({ name, log, slow }: { readonly name: string; readonly log: (entry: string) => void; readonly slow?: boolean }) {
  const root = useRef<HTMLSpanElement>(null);
  const [phase, setPhase] = useState("idle");
  const start = () => { log("start " + name); setPhase("listening"); };
  const stop = () => { log("stop " + name); if (slow !== true) setPhase("idle"); };
  useDictationShortcut({ rootRef: root, disabled: false, phase, start, stop });
  return createElement("form", { "data-chat-composer-form": "" },
    createElement("textarea", { name }),
    createElement("span", { ref: root }, phase === "idle"
      ? createElement("button", { type: "button", "data-composer-voice-button": "", "data-voice-state": "ready", onClick: start }) : null));
}
const two = (log: (entry: string) => void, slow = false) => render(createElement("div", null,
  createElement(Composer, { name: "first", log, slow }), createElement(Composer, { name: "second", log })));
const press = (target: Element, type = "keydown", init: KeyboardEventInit = {}) => act(() => {
  target.dispatchEvent(new KeyboardEvent(type, { key: "Y", code: "KeyY", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true, ...init }));
});

it.each(["first", "second"])("toggle mode stops the %s composer from anywhere and never records in two", (name) => {
  writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true, shortcutMode: "toggle" });
  const log = vi.fn();
  const host = two(log);
  const own = host.querySelector("textarea[name=" + name + "]")!;
  const other = host.querySelector("textarea:not([name=" + name + "])")!;
  press(own);
  press(other);
  press(own);
  // Starting from the microphone button removes it, which leaves the focus on the page.
  press(document.body);
  expect(log.mock.calls.flat()).toEqual(["start " + name, "stop " + name, "start " + name, "stop " + name]);
  press(document.body);
  expect(log).toHaveBeenCalledTimes(4);
});

it("ends the first recording when the microphone button starts one in another composer", () => {
  writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true, shortcutMode: "toggle" });
  const log = vi.fn();
  const host = two(log, true);
  for (const name of ["first", "second"]) {
    act(() => host.querySelector<HTMLElement>("textarea[name=" + name + "] ~ span button")!.click());
  }
  expect(log.mock.calls.flat()).toEqual(["start first", "start second", "stop first"]);
  press(document.body);
  expect(log).toHaveBeenLastCalledWith("stop second");
});

it("a recording started in toggle mode still stops after the mode changes to hold", () => {
  writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true, shortcutMode: "toggle" });
  const log = vi.fn();
  const first = two(log).querySelector("textarea")!;
  press(first);
  act(() => writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true }));
  press(first);
  expect(log.mock.calls.flat()).toEqual(["start first", "stop first"]);
});

it("hold mode ends when any key of the shortcut goes up and starts no second recording meanwhile", () => {
  writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true });
  const log = vi.fn();
  const [first, second] = [...two(log).querySelectorAll("textarea")];
  press(first!);
  press(second!);
  press(first!, "keyup", { key: "a", code: "KeyA" });
  expect(log.mock.calls.flat()).toEqual(["start first"]);
  // macOS sends no key-up for a letter while Command is held, so a modifier alone has to end it.
  press(first!, "keyup", { key: "Control", code: "ControlLeft", ctrlKey: false });
  expect(log.mock.calls.flat()).toEqual(["start first", "stop first"]);
});

it("a transcript that arrives late leaves the focus in the composer the person moved to", () => {
  const editors = [createRef<ComposerEditorHandle>(), createRef<ComposerEditorHandle>()];
  const host = render(createElement("div", null, ...editors.map((ref) => createElement("form", { "data-chat-composer-form": "" },
    createElement(ComposerPromptEditor, { ref, value: "", placeholder: "Message", onChange: () => {}, onSubmit: () => {} })))));
  const boxes = host.querySelectorAll<HTMLElement>('[role="textbox"]');
  act(() => { boxes[1]!.focus(); editors[0]!.current!.insertTextAtCursor("late"); });
  expect(boxes[0]!.textContent).toBe("late");
  expect(document.activeElement).toBe(boxes[1]);
});
