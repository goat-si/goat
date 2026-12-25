// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { QuotaWindowRow, type QuotaWindowRowProps } from "./QuotaWindowRow.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("shows remaining quota in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const el = document.createElement("div"); const root = createRoot(el);
  const item = { id: "1", label: "Daily", rawLabel: "Daily", remainingPercent: 50, paceRemainingPercent: null, pace: null, resetsAt: null, resetsIn: null, exhausted: false } as QuotaWindowRowProps["item"];
  act(() => root.render(<QuotaWindowRow driver="codex" item={item} now={0} timestampFormat="locale" />));
  const catalog: Record<string, string> = ko;
  expect(el.textContent).toContain(catalog["providers.usage.left"]?.replace("{percent}", "50"));
  act(() => root.unmount());
});

it("localizes the reset countdown as well as the remaining quota", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const el = document.createElement("div"); const root = createRoot(el);
  const item = { id: "2", label: "Daily", rawLabel: "Daily", remainingPercent: 50, paceRemainingPercent: null, pace: null, resetsAt: "2026-01-01T01:00:00Z", resetsIn: "resets in 1h 0m", exhausted: false } as QuotaWindowRowProps["item"];
  act(() => root.render(<QuotaWindowRow driver="codex" item={item} now={Date.parse("2026-01-01T00:00:00Z")} timestampFormat="locale" />));
  expect(el.textContent).toContain("후 초기화");
  expect(el.textContent).not.toContain("resets in");
  act(() => root.unmount());
});

it("names the window and counts down in one language", async () => {
  await loadWebLocale("de"); setWebLocaleForTest("de");
  const el = document.createElement("div"); const root = createRoot(el);
  const item = { id: "3", label: "Weekly", rawLabel: "Gemini Models · Weekly", remainingPercent: 50, paceRemainingPercent: null, pace: null, resetsAt: "2026-01-01T01:29:00Z", resetsIn: null, exhausted: false } as QuotaWindowRowProps["item"];
  act(() => root.render(<QuotaWindowRow driver="codex" item={item} now={Date.parse("2026-01-01T00:00:00Z")} timestampFormat="locale" />));
  expect(el.textContent).toContain("Wöchentlich");
  expect(el.textContent).toContain("1 Std. 29 Min.");
  expect(el.querySelector('[role="img"]')?.getAttribute("aria-label")).toContain("Gemini Models · Wöchentlich");
  act(() => root.unmount());
});
