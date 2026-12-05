// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index";
import koJson from "../../../../i18n/translations/ko.json";
import { ChartJsonCard } from "./ChartJsonCard";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("shows the chart loading state in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const view = document.createElement("div"); document.body.appendChild(view); const root = createRoot(view);
  act(() => root.render(<ChartJsonCard code="" isFinal={false} />));
  const catalog: Record<string, string> = koJson;
  expect(view.querySelector("[data-chart-skeleton]")?.textContent).toBe(catalog["chart.renderingDefault"]);
  act(() => root.unmount()); view.remove();
});
