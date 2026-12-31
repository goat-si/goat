import { createRef, useRef } from "react";
import { createRoot } from "react-dom/client";
import { cdp, page } from "vitest/browser";
import { expect, it, onTestFinished, vi } from "vitest";
import { V1Boundary } from "../V1Boundary.tsx";
import { DEFAULT_VOICE_PREFERENCES, writeVoicePreferences } from "../voice/voicePreferences.ts";
import { ComposerPromptEditor, type ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { useDictationShortcut } from "./useDictationShortcut.ts";

it("commits the syllable being composed, then inserts the transcript after it", async () => {
  writeVoicePreferences({ ...DEFAULT_VOICE_PREFERENCES, pushToTalkEnabled: true, shortcut: "f4" });
  const editor = createRef<ComposerEditorHandle>();
  const start = vi.fn(), committed = vi.fn();
  function Composer() {
    const root = useRef<HTMLSpanElement>(null);
    useDictationShortcut({ rootRef: root, disabled: false, phase: "idle", start, stop: () => editor.current?.insertTextAtCursor("말하기") });
    return <V1Boundary><form data-chat-composer-form="true">
      <ComposerPromptEditor ref={editor} value="" placeholder="Message" sendShortcut="enter" onChange={() => {}} onSubmit={() => {}} />
      <span ref={root}><button type="button" data-composer-voice-button="" data-voice-state="ready">Voice</button></span>
    </form></V1Boundary>;
  }
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const composing: boolean[] = [];
  host.addEventListener("keydown", (event) => composing.push(event.isComposing), true);
  host.addEventListener("compositionend", committed);
  onTestFinished(() => { root.unmount(); host.remove(); localStorage.clear(); });
  root.render(<Composer />);
  const box = page.getByRole("textbox");
  await box.click();
  const input = cdp() as unknown as { send(method: string, params: object): Promise<unknown> };
  await input.send("Input.imeSetComposition", { text: "한", selectionStart: 1, selectionEnd: 1 });
  await expect.element(box).toHaveTextContent("한");
  const f4 = { key: "F4", code: "F4", windowsVirtualKeyCode: 115 };
  await input.send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...f4 });
  expect(composing).toEqual([true]);
  expect(start).toHaveBeenCalledOnce();
  expect(committed).toHaveBeenCalledOnce();
  await input.send("Input.dispatchKeyEvent", { type: "keyUp", ...f4 });
  await expect.poll(() => editor.current?.getValue()).toBe("한말하기");
  expect(box.element().contains(document.activeElement)).toBe(true);
});
