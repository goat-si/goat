// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { demoWorld } from "../../../../host/demoWorld";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index";
import { useThreadStatusLineNode } from "./ThreadStatusLineBanner";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let view: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(async () => { await loadWebLocale("ko"); setWebLocaleForTest("ko"); vi.useFakeTimers(); vi.setSystemTime(new Date("2026-12-05T12:00:00Z")); view = document.createElement("div"); document.body.appendChild(view); root = createRoot(view); });
afterEach(() => { act(() => root.unmount()); view.remove(); vi.useRealTimers(); setWebLocaleForTest(null); });
const base = Object.values(demoWorld().threads)[0]!.card;
function Banner({ mode, settledAt = "2026-12-05T11:58:00Z" }: { mode: "settled" | "snoozed"; settledAt?: string }) {
  const card = mode === "settled" ? { ...base, settledOverride: "settled" as const, settledAt } : { ...base, settledOverride: "active" as const, snoozedUntil: "2026-12-05T14:00:00Z" };
  return <>{useThreadStatusLineNode({ card, client: null })}</>;
}
it("shows the settled relative time in Korean", () => {
  act(() => root.render(<Banner mode="settled" />));
  expect(view.textContent).toContain(new Intl.RelativeTimeFormat("ko", { style: "short", numeric: "auto" }).format(-2, "minute"));
});
it("shows the snooze duration in Korean", () => {
  act(() => root.render(<Banner mode="snoozed" />));
  expect(view.textContent).toContain(new Intl.NumberFormat("ko", { style: "unit", unit: "hour", unitDisplay: "narrow" }).format(2));
});

it("keeps a one-day settled duration numeric", () => {
  setWebLocaleForTest("en");
  act(() => root.render(<Banner mode="settled" settledAt="2026-12-04T00:00:00Z" />));
  expect(view.textContent).toContain(new Intl.RelativeTimeFormat("en", { style: "narrow", numeric: "always" }).format(-1, "day"));
});
