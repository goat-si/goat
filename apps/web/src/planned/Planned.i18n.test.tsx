// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.json";
import { Planned } from "./Planned.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("shows the planned badge in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const el = document.createElement("div"); const root = createRoot(el);
  act(() => root.render(<Planned id="files-office" />));
  expect(el.textContent).toBe(ko["settings.account.plannedBadge"]);
  act(() => root.unmount());
});
