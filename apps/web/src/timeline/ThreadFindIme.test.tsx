// @vitest-environment jsdom
// Korean (and other IME) input in the find bar: a syllable being composed is not a query yet. Find searches what the
// person committed, once, so composing "큐알" does not search "ㅋ", "큐", "큐ㅇ" and "큐아" on the way, each repainting
// matches and moving the timeline; Enter and Escape that confirm or cancel the composition neither step nor close.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import { closeThreadFind, openThreadFind, useThreadFindStore } from "../components/chat/threadFindStore.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";
import { ThreadFind } from "./ThreadFind.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const time = "2026-12-12T01:00:00.000Z";
const items = projectGoat2Thread({
  threadId: "t",
  streaming: {},
  lines: [
    line(1, time, { type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null }),
    ...["큐알 코드로 연결합니다", "다른 큐알 화면", "큐 대기열"].map((text, index) =>
      line(index + 2, time, {
        type: "item.completed",
        runId: "r-1",
        engineLocator: null,
        item: item("t", "r-1", "item-" + index, time, { type: "assistant_message", messageId: "m-" + index, text, streaming: false }),
      }),
    ),
  ],
}).visibleTurnItems;

afterEach(() => {
  closeThreadFind();
  document.body.innerHTML = "";
});

function mount() {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => openThreadFind("t"));
  act(() => {
    root.render(createElement(ThreadFind, { enabled: true, threadKey: "t", items, hasOlder: false, loading: false, pageError: null, onLoadOlder: () => {}, connected: true, children: null }));
  });
  const input = host.querySelector<HTMLInputElement>('input[aria-label="Find in thread"]')!;
  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  const compose = (value: string) =>
    act(() => {
      setValue.call(input, value);
      input.dispatchEvent(new InputEvent("input", { bubbles: true, isComposing: true, data: value }));
    });
  const label = () => host.querySelector("[data-thread-find-bar] [aria-hidden]")?.textContent;
  return { input, compose, label, unmount: () => act(() => root.unmount()) };
}

it("searches the committed syllables once instead of each composing step", () => {
  const { input, compose, label, unmount } = mount();
  const navigationBefore = useThreadFindStore.getState().navigationId;
  act(() => input.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true })));
  for (const step of ["ㅋ", "큐", "큐ㅇ", "큐아", "큐알"]) {
    compose(step);
    // The bar shows what is being composed; find has not searched it.
    expect(input.value).toBe(step);
    expect(useThreadFindStore.getState().query).toBe("");
    expect(useThreadFindStore.getState().navigationId).toBe(navigationBefore);
  }
  act(() => input.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "큐알" })));
  expect(useThreadFindStore.getState().query).toBe("큐알");
  expect(useThreadFindStore.getState().navigationId).toBe(navigationBefore + 1);
  expect(label()).toBe("1/2");
  // The input event some engines send after compositionend carries the same text: no second search.
  act(() => input.dispatchEvent(new InputEvent("input", { bubbles: true, isComposing: false, data: "큐알" })));
  expect(useThreadFindStore.getState().navigationId).toBe(navigationBefore + 1);
  unmount();
});

it("Enter and Escape that end a composition neither step nor close find", () => {
  const { input, compose, label, unmount } = mount();
  act(() => input.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true })));
  compose("큐알");
  act(() => input.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "큐알" })));
  expect(label()).toBe("1/2");
  act(() => input.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true })));
  compose("큐알ㅋ");
  act(() => {
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", keyCode: 229, isComposing: true, bubbles: true, cancelable: true }));
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", keyCode: 229, isComposing: true, bubbles: true, cancelable: true }));
  });
  expect(label()).toBe("1/2");
  expect(useThreadFindStore.getState().threadKey).toBe("t");
  expect(useThreadFindStore.getState().query).toBe("큐알");
  unmount();
});

