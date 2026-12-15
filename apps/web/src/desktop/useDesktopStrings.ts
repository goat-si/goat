import { useEffect } from "react";
import { DESKTOP_TEXT_EN, type DesktopTextId } from "../../../desktop/src/i18n/desktopText.ts";
import { useWebLocale, webT, type WebTranslationKey } from "../i18n/index.ts";
import { describedMachineKind } from "../i18n/machine.ts";

/** Send a complete catalog after load; main independently validates the trusted renderer payload. */
export function useDesktopStrings(): void {
  const locale = useWebLocale();
  // oxlint-disable-next-line goat/react-effect-budget -- syncs the selected UI catalog to the native process
  useEffect(() => {
    const strings: Record<string, string> = {};
    for (const id of Object.keys(DESKTOP_TEXT_EN) as DesktopTextId[]) {
      strings[id] = webT(`desktop.${id}` as WebTranslationKey, undefined, locale);
    }
    // Windows and Linux keep GOAT in the system tray, not a menu bar.
    if (describedMachineKind() !== "mac") strings.residencyNotice = webT("residency.firstCloseNoticeTray", undefined, locale);
    window.goat2Desktop?.setUiStrings?.({ locale, strings });
  }, [locale]);
}
