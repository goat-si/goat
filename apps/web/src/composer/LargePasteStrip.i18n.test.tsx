// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index";
import ko from "../i18n/translations/ko.ts";
import { createLargePasteChip } from "./largePaste";
import { LargePasteStrip } from "./LargePasteStrip";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("updates the pasted text label and accessible controls when the language changes", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("en");
  const paste = createLargePasteChip("a\nb", { id: "p1" });
  const view = document.createElement("div"); document.body.appendChild(view);
  const root = createRoot(view);
  act(() => root.render(<LargePasteStrip pastes={[paste]} onRemove={() => {}} />));
  expect(view.textContent).toContain(paste.label);
  act(() => setWebLocaleForTest("ko"));
  const label = ko["composer.pastedTextOther"].replace("{size}", "3 B").replace("{count}", "2");
  expect(view.textContent).toContain(label);
  expect(view.querySelector("button")?.getAttribute("aria-label")).toBe(ko["composer.preview"].replace("{label}", label));
  act(() => root.unmount()); view.remove();
});

function pressEscape(target: Element, init: KeyboardEventInit = {}): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true, cancelable: true, ...init });
  act(() => { target.dispatchEvent(event); });
  return event;
}

it("PR-037: Escape inside the strip collapses an open preview and returns focus to its chip, and only then owns the key", () => {
  setWebLocaleForTest("en");
  const paste = createLargePasteChip("line one\nline two", { id: "p1" });
  const view = document.createElement("div"); document.body.appendChild(view);
  const root = createRoot(view);
  act(() => root.render(<LargePasteStrip pastes={[paste]} onRemove={() => {}} onExpandInline={() => {}} />));
  const toggle = view.querySelector<HTMLButtonElement>('[data-large-paste-chip="p1"] button[aria-expanded]')!;

  // Nothing open: Escape is not the strip's (the composer's own Escape, such as stopping a turn, still gets it).
  expect(pressEscape(toggle).defaultPrevented).toBe(false);

  act(() => toggle.click());
  const copy = view.querySelector<HTMLButtonElement>('[data-large-paste-copy="p1"]')!;
  copy.focus();
  // A chord is not a plain Escape.
  expect(pressEscape(copy, { shiftKey: true }).defaultPrevented).toBe(false);
  expect(view.querySelector('[data-large-paste-preview="p1"]')).not.toBeNull();

  const consumed = pressEscape(copy);
  expect(consumed.defaultPrevented).toBe(true);
  expect(view.querySelector('[data-large-paste-preview="p1"]')).toBeNull();
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  expect(document.activeElement).toBe(toggle);
  act(() => root.unmount()); view.remove();
});

it("PR-037: every control in the strip and the open preview text take keyboard focus with a visible ring", () => {
  setWebLocaleForTest("en");
  const paste = createLargePasteChip("alpha\nbeta", { id: "p2" });
  const view = document.createElement("div"); document.body.appendChild(view);
  const root = createRoot(view);
  act(() => root.render(
    <LargePasteStrip
      pastes={[paste]}
      uploadItems={[{ id: "u2", pasteChipId: "p2", status: "failed", retryable: true, reason: "offline" } as never]}
      onRemove={() => {}}
      onExpandInline={() => {}}
      onRetryUpload={() => {}}
    />,
  ));
  act(() => view.querySelector<HTMLButtonElement>('[data-large-paste-chip="p2"] button[aria-expanded]')!.click());
  const controls = [...view.querySelectorAll<HTMLElement>("button")];
  expect(controls.map((el) => el.dataset.largePasteRetry ?? el.dataset.largePasteInline ?? el.dataset.largePasteRemove ?? el.dataset.largePasteCopy ?? "toggle"))
    .toEqual(expect.arrayContaining(["toggle", "p2"]));
  expect(controls.length).toBeGreaterThanOrEqual(5);
  for (const control of controls) expect(control.className, control.outerHTML).toMatch(/focus-visible:ring-1/u);
  const previewText = view.querySelector<HTMLElement>('[data-large-paste-preview="p2"] pre')!;
  expect(previewText.tabIndex).toBe(0);
  expect(previewText.getAttribute("aria-label")).toBe(paste.fileName || "pasted-text.txt");
  expect(previewText.className).toMatch(/focus-visible:ring-1/u);
  act(() => root.unmount()); view.remove();
});

it("PR-037 review: Escape stays with a dialog above, with focus outside the strip, during IME composition, and after the chip goes", () => {
  setWebLocaleForTest("en");
  const first = createLargePasteChip("one\ntwo", { id: "p3" });
  const second = createLargePasteChip("three\nfour", { id: "p4" });
  const editor = document.createElement("div"); editor.contentEditable = "true"; editor.tabIndex = 0;
  document.body.appendChild(editor);
  const view = document.createElement("div"); document.body.appendChild(view);
  const root = createRoot(view);
  const render = (pastes: ReturnType<typeof createLargePasteChip>[]) =>
    act(() => root.render(<LargePasteStrip pastes={pastes} onRemove={() => {}} />));
  render([first, second]);
  act(() => view.querySelector<HTMLButtonElement>('[data-large-paste-toggle="p3"]')!.click());
  const copy = view.querySelector<HTMLButtonElement>('[data-large-paste-copy="p3"]')!;

  // Focus in the composer editor, outside the strip: the editor's own Escape keeps the key.
  editor.focus();
  expect(pressEscape(editor).defaultPrevented).toBe(false);
  expect(view.querySelector('[data-large-paste-preview="p3"]')).not.toBeNull();

  // An IME composition ends first; the strip does not answer that press.
  copy.focus();
  expect(pressEscape(copy, { isComposing: true }).defaultPrevented).toBe(false);
  expect(view.querySelector('[data-large-paste-preview="p3"]')).not.toBeNull();

  // A dialog or menu open above the composer owns Escape (escape stack tiers 2-3).
  const dialog = document.createElement("div"); dialog.setAttribute("role", "dialog");
  document.body.appendChild(dialog);
  expect(pressEscape(copy).defaultPrevented).toBe(false);
  expect(view.querySelector('[data-large-paste-preview="p3"]')).not.toBeNull();
  dialog.remove();

  // The chip whose preview was open is removed (sent or deleted elsewhere): nothing stays open and Escape is free again.
  render([second]);
  expect(view.querySelector("[data-large-paste-preview]")).toBeNull();
  const secondToggle = view.querySelector<HTMLButtonElement>('[data-large-paste-toggle="p4"]')!;
  expect(pressEscape(secondToggle).defaultPrevented).toBe(false);
  act(() => root.unmount()); view.remove(); editor.remove();
});
