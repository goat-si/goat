// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index";
import ko from "../../../../i18n/translations/ko.json";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("shows a host disconnect in Korean without changing the source error", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const view = document.createElement("div"); document.body.appendChild(view); const root = createRoot(view);
  act(() => root.render(<ComposerTriggerMenu open triggerKind="path" items={[]} highlightedIndex={-1} isLoading={false} emptyMessage="" errorText="Lost the connection to the host before it answered." onHighlightIndex={() => {}} onSelect={() => {}} onDismiss={() => {}} />));
  const catalog: Record<string, string> = ko;
  expect(document.querySelector('[role="status"]')?.textContent).toBe(catalog["hostError.disconnected"]);
  act(() => root.unmount()); view.remove();
});
