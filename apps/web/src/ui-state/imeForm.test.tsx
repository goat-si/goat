// @vitest-environment jsdom
// #5660: the Enter that ends a Korean IME composition never submits a form; a later Enter does. Browsers submit a form
// from a text field on an Enter keydown nobody prevented (implicit submission); jsdom does not, so pressEnter does it.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { IME_COMMIT_ENTER_WINDOW_MS, useImeSafeFormProps } from "./imeForm.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
});

function mountForm() {
  const submitted = vi.fn();
  function Form() {
    const ime = useImeSafeFormProps();
    return createElement("form", { ...ime, onSubmit: (event: { preventDefault(): void }) => { event.preventDefault(); submitted(); } },
      createElement("input", { "aria-label": "Your name" }));
  }
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(createElement(Form)));
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  const input = host.querySelector("input")!;
  const at = <E extends Event>(event: E, timeStamp: number): E => {
    Object.defineProperty(event, "timeStamp", { value: timeStamp });
    return event;
  };
  const key = (type: "keydown" | "keyup", init: { key: string; keyCode?: number; isComposing?: boolean }, timeStamp: number) => {
    const event = at(new KeyboardEvent(type, { key: init.key, isComposing: init.isComposing ?? false, bubbles: true, cancelable: true }), timeStamp);
    if (init.keyCode !== undefined) Object.defineProperty(event, "keyCode", { value: init.keyCode });
    act(() => { input.dispatchEvent(event); });
    return event;
  };
  return {
    submitted,
    input,
    pressEnter(init: { keyCode?: number; isComposing?: boolean }, timeStamp: number) {
      const down = key("keydown", { key: "Enter", ...init }, timeStamp);
      if (!down.defaultPrevented) act(() => input.form!.requestSubmit());
      return down;
    },
    keyDown: (init: { key: string; keyCode?: number; isComposing?: boolean }, timeStamp: number) => key("keydown", init, timeStamp),
    keyUp: (keyName: string, timeStamp: number) => key("keyup", { key: keyName }, timeStamp),
    compositionEnd(timeStamp: number) {
      act(() => { input.dispatchEvent(at(new CompositionEvent("compositionend", { bubbles: true, data: "녕" }), timeStamp)); });
    },
  };
}

describe("useImeSafeFormProps (#5660)", () => {
  it("Chrome on macOS: the composing Enter and the plain Enter it sends again never submit; the next Enter does", () => {
    const f = mountForm();
    expect(f.pressEnter({ keyCode: 229, isComposing: true }, 1_000).defaultPrevented).toBe(true);
    f.compositionEnd(1_002);
    // The repeated keydown carries the native press time, so it can read earlier than compositionend.
    expect(f.pressEnter({ keyCode: 13 }, 1_000).defaultPrevented).toBe(true);
    f.keyUp("Enter", 1_090);
    expect(f.submitted).not.toHaveBeenCalled();
    f.pressEnter({ keyCode: 13 }, 1_400);
    expect(f.submitted).toHaveBeenCalledTimes(1);
  });

  it("an Enter that only says isComposing never submits", () => {
    const f = mountForm();
    f.pressEnter({ isComposing: true }, 500);
    f.keyUp("Enter", 560);
    expect(f.submitted).not.toHaveBeenCalled();
  });

  it("Safari: compositionend first, then an Enter keydown with keyCode 229, never submits", () => {
    const f = mountForm();
    f.keyDown({ key: "Process", keyCode: 229, isComposing: true }, 100);
    f.keyUp("ㅕ", 150);
    f.compositionEnd(2_000);
    expect(f.pressEnter({ keyCode: 229 }, 2_001).defaultPrevented).toBe(true);
    f.keyUp("Enter", 2_080);
    expect(f.submitted).not.toHaveBeenCalled();
    f.pressEnter({ keyCode: 13 }, 2_500);
    expect(f.submitted).toHaveBeenCalledTimes(1);
  });

  it("a composition ended by a click or with a missed keyup never swallows the next Enter", () => {
    const f = mountForm();
    // Ended by a click: every key was already up.
    f.keyDown({ key: "Process", keyCode: 229, isComposing: true }, 100);
    f.keyUp("ㅇ", 160);
    f.compositionEnd(500);
    f.pressEnter({ keyCode: 13 }, 505);
    expect(f.submitted).toHaveBeenCalledTimes(1);
    // A keyup this page never saw (the window lost focus): the pointer press drops the held key.
    f.keyDown({ key: "Process", keyCode: 229, isComposing: true }, 1_000);
    act(() => { f.input.dispatchEvent(new Event("pointerdown", { bubbles: true })); });
    f.compositionEnd(1_100);
    f.pressEnter({ keyCode: 13 }, 1_105);
    expect(f.submitted).toHaveBeenCalledTimes(2);
    // Without any of those, the window still bounds it: a press after the window submits.
    f.keyDown({ key: "Process", keyCode: 229, isComposing: true }, 2_000);
    f.compositionEnd(2_100);
    f.pressEnter({ keyCode: 13 }, 2_100 + IME_COMMIT_ENTER_WINDOW_MS + 1);
    expect(f.submitted).toHaveBeenCalledTimes(3);
  });

  it("a plain Enter without IME submits at once", () => {
    const f = mountForm();
    f.pressEnter({ keyCode: 13 }, 10);
    expect(f.submitted).toHaveBeenCalledTimes(1);
  });

  it("composes caller onKeyDown and onBlur without losing IME submit protection", () => {
    const submitted = vi.fn();
    const onKeyDown = vi.fn();
    const onBlur = vi.fn();
    function ComposedForm() {
      const ime = useImeSafeFormProps({ onKeyDown, onBlur });
      return createElement(
        "form",
        { ...ime, onSubmit: (event: { preventDefault(): void }) => { event.preventDefault(); submitted(); } },
        createElement("input", { "aria-label": "Branch" }),
      );
    }
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => root.render(createElement(ComposedForm)));
    cleanup = () => { act(() => root.unmount()); host.remove(); };
    const input = host.querySelector("input")!;
    const key = (type: "keydown" | "keyup", init: { key: string; keyCode?: number; isComposing?: boolean }, timeStamp: number) => {
      const event = new KeyboardEvent(type, { key: init.key, isComposing: init.isComposing ?? false, bubbles: true, cancelable: true });
      Object.defineProperty(event, "timeStamp", { value: timeStamp });
      if (init.keyCode !== undefined) Object.defineProperty(event, "keyCode", { value: init.keyCode });
      act(() => { input.dispatchEvent(event); });
      return event;
    };

    const composingEnter = key("keydown", { key: "Enter", keyCode: 229, isComposing: true }, 1_000);
    expect(composingEnter.defaultPrevented).toBe(true);
    expect(onKeyDown).toHaveBeenCalledTimes(1);
    const esc = key("keydown", { key: "Escape" }, 1_100);
    expect(esc.defaultPrevented).toBe(false);
    expect(onKeyDown).toHaveBeenCalledTimes(2);
    act(() => { input.dispatchEvent(new FocusEvent("focusout", { bubbles: true })); });
    expect(onBlur).toHaveBeenCalledTimes(1);
    expect(submitted).not.toHaveBeenCalled();
  });
});
