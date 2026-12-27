// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import ko from "../../i18n/translations/ko.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { PaceIcon, ResetCredits } from "./UsageLimits";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const NOW = Date.parse("2026-01-01T00:00:00Z");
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

it("shows the pace mark and the reset credits button in Korean", async () => {
  expect(await shown(<PaceIcon pace="ahead" />)).toContain(ko["usageView.paceAhead"]);
  const credits = { availableCount: 2, nextExpiresAt: "2026-01-01T01:00:00Z" } as never;
  const text = await shown(<ResetCredits environmentId={GOAT2_ENVIRONMENT_ID} input={{ instanceId: "codex" } as never} credits={credits} now={NOW} />);
  expect(text).toContain("초기화 크레딧 2개 보유");
  expect(text).not.toMatch(/reset credits|banked|expires/u);
  act(() => setWebLocaleForTest("en"));
  expect(host.textContent).toContain("2 reset credits banked · next expires in 1h 0m");
});
