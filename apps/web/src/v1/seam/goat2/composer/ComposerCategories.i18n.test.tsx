// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index";
import koJson from "../../../../i18n/translations/ko.json";
import { ComposerTriggerMenu } from "./ComposerTriggerMenu";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("shows mention category names and descriptions in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const view = document.createElement("div"); document.body.appendChild(view); const root = createRoot(view);
  act(() => root.render(<ComposerTriggerMenu open triggerKind="path" items={[{ id: "category:skill", kind: "category", category: "Categories", prefix: "@skill:", label: "Skills", description: "Browse all installed and built-in skills" }]} highlightedIndex={0} isLoading={false} emptyMessage="" onHighlightIndex={() => {}} onSelect={() => {}} onDismiss={() => {}} />));
  const catalog: Record<string, string> = koJson;
  expect(document.body.textContent).toContain(catalog["composer.groupSkills"]);
  expect(document.body.textContent).toContain(catalog["composer.categorySkillsDescription"]);
  act(() => root.unmount()); view.remove();
});
