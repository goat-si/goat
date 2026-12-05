// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index.ts";
import ko from "../../../../i18n/translations/ko.json";
import { V1I18n } from "../i18n.tsx";
import { TokensCostView, type TokensCostViewProps } from "./TokensCostView.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("shows the cost metric in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const el = document.createElement("div"); const root = createRoot(el);
  const breakdown = { totalTokens: 0, totalCostUsd: null, categoryCostUsd: { input: 0, cacheRead: 0, cacheWrite: 0, output: 0, unsplit: 0 }, cacheHitRate: null, totalUncachedInputTokens: 0, totalCachedInputTokens: 0, totalOutputTokens: 0, threadCount: 0, models: [], providers: [], topThreads: [] } as unknown as TokensCostViewProps["breakdown"];
  act(() => root.render(<V1I18n><TokensCostView breakdown={breakdown} metric="tokens" onMetricChange={() => {}} hiddenProviders={new Set()} onClearProviderFilters={() => {}} priceOverrides={{}} onSaveOverride={() => {}} onDeleteOverride={() => {}} onResetOverrides={() => {}} onOpenThread={() => {}} /></V1I18n>));
  expect(el.textContent).toContain(ko["context.cost"]);
  act(() => root.unmount());
});
