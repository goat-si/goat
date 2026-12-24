// @vitest-environment jsdom
// main.tsx waits for the start language before its first render. Once that wait is over every text is there at once: the
// catalog with the words of pages that load later (Settings, Fleet, the terminal drawer), and the readers of finished
// English sentences. e2e/start-language.spec.ts proves the frames in a real page.
import { afterEach, expect, it, vi } from "vitest";

/** The modules as a page that just started has them: no catalog but English, and no sentence readers yet. */
async function coldPage(language: "en" | "ko") {
  vi.resetModules();
  const settings = await import("../hooks/useSettings.ts");
  settings.__setClientSettingsForTests({ ...settings.getClientSettings(), language });
  document.documentElement.lang = language;
  const [i18n, readers, { localizeWorkLabel }, { preloadStartLanguage }] = await Promise.all([
    import("./index.ts"), import("./englishReaders.ts"), import("./workLabels.ts"), import("./startLanguage.ts"),
  ]);
  return { ...i18n, ...readers, localizeWorkLabel, preloadStartLanguage };
}

afterEach(() => {
  vi.useRealTimers();
  vi.doUnmock("gt-react");
  vi.doUnmock("./initializeI18n");
  document.documentElement.lang = "en";
  localStorage.clear();
});

it("waits for nothing in English", async () => {
  const page = await coldPage("en");
  expect(page.preloadStartLanguage()).toBeNull();
});

it("has the words of every page and the sentence readers when the wait for Korean ends, and stays English until then", async () => {
  const page = await coldPage("ko");
  let arrive = () => {};
  const held = new Promise<void>((resolve) => { arrive = resolve; });
  page.setWebLocaleLoaderForTest("ko", async () => { await held; return import("./translations/ko.ts"); });
  const loaded = page.preloadStartLanguage();
  expect(loaded).not.toBeNull();
  await vi.dynamicImportSettled();
  expect(page.getWebLocale()).toBe("en");
  arrive();
  await loaded;
  expect(page.getWebLocale()).toBe("ko");
  expect(page.englishReaders()).not.toBeNull();
  for (const text of [
    page.webT("settings.section.computerUse"),
    page.webT("settings.storage.worktreeCleanupFailed"),
    page.webT("fleet.recovery.copy"),
    page.webT("drawerView.closeTerminal"),
    page.localizeWorkLabel("Provider error"),
  ]) expect(text).toMatch(/[가-힣]/);
});

it("ends the wait when the words do not load, opens in English, and turns Korean when they arrive", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const page = await coldPage("ko");
  vi.useFakeTimers();
  let tries = 0;
  page.setWebLocaleLoaderForTest("ko", async () => {
    if (++tries === 1) throw new Error("chunk missing");
    return import("./translations/ko.ts");
  });
  await page.preloadStartLanguage();
  expect(page.webT("settings.section.computerUse")).toBe(page.englishWebText("settings.section.computerUse"));
  await vi.advanceTimersByTimeAsync(1_000);
  vi.useRealTimers();
  await vi.waitFor(() => expect(page.getWebLocale()).toBe("ko"));
  expect(tries).toBe(2);
  expect(page.webT("settings.section.computerUse")).toMatch(/[가-힣]/);
});

it("asks for the lifted words again on its own when they did not load", async () => {
  vi.resetModules();
  let tries = 0;
  // GT answers a failed load with an empty catalog.
  vi.doMock("gt-react", () => ({ getTranslationsSnapshot: async () => ({ ko: ++tries === 1 ? {} : { hash: "설정" } }) }));
  vi.doMock("./initializeI18n", () => ({ initializeI18n: () => {} }));
  const settings = await import("../hooks/useSettings.ts");
  settings.__setClientSettingsForTests({ ...settings.getClientSettings(), language: "ko" });
  const runtime = await import("./runtime.ts");
  vi.useFakeTimers();
  runtime.startI18n();
  await runtime.whenLocaleReady();
  expect(runtime.getI18nSnapshot().translations.ko).toBeUndefined();
  let changes = 0;
  runtime.subscribeI18n(() => { changes++; });
  await vi.advanceTimersByTimeAsync(1_000);
  expect(tries).toBe(2);
  expect(changes).toBe(1);
  expect(runtime.getI18nSnapshot().translations.ko).toEqual({ hash: "설정" });
  await vi.advanceTimersByTimeAsync(60_000);
  expect(tries).toBe(2);
});
