import { useEffect } from "react";
import { useWebLocale } from "../i18n/index.ts";

// The list of every desktop string (DESKTOP_TEXT_EN) and their translation are their own chunks, fetched only when a desktop
// bridge takes the catalog, so the web entry does not carry them (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom).
const loadDesktopStrings = () => Promise.all([import("@goat2/desktop/i18n/desktopText"), import("./desktopUiStrings.ts")]);

/** Send a complete catalog after load; main independently validates the trusted renderer payload. */
export function useDesktopStrings(): void {
  const locale = useWebLocale();
  // oxlint-disable-next-line goat/react-effect-budget -- syncs the selected UI catalog to the native process
  useEffect(() => {
    if (!window.goat2Desktop?.setUiStrings) return;
    // A later language (or an unmount) supersedes this one, so a slow first fetch never sends a stale catalog last.
    let current = true;
    void loadDesktopStrings().then(
      ([{ DESKTOP_TEXT_EN }, { sendDesktopUiStrings }]) => {
        if (current) sendDesktopUiStrings(DESKTOP_TEXT_EN, locale);
      },
      (error: unknown) => console.error("GOAT 2 desktop strings did not load", error),
    );
    return () => {
      current = false;
    };
  }, [locale]);
}
