// @vitest-environment jsdom
// TurnForkMenu's open effect focuses the first item. It was keyed on `onClose`, which its parent V1ThreadTimelineBody
// passes inline; that parent is not compiled by React Compiler (scripts/react-compiler-bailouts.json), so every timeline
// render (a streaming reply) ran the effect again and pulled keyboard focus back to the first item.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { TurnForkMenu, type TurnForkMenuState } from "./TurnForkMenu.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const state: TurnForkMenuState = { sourceThreadId: "t1", runId: "r1", anchor: { x: 10, y: 10 }, inWorktree: false };

it("keeps focus on the item the user moved to when the parent re-renders with a new onClose", () => {
  const closed: string[] = [];
  const render = (tag: string) =>
    act(() =>
      root.render(
        createElement(TurnForkMenu, {
          state,
          busy: false,
          onForkCurrent: () => {},
          onForkNewWorktree: () => {},
          onClose: () => closed.push(tag),
        }),
      ),
    );
  render("first");
  const items = [...host.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
  expect(items).toHaveLength(2);
  expect(document.activeElement).toBe(items[0]);
  items[1]!.focus();

  render("second");
  expect(document.activeElement).toBe(items[1]);

  // Escape still closes through the latest onClose.
  act(() => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  });
  expect(closed).toEqual(["second"]);
});
