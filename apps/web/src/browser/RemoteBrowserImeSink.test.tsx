// @vitest-environment jsdom
// The live browser IME sink: a cancelled composition sends nothing, the confirming Enter never reaches the page as an
// orphan key, typing after a Hangul syllable passes through, and the guard resets on blur and unmount.
import { act, createRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { LiveViewInputEvent } from "@goat2/contracts-rs";
import { RemoteBrowserImeSink } from "./RemoteBrowserImeSink";
import { beginLiveImeComposition, createLiveImeGuard, type LiveImeGuard } from "./remoteBrowserInput";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

function mount(guard: LiveImeGuard, keys: "send" | "bubble" = "send", inControl = true) {
  const sent: LiveViewInputEvent[] = [];
  const outerKeys: string[] = [];
  const inputRef = createRef<HTMLTextAreaElement | null>() as { current: HTMLTextAreaElement | null };
  act(() =>
    root.render(
      <div onKeyDown={(ev) => outerKeys.push(ev.key)}>
        <RemoteBrowserImeSink inputRef={inputRef} imeGuard={guard} inControl={inControl} ariaLabel="page" onInput={(e) => sent.push(e)} keys={keys} />
      </div>,
    ),
  );
  const sink = host.querySelector<HTMLTextAreaElement>("[data-remote-browser-ime]")!;
  return { sent, outerKeys, sink, inputRef };
}
const fire = (el: Element, event: Event) => act(() => { el.dispatchEvent(event); });
const keyEvent = (type: string, key: string, code: string) => new KeyboardEvent(type, { key, code, bubbles: true, cancelable: true });

it("sends nothing for a composition whose pre-edit was deleted, and takes the trailing Escape", () => {
  const { sent, sink } = mount(createLiveImeGuard());
  fire(sink, new CompositionEvent("compositionstart", { bubbles: true }));
  sink.value = "";
  fire(sink, new CompositionEvent("compositionend", { bubbles: true, data: "" }));
  expect(sink.value).toBe("");
  fire(sink, keyEvent("keydown", "Escape", "Escape"));
  fire(sink, keyEvent("keyup", "Escape", "Escape"));
  expect(sent).toEqual([]);
});

it("commits the composed text once and swallows the trailing Enter keydown and keyup", () => {
  const { sent, sink } = mount(createLiveImeGuard());
  fire(sink, new CompositionEvent("compositionstart", { bubbles: true }));
  fire(sink, new CompositionEvent("compositionend", { bubbles: true, data: "안녕" }));
  fire(sink, keyEvent("keydown", "Enter", "Enter"));
  fire(sink, keyEvent("keyup", "Enter", "Enter"));
  expect(sent).toEqual([{ type: "text", text: "안녕" }]);
});

it("passes a space typed after a Hangul syllable", () => {
  const { sent, sink } = mount(createLiveImeGuard());
  fire(sink, new CompositionEvent("compositionstart", { bubbles: true }));
  fire(sink, new CompositionEvent("compositionend", { bubbles: true, data: "한" }));
  sink.value = " ";
  fire(sink, new InputEvent("input", { bubbles: true, inputType: "insertText", data: " " }));
  expect(sent).toEqual([{ type: "text", text: "한" }, { type: "text", text: " " }]);
});

it("leaves keys to the container in bubble mode", () => {
  const { sent, outerKeys, sink } = mount(createLiveImeGuard(), "bubble");
  fire(sink, keyEvent("keydown", "a", "KeyA"));
  expect(outerKeys).toEqual(["a"]);
  expect(sent).toEqual([]);
});

it("resets the guard on blur, out of control, and on unmount", () => {
  const guard = createLiveImeGuard();
  const { sink, inputRef } = mount(guard);
  beginLiveImeComposition(guard);
  act(() => sink.focus());
  act(() => sink.blur());
  expect(guard.composing).toBe(false);
  beginLiveImeComposition(guard);
  mount(guard, "send", false);
  fire(sink, keyEvent("keydown", "a", "KeyA"));
  expect(guard.composing).toBe(false);
  expect(inputRef.current).toBe(sink);
  beginLiveImeComposition(guard);
  act(() => root.render(<div />));
  expect(guard).toEqual(createLiveImeGuard());
});

it("keeps one ref callback across renders, so a re-render mid-composition keeps the composition", () => {
  const guard = createLiveImeGuard();
  const onInput = vi.fn();
  const inputRef = { current: null as HTMLTextAreaElement | null };
  const view = (label: string) => <RemoteBrowserImeSink inputRef={inputRef} imeGuard={guard} inControl ariaLabel={label} onInput={onInput} />;
  act(() => root.render(view("a")));
  beginLiveImeComposition(guard);
  act(() => root.render(view("b")));
  expect(guard.composing).toBe(true);
});

it("commits what the sink holds when the input method leaves data empty (IBus, Fcitx, blur), and only once", () => {
  const { sent, sink } = mount(createLiveImeGuard());
  fire(sink, new CompositionEvent("compositionstart", { bubbles: true }));
  sink.value = "你好";
  fire(sink, new CompositionEvent("compositionend", { bubbles: true, data: "" }));
  expect(sink.value).toBe("");
  fire(sink, new CompositionEvent("compositionstart", { bubbles: true }));
  sink.value = "世界";
  fire(sink, new CompositionEvent("compositionend", { bubbles: true, data: "" }));
  expect(sent).toEqual([{ type: "text", text: "你好" }, { type: "text", text: "世界" }]);
});

it("treats a composition Escape ended as a cancel even when the sink still holds the pre-edit", () => {
  const { sent, sink } = mount(createLiveImeGuard());
  fire(sink, new CompositionEvent("compositionstart", { bubbles: true }));
  sink.value = "하";
  fire(sink, new KeyboardEvent("keydown", { key: "Escape", code: "Escape", isComposing: true, bubbles: true, cancelable: true }));
  fire(sink, new CompositionEvent("compositionend", { bubbles: true, data: "" }));
  fire(sink, keyEvent("keyup", "Escape", "Escape"));
  expect(sent).toEqual([]);
  expect(sink.value).toBe("");
});
