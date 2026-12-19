// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { DESKTOP_TEXT_EN } from "../../../desktop/src/i18n/desktopText.ts";
import ko from "../i18n/translations/ko.ts";
import ja from "../i18n/translations/ja.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { machineVars } from "../i18n/machine.ts";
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
    // The list of desktop strings is its own chunk (useDesktopStrings.ts), so the send follows the render by a module load.
    await vi.waitFor(() => expect((send.mock.lastCall?.[0] as { locale?: string } | undefined)?.locale).toBe(locale));
    const payload = send.mock.lastCall?.[0] as { locale: string; strings: Record<string, string> };
    expect(payload.locale).toBe(locale);
    for (const id of Object.keys(DESKTOP_TEXT_EN)) {
      const key = `desktop.${id}`;
      const template = (catalog as Record<string, string>)[key];
      expect(template, key).toBeTypeOf("string");
      // The machine word is filled for this platform (no bridge platform here: the Mac wording) before it is sent.
      const expected = Object.entries(machineVars(locale, "mac")).reduce((text, [name, value]) => text.replaceAll(`{${name}}`, value), template ?? "");
      expect(payload.strings[id], key).toBe(expected);
    }
  }
  await act(async () => root.unmount());
  host.remove();
});

it("names the PC in the quit and update text a Windows app sends to its native menus", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const send = vi.fn();
  Object.defineProperty(window, "goat2Desktop", { configurable: true, value: { platform: "win32", setUiStrings: send } });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => root.render(<Bridge />));
  await vi.waitFor(() => expect(send).toHaveBeenCalled());
  const payload = send.mock.lastCall?.[0] as { strings: Record<string, string> };
  expect(payload.strings.quitCountOne).toBe("이 PC에서 실행 중인 스레드 {count}개가 중단돼요");
  expect(payload.strings.quitUnknown).not.toMatch(/Mac/);
  // Windows keeps a hidden GOAT in the system tray (P2-I18N-01).
  expect(payload.strings.residencyNotice).toBe("GOAT가 시스템 트레이에서 계속 실행 중이에요 · 설정에서 변경");
  await act(async () => root.unmount());
  host.remove();
});
