// @vitest-environment jsdom
// The workspace and branch labels under the composer and on the details card stayed English in every other language: they
// were made while the language's catalog was still loading, and React Compiler kept that first answer (it memoizes a call
// on its arguments, and the language was not one). Listed in vitest.config.ts COMPILED_UNIT_TESTS, as the app ships.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, resetWebCatalogsForTest, setWebLocaleForTest } from "../i18n/index.ts";
import de from "../i18n/translations/de.ts";
import ko from "../i18n/translations/ko.ts";
import { V1Boundary } from "../V1Boundary";
import { BranchToolbarEnvModeSelector } from "./BranchToolbarEnvModeSelector";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(async () => {
  await act(async () => setWebLocaleForTest(null));
  document.body.innerHTML = "";
});

it("follows a language whose catalog arrives after the first render, and a later change", async () => {
  Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) });
  resetWebCatalogsForTest();
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  try {
    act(() => root.render(<V1Boundary>
      <BranchToolbarEnvModeSelector envLocked effectiveEnvMode="local" activeWorktreePath={null} onEnvModeChange={() => {}} />
    </V1Boundary>));
    const label = () => node.querySelector("[data-composer-context-control]")?.textContent;
    expect(label()).toBe("Local");
    await act(async () => { setWebLocaleForTest("ko"); await loadWebLocale("ko"); });
    expect(label()).toBe(ko["details.local"]);
    await act(async () => { setWebLocaleForTest("de"); await loadWebLocale("de"); });
    expect(label()).toBe(de["details.local"]);
  } finally {
    act(() => root.unmount());
  }
});
