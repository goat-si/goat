// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index.ts";
import ko from "../../../../i18n/translations/ko.json";
import ja from "../../../../i18n/translations/ja.json";
import { UsageHeader } from "./UsageHeader.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it.each([["ko", ko], ["ja", ja]] as const)("shows usage heading in %s", async (locale, catalog) => {
  await loadWebLocale(locale); setWebLocaleForTest(locale);
  const el = document.createElement("div"); const root = createRoot(el);
  act(() => root.render(<UsageHeader loading={false} reportingCount={0} eligibleCount={0} totalTokens={0} threadCount={0} tab="remaining" onTabChange={() => {}} presentProviders={[]} hiddenProviders={new Set()} onToggleProvider={() => {}} onClearProviderFilters={() => {}} refreshing={false} onRefresh={() => {}} />));
  expect(el.querySelector("h1")?.textContent).toBe(catalog["nav.usage"]);
  act(() => root.unmount());
});
