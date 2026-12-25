// @vitest-environment jsdom
// Alt+P on a highlighted skill, through the real editor and menu hook.
import { act, useRef, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import type { GlobalSkillEntry } from "@goat2/contracts-rs";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { pinnedSkillStore } from "./pinnedSkills.ts";
import { useComposerTriggers } from "./useComposerTriggers.ts";
import { __resetComposerTriggerCachesForTests } from "./useComposerTriggerSources.ts";

const skill = { name: "code-review", displayName: "Code review", description: "", path: "/s/SKILL.md", enabled: true, source: "goat", slug: "code-review", userInvocable: true } as unknown as GlobalSkillEntry;
let host: HTMLDivElement, root: Root, editor: ComposerEditorHandle | null;
let value = "";

function Harness() {
  const [text, setText] = useState("");
  const ref = useRef<ComposerEditorHandle | null>(null);
  const triggers = useComposerTriggers({ cwd: "/repo", threadId: "t", sideChatAvailable: false, canFork: true, editorRef: ref, globalSkillsOverride: [skill] });
  return (
    <ComposerPromptEditor
      ref={(instance: ComposerEditorHandle | null) => { ref.current = instance; editor = instance; }}
      value={text} placeholder="Ask" onChange={(next: string) => { value = next; setText(next); }} onSubmit={() => {}}
      onTriggerEvent={triggers.onTriggerEvent} onEditorKeyDown={triggers.onEditorKeyDown}
    />
  );
}
beforeEach(() => {
  localStorage.clear();
  window.dispatchEvent(new StorageEvent("storage", { key: null }));
  __resetComposerTriggerCachesForTests();
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  act(() => root.render(<Harness />));
  act(() => editor!.insertText("$code"));
});
afterEach(() => { act(() => root.unmount()); document.body.innerHTML = ""; });

const press = (init: KeyboardEventInit) => {
  const event = new KeyboardEvent("keydown", { key: "π", code: "KeyP", altKey: true, bubbles: true, cancelable: true, ...init });
  act(() => { host.querySelector("[contenteditable]")!.dispatchEvent(event); });
  return event.defaultPrevented;
};
const pinned = () => pinnedSkillStore.get().map((pin) => pin.name);

it("pins once while the key is held, types nothing, and unpins on the next press", () => {
  expect(press({})).toBe(true);
  expect(press({ repeat: true })).toBe(true);
  expect(press({ repeat: true })).toBe(true);
  expect(pinned()).toEqual(["code-review"]);
  expect(value).toBe("$code");
  press({});
  expect(pinned()).toEqual([]);
});

it("leaves the key to an input method that is composing", () => {
  press({ isComposing: true });
  expect(pinned()).toEqual([]);
});
