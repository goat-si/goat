// @vitest-environment jsdom
// The host names a usage window in finished English. A known name shows in the interface language, everything else stays.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";
import { UsageWindowBar } from "./providers/UsageSection.tsx";
import { localizeUsageWindowLabel } from "./usageWindowLabel.ts";

afterEach(() => setWebLocaleForTest(null));

it("translates the known part of a joined name and leaves an unknown name as the host sent it", async () => {
  await loadWebLocale("ko");
  expect(localizeUsageWindowLabel("Gemini Models · Weekly", "ko")).toBe("Gemini Models · 주간");
  expect(localizeUsageWindowLabel("Weekly · Fable 5.1", "ko")).toBe("주간 · Fable 5.1");
  expect(localizeUsageWindowLabel("Fortnightly bonus", "ko")).toBe("Fortnightly bonus");
});

it("names the bar in Korean, for the eye and for a screen reader", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => root.render(<UsageWindowBar named window={{ id: "five_hour", kind: "session", label: "5-hour", usedPercent: 34 }} now={0} stale={false} />));
  expect(host.textContent).toContain("5시간");
  expect(host.querySelector("[role=progressbar]")?.getAttribute("aria-label")).toContain("5시간");
  expect(host.innerHTML).not.toContain("5-hour");
  act(() => root.unmount());
});
