// @vitest-environment jsdom
// The host names a usage window in finished English. A known name shows in the interface language, everything else stays.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { CURSOR_USAGE_WINDOWS } from "@goat2/shared/usageLimits";
import { loadWebLocale, setWebLocaleForTest, SUPPORTED_WEB_LOCALES } from "./i18n/index.ts";
import { UsageWindowBar } from "./providers/UsageSection.tsx";
import { localizeUsageWindowLabel } from "./usageWindowLabel.ts";

const KNOWN = ["Session", "5-hour", "5h", "Weekly", "Monthly", "Monthly spend", "Monthly credit limit", ...CURSOR_USAGE_WINDOWS.map((window) => window.label)];

afterEach(() => setWebLocaleForTest(null));

it("translates every window name the engines send, in every language", async () => {
  for (const locale of SUPPORTED_WEB_LOCALES) {
    await loadWebLocale(locale);
    for (const label of KNOWN) {
      const shown = localizeUsageWindowLabel(label, locale);
      if (locale === "en") expect(shown).toBe(label);
      // French writes "Session" as English does.
      else if (!(locale === "fr" && label === "Session")) expect(shown, locale + " " + label).not.toBe(label);
    }
  }
});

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
