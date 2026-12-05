// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index.ts";
import ko from "../../../../i18n/translations/ko.json";
import { V1I18n } from "../i18n.tsx";
import { ModelPricesDialog } from "./ModelPricesDialog.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { setWebLocaleForTest(null); document.body.innerHTML = ""; });
it("shows the reset action in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  act(() => root.render(<V1I18n><ModelPricesDialog open onOpenChange={() => {}} initialModel={null} overrides={{}} suggestedModels={[]} onSave={() => {}} onDelete={() => {}} onResetAll={() => {}} /></V1I18n>));
  expect(document.body.textContent).toContain(ko["settings.projects.reset"]);
  act(() => root.unmount());
});
