// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { setWebLocaleForTest } from "../../../../i18n/index";
import { V1I18n } from "../i18n";
import { TokensCostView, type TokensCostViewProps } from "./TokensCostView";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("shows the token hero's own thread-count subtitle", () => {
  setWebLocaleForTest("en");
  const breakdown = { totalTokens: 12, totalCostUsd: null, categoryCostUsd: { input: 0, cacheRead: 0, cacheWrite: 0, output: 0, unsplit: 0 }, cacheHitRate: null, totalUncachedInputTokens: 0, totalCachedInputTokens: 0, totalOutputTokens: 0, threadCount: 2, models: [], providers: [], topThreads: [] } as unknown as TokensCostViewProps["breakdown"];
  const view = document.createElement("div"); document.body.appendChild(view); const root = createRoot(view);
  act(() => root.render(<V1I18n><TokensCostView breakdown={breakdown} metric="tokens" onMetricChange={() => {}} hiddenProviders={new Set()} onClearProviderFilters={() => {}} priceOverrides={{}} onSaveOverride={() => {}} onDeleteOverride={() => {}} onResetOverrides={() => {}} onOpenThread={() => {}} /></V1I18n>));
  expect(view.textContent).toContain("tokens across 2 threads");
  act(() => root.unmount()); view.remove();
});

it("shows the token hero subtitle in Korean", async () => {
  const { loadWebLocale } = await import("../../../../i18n/index");
  const ko = (await import("../../../../i18n/translations/ko.json")).default;
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const breakdown = { totalTokens: 12, totalCostUsd: null, categoryCostUsd: { input: 0, cacheRead: 0, cacheWrite: 0, output: 0, unsplit: 0 }, cacheHitRate: null, totalUncachedInputTokens: 0, totalCachedInputTokens: 0, totalOutputTokens: 0, threadCount: 2, models: [], providers: [], topThreads: [] } as unknown as TokensCostViewProps["breakdown"];
  const view = document.createElement("div"); document.body.appendChild(view); const root = createRoot(view);
  act(() => root.render(<V1I18n><TokensCostView breakdown={breakdown} metric="tokens" onMetricChange={() => {}} hiddenProviders={new Set()} onClearProviderFilters={() => {}} priceOverrides={{}} onSaveOverride={() => {}} onDeleteOverride={() => {}} onResetOverrides={() => {}} onOpenThread={() => {}} /></V1I18n>));
  expect(view.textContent).toContain(ko["usage.tokens.heroThreadOther"].replace("{count}", "2"));
  act(() => root.unmount()); view.remove();
});
