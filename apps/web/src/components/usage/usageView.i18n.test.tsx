// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { ProviderDriverKind } from "@goat2/contracts";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import ko from "../../i18n/translations/ko.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { LimitWindows, PaceIcon, ResetCredits, resetCreditsSummary, ZeroSpendCap } from "./UsageLimits";
import { UsageLimitsPooled } from "./UsageLimitsPooled";
import { UsageProviderChart } from "./UsageProviderChart";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const NOW = Date.parse("2026-01-01T00:00:00Z");
const codex = ProviderDriverKind.make("codex");
const weekly = { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 40, windowDurationMins: 10_080, resetsAt: "2026-01-01T01:00:00Z" } as never;
let host: HTMLDivElement;
let root: Root;
beforeEach(async () => {
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  setWebLocaleForTest(null);
});
async function shown(node: ReactNode): Promise<string> {
  await act(async () => root.render(<V1Boundary>{node}</V1Boundary>));
  return [host.textContent, ...[...host.querySelectorAll("[aria-label]")].map((element) => element.getAttribute("aria-label"))].join("\n");
}

it("shows a limit window, its countdown and its pace in Korean, and the same English as before", async () => {
  const windows = <LimitWindows driver={codex} windows={[weekly]} now={NOW} />;
  const korean = await shown(windows);
  expect(korean).toContain("60% 남음");
  expect(korean).toContain("후 초기화");
  expect(korean).not.toMatch(/left|resets in/u);
  act(() => setWebLocaleForTest("en"));
  const bar = host.querySelector('[role="img"][tabindex="0"]')?.getAttribute("aria-label");
  expect(bar).toMatch(/^Weekly: 60% left, \d+% of the window left, resets in 1h 0m$/u);
  setWebLocaleForTest("ko");
  expect(await shown(<PaceIcon pace="ahead" />)).toContain(ko["usageView.paceAhead"]);
  expect(await shown(<ZeroSpendCap />)).toContain(ko["usageView.zeroCap"]);
});

it("shows reset credits, the empty limits page and the chart table in Korean", async () => {
  const credits = { availableCount: 2, nextExpiresAt: "2026-01-01T01:00:00Z" } as never;
  expect(resetCreditsSummary(credits, NOW)).toContain("초기화 크레딧 2개 보유");
  setWebLocaleForTest("en");
  expect(resetCreditsSummary(credits, NOW)).toBe("2 reset credits banked · next expires in 1h 0m");
  expect(resetCreditsSummary(credits, NOW, true)).toBe("2 banked · expires in 1h 0m");
  setWebLocaleForTest("ko");
  await shown(<ResetCredits environmentId={GOAT2_ENVIRONMENT_ID} input={{ instanceId: "codex" } as never} credits={credits} now={NOW} />);
  expect(await shown(<UsageLimitsPooled presentations={new Map()} now={NOW} />)).toContain(ko["usageView.noProvider"]);
  const chart = await shown(
    <UsageProviderChart providers={["codex", "claude"]} days={["2026-01-01"]} daily={[]} hours={[]} hourly={[]} metric="tokens" referenceTime={undefined} resolution="day" timeZone="UTC" hour12={false} />,
  );
  expect(chart).toContain(ko["usageView.chartDailyTokens"]);
  expect(chart).toContain(ko["usage.tokens.totalColumn"]);
});

it("shows an account table with its status in Korean", async () => {
  const account = { instanceId: "codex", driver: codex, enabled: true, installed: true, status: "ready", checkedAt: "2026-01-01T00:00:00Z", models: [], auth: { status: "authenticated", email: "a@example.com" }, usageLimits: { checkedAt: "2026-01-01T00:00:00Z", source: "test", windows: [weekly] } };
  const presentations = new Map([[GOAT2_ENVIRONMENT_ID, { entry: { target: { label: "Studio" } }, serverConfig: { providers: [account] } }]]);
  const text = await shown(<UsageLimitsPooled presentations={presentations as never} now={NOW} />);
  expect(text).toContain(ko["usageView.account"]);
  expect(text).toContain(ko["usageView.statusReady"]);
  expect(text).toContain(ko["usageView.limitsAria"].replace("{provider}", "Codex"));
  expect(text).not.toMatch(/% left|Account|Status|Ready/u);
});
