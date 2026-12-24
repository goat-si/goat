// @vitest-environment jsdom
// main.tsx waits for the start language before its first render. Once that wait is over every text is there at once: the
// catalog with the words of pages that load later (Settings, Fleet, the terminal drawer), and the readers of finished
// English sentences. e2e/start-language.spec.ts proves the frames in a real page.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { __setClientSettingsForTests, getClientSettings } from "../hooks/useSettings.ts";
import { getWebLocale, resetWebCatalogsForTest, setWebLocaleLoaderForTest, webT } from "./index.ts";
import { preloadStartLanguage } from "./startLanguage.ts";
import { localizeWorkLabel } from "./workLabels.ts";

const language = (value: "en" | "ko" | "system") => __setClientSettingsForTests({ ...getClientSettings(), language: value });

beforeEach(() => {
  resetWebCatalogsForTest();
  document.documentElement.lang = "ko";
});
afterEach(() => {
  setWebLocaleLoaderForTest("ko", null);
  document.documentElement.lang = "en";
  language("system");
});

it("waits for nothing in English", () => {
  language("en");
  expect(preloadStartLanguage()).toBeNull();
});

it("has the words of every page and the sentence readers when the wait for Korean ends, and no part of them before", async () => {
  let arrive = () => {};
  const held = new Promise<void>((resolve) => { arrive = resolve; });
  setWebLocaleLoaderForTest("ko", async () => { await held; return import("./translations/ko.ts"); });
  language("ko");
  const loaded = preloadStartLanguage();
  expect(loaded).not.toBeNull();
  await vi.dynamicImportSettled();
  // Still one language: the whole page stays English until everything is there.
  expect(getWebLocale()).toBe("en");
  arrive();
  await loaded;
  expect(getWebLocale()).toBe("ko");
  for (const text of [
    webT("settings.section.computerUse"),
    webT("settings.storage.worktreeCleanupFailed"),
    webT("fleet.recovery.copy"),
    webT("drawerView.closeTerminal"),
    localizeWorkLabel("Provider error"),
  ]) expect(text).toMatch(/[가-힣]/);
});
