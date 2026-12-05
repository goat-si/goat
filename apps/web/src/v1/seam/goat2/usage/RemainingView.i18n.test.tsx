// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index.ts";
import ko from "../../../../i18n/translations/ko.json";
import { RemainingView } from "./RemainingView.tsx";
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("shows the reset filters action in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const el = document.createElement("div"); const root = createRoot(el);
  act(() => root.render(<RemainingView entries={[]} providersRefused={null} quotaView={{ sections: [], quiet: [] } as never} hasActiveFilter now={0} timestampFormat="locale" refreshing={false} onRefresh={() => {}} onClearProviderFilters={() => {}} />));
  expect(el.querySelector("button")?.textContent).toBe(ko["pulls.resetFilters"]);
  act(() => root.unmount());
});
