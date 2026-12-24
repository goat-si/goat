// The native strings of the desktop app in one language. useDesktopStrings.ts fetches this module, with the list of every
// desktop string (DESKTOP_TEXT_EN), only when a desktop bridge takes the catalog, so the web entry does not carry it
// (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom).
import { DESKTOP_TEXT_EN } from "@goat2/desktop/i18n/desktopText";
import "../i18n/groups/desktopSandbox.ts";
import { webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import { describedMachineKind } from "../i18n/machine.ts";

export function desktopUiStrings(locale: WebLocale): Record<string, string> {
  const strings: Record<string, string> = {};
  for (const id of Object.keys(DESKTOP_TEXT_EN)) strings[id] = webT(`desktop.${id}` as WebTranslationKey, undefined, locale);
  // Windows and Linux keep GOAT in the system tray, not a menu bar.
  if (describedMachineKind() !== "mac") strings.residencyNotice = webT("residency.firstCloseNoticeTray", undefined, locale);
  return strings;
}
