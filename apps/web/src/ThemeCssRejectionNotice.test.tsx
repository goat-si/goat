// @vitest-environment jsdom
// PR-038: the theme CSS refusal notice closes with its close button, or Escape while it has focus, and stays closed for
// that stylesheet; another refused stylesheet shows it again.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("./lib/themeCssSanitizer.ts", () => ({
  exemptProtectedParts: (css: string) => css,
  sanitizeThemeCss: (css: string) => {
    if (css.includes("refused")) throw new Error("unsupported theme CSS");
    return css;
  },
}));

import { setWebLocaleForTest } from "./i18n/index.ts";
import { __resetThemeCssForTests, syncThemeCss } from "./themeCss.ts";
import { ThemeCssRejectionNotice } from "./ThemeCssRejectionNotice.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class FakeSheet {
  replaceSync() {}
}

let view: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  setWebLocaleForTest("en");
  vi.stubGlobal("CSSStyleSheet", FakeSheet);
  Object.defineProperty(document, "adoptedStyleSheets", { configurable: true, writable: true, value: [] });
  __resetThemeCssForTests();
  view = document.createElement("div");
  document.body.append(view);
  root = createRoot(view);
  act(() => root.render(<ThemeCssRejectionNotice />));
});
afterEach(() => {
  act(() => root.unmount());
  view.remove();
  __resetThemeCssForTests();
  vi.unstubAllGlobals();
  setWebLocaleForTest(null);
});

async function refuse(css: string) {
  await act(async () => {
    syncThemeCss(css);
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  await vi.waitFor(() => expect(view.querySelector("[data-theme-css-rejection]")).not.toBeNull());
}

function pressEscape(target: Element): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true });
  act(() => { target.dispatchEvent(event); });
  return event;
}

it("closes with its close button and stays closed for that stylesheet; another refused stylesheet shows it again", async () => {
  await refuse(".x { refused: 1 }");
  const close = view.querySelector<HTMLButtonElement>("[data-theme-css-rejection-dismiss]");
  expect(close?.getAttribute("aria-label")).toBe("Dismiss theme CSS notice");
  act(() => close?.click());
  expect(view.querySelector("[data-theme-css-rejection]")).toBeNull();

  // The same stylesheet synced again (a palette re-apply) does not bring it back.
  await act(async () => { syncThemeCss(".x { refused: 1 }"); await Promise.resolve(); });
  expect(view.querySelector("[data-theme-css-rejection]")).toBeNull();

  await refuse(".y { refused: 2 }");
  expect(view.querySelector("[data-theme-css-rejection]")?.textContent).toContain("only its colors are applied");
});

it("closes with Escape while it has focus, and leaves Escape alone otherwise", async () => {
  await refuse(".x { refused: 1 }");
  const outside = document.createElement("button");
  document.body.append(outside);
  outside.focus();
  expect(pressEscape(outside).defaultPrevented).toBe(false);
  expect(view.querySelector("[data-theme-css-rejection]")).not.toBeNull();

  const close = view.querySelector<HTMLButtonElement>("[data-theme-css-rejection-dismiss]")!;
  close.focus();
  expect(pressEscape(close).defaultPrevented).toBe(true);
  expect(view.querySelector("[data-theme-css-rejection]")).toBeNull();
  outside.remove();
});

it("returns keyboard focus to where it came from, announces only the message, and leaves Escape to a dialog above", async () => {
  await refuse(".x { refused: 1 }");
  const notice = view.querySelector<HTMLElement>("[data-theme-css-rejection]")!;
  expect(notice.getAttribute("role")).toBeNull();
  expect(notice.querySelector('[role="alert"]')?.textContent).toContain("only its colors are applied");
  expect(notice.querySelector('[role="alert"] button')).toBeNull();

  const composer = document.createElement("textarea");
  document.body.append(composer);
  composer.focus();
  const close = notice.querySelector<HTMLButtonElement>("[data-theme-css-rejection-dismiss]")!;
  act(() => close.focus());

  const dialog = document.createElement("div");
  dialog.setAttribute("role", "dialog");
  document.body.append(dialog);
  expect(pressEscape(close).defaultPrevented).toBe(false);
  expect(view.querySelector("[data-theme-css-rejection]")).not.toBeNull();
  dialog.remove();

  expect(pressEscape(close).defaultPrevented).toBe(true);
  expect(view.querySelector("[data-theme-css-rejection]")).toBeNull();
  expect(document.activeElement).toBe(composer);
  composer.remove();
});

it("an accepted stylesheet clears the notice, and the refused one shows it again when it comes back", async () => {
  await refuse(".x { refused: 1 }");
  act(() => view.querySelector<HTMLButtonElement>("[data-theme-css-rejection-dismiss]")?.click());
  await act(async () => {
    syncThemeCss(".ok { color: red }");
    for (let i = 0; i < 5; i += 1) await Promise.resolve();
  });
  await vi.waitFor(() => expect(view.querySelector("[data-theme-css-rejection]")).toBeNull());
  await refuse(".x { refused: 1 }");
  expect(view.querySelector("[data-theme-css-rejection]")).not.toBeNull();
});
