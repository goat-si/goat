// The native strings of the desktop app in one language. Fetched by useDesktopStrings.ts only when a desktop bridge takes the
// catalog, so neither this module nor the strings only a native window shows are part of the web entry.
import "../i18n/groups/desktopSandbox.ts";
import { webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import { describedMachineKind } from "../i18n/machine.ts";

/** Sends every string of the desktop list (DESKTOP_TEXT_EN) in this language to the native process. */
export function sendDesktopUiStrings(list: Readonly<Record<string, string>>, locale: WebLocale): void {
  const strings: Record<string, string> = {};
  for (const id of Object.keys(list)) strings[id] = webT(`desktop.${id}` as WebTranslationKey, undefined, locale);
  // Windows and Linux keep GOAT in the system tray, not a menu bar.
  if (describedMachineKind() !== "mac") strings.residencyNotice = webT("residency.firstCloseNoticeTray", undefined, locale);
  window.goat2Desktop?.setUiStrings?.({ locale, strings });
}
