import { useEffect } from "react";
import { useWebLocale, webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import { describedMachineKind } from "../i18n/machine.ts";

// The list of every desktop string (DESKTOP_TEXT_EN) is its own chunk, fetched only when a desktop bridge takes the
// catalog, so the web entry does not carry it (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom).
const loadDesktopText = () => import("../../../desktop/src/i18n/desktopText.ts");

function desktopUiStrings(ids: readonly string[], locale: WebLocale): Record<string, string> {
  const strings: Record<string, string> = {};
  for (const id of ids) strings[id] = webT(`desktop.${id}` as WebTranslationKey, undefined, locale);
  // Windows and Linux keep GOAT in the system tray, not a menu bar.
  if (describedMachineKind() !== "mac") strings.residencyNotice = webT("residency.firstCloseNoticeTray", undefined, locale);
  return strings;
}

/** Send a complete catalog after load; main independently validates the trusted renderer payload. */
export function useDesktopStrings(): void {
  const locale = useWebLocale();
  // oxlint-disable-next-line goat/react-effect-budget -- syncs the selected UI catalog to the native process
  useEffect(() => {
    if (!window.goat2Desktop?.setUiStrings) return;
    // A later language (or an unmount) supersedes this one, so a slow first fetch never sends a stale catalog last.
    let current = true;
    void loadDesktopText().then(
      ({ DESKTOP_TEXT_EN }) => {
        if (current) window.goat2Desktop?.setUiStrings?.({ locale, strings: desktopUiStrings(Object.keys(DESKTOP_TEXT_EN), locale) });
      },
      (error: unknown) => console.error("GOAT 2 desktop strings did not load", error),
    );
    return () => {
      current = false;
    };
  }, [locale]);
}
