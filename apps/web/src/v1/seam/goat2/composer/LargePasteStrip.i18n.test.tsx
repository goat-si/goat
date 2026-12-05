// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index";
import ko from "../../../../i18n/translations/ko.json";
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
