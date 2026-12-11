// @vitest-environment jsdom
// GOAT 2 Perf-R4: a plain typed key leaves both modifier stores without a DOM walk or a new snapshot.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { shortcutModifierStore, useShortcutModifierState, type ShortcutModifierState } from "./shortcutModifierState";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLDivElement;
let seen: ShortcutModifierState[];
function Probe() {
  seen.push(useShortcutModifierState(true));
  return null;
}

beforeEach(async () => {
  seen = [];
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root.render(createElement(Probe)));
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

function press(target: EventTarget, init: KeyboardEventInit & { key: string }, type: "keydown" | "keyup" = "keydown") {
  act(() => {
    target.dispatchEvent(new KeyboardEvent(type, { bubbles: true, ...init }));
  });
}

describe("shortcutModifierState plain-key fast path", () => {
  it("walks no DOM for plain keys typed into an input while no modifier is held", () => {
    const unsubscribe = shortcutModifierStore.subscribe(() => undefined);
    const input = document.createElement("textarea");
    document.body.append(input);
    const before = shortcutModifierStore.getSnapshot();
    const closest = vi.spyOn(Element.prototype, "closest");
    for (const key of ["a", " ", "Backspace", "ㅎ"]) {
      press(input, { key });
      press(input, { key }, "keyup");
    }
    expect(closest).not.toHaveBeenCalled();
    expect(shortcutModifierStore.getSnapshot()).toBe(before);
    expect(seen.at(-1)).toBe(seen[0]);
    unsubscribe();
  });

  it("still tracks Meta outside editables, ignores it inside them, and drops it on the next plain key without Meta", () => {
    const unsubscribe = shortcutModifierStore.subscribe(() => undefined);
    const input = document.createElement("input");
    const pane = document.createElement("div");
    document.body.append(input, pane);
    press(pane, { key: "Meta", metaKey: true });
    expect(shortcutModifierStore.getSnapshot().metaKey).toBe(true);
    expect(seen.at(-1)?.metaKey).toBe(true);
    press(pane, { key: "a" });
    expect(shortcutModifierStore.getSnapshot().metaKey).toBe(false);
    expect(seen.at(-1)?.metaKey).toBe(false);
    press(input, { key: "Meta", metaKey: true });
    expect(shortcutModifierStore.getSnapshot().metaKey).toBe(true);
    expect(seen.at(-1)?.metaKey).toBe(false);
    press(input, { key: "Meta" }, "keyup");
    expect(shortcutModifierStore.getSnapshot().metaKey).toBe(false);
    unsubscribe();
  });

  it("resets stuck modifier state on visibilitychange and contextmenu (PR-035)", () => {
    const unsubscribe = shortcutModifierStore.subscribe(() => undefined);
    const pane = document.createElement("div");
    document.body.append(pane);

    press(pane, { key: "Meta", metaKey: true });
    expect(shortcutModifierStore.getSnapshot().metaKey).toBe(true);
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(shortcutModifierStore.getSnapshot().metaKey).toBe(false);

    press(pane, { key: "Control", ctrlKey: true });
    expect(shortcutModifierStore.getSnapshot().ctrlKey).toBe(true);
    act(() => {
      window.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    });
    expect(shortcutModifierStore.getSnapshot().ctrlKey).toBe(false);

    unsubscribe();
  });
});
