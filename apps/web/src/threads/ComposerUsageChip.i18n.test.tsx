// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index";
import koJson from "../i18n/translations/ko.json";
import { ComposerUsageChip } from "./StatusBanners";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("localizes the exhausted quota label", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const view = document.createElement("div"); document.body.appendChild(view); const root = createRoot(view);
  const usage = { state: "value" as const, stale: false, checkedAt: "2026-12-05T00:00:00Z", label: "Codex", kind: "session" as const, remainingPercent: 0, low: true, exhausted: true, resetsAt: null };
  act(() => root.render(<ComposerUsageChip usage={usage} />));
  const catalog: Record<string, string> = koJson;
  expect(view.querySelector("button")?.textContent).toBe(catalog["composer.quotaReached"]);
  act(() => root.unmount()); view.remove();
});
