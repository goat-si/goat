// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { DESKTOP_TEXT_EN } from "../../../desktop/src/i18n/desktopText.ts";
import ko from "../i18n/translations/ko.json";
import ja from "../i18n/translations/ja.json";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { useDesktopStrings } from "./useDesktopStrings.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
function Bridge() { useDesktopStrings(); return null; }
afterEach(() => { setWebLocaleForTest(null); delete window.goat2Desktop; });
it("sends the entire native catalog at startup and on language changes", async () => {
  await loadWebLocale("ko");
  await loadWebLocale("ja");
  setWebLocaleForTest("ko");
  const send = vi.fn();
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { setUiStrings: send } });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => root.render(<Bridge />));
  for (const [locale, catalog] of [["ko", ko], ["ja", ja]] as const) {
    if (locale === "ja") await act(async () => setWebLocaleForTest("ja"));
    const payload = send.mock.lastCall?.[0] as { locale: string; strings: Record<string, string> };
    expect(payload.locale).toBe(locale);
    for (const id of Object.keys(DESKTOP_TEXT_EN)) {
      const key = `desktop.${id}`;
      const expected = (catalog as Record<string, string>)[key];
      expect(expected, key).toBeTypeOf("string");
      expect(payload.strings[id], key).toBe(expected);
    }
  }
  await act(async () => root.unmount());
  host.remove();
});
