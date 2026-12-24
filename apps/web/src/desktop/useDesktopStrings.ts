import { useEffect } from "react";
import { useWebLocale } from "../i18n/index.ts";

const loadDesktopUiStrings = () => import("./desktopUiStrings.ts");

/** Send a complete catalog after load; main independently validates the trusted renderer payload. */
export function useDesktopStrings(): void {
  const locale = useWebLocale();
  // oxlint-disable-next-line goat/react-effect-budget -- syncs the selected UI catalog to the native process
  useEffect(() => {
    if (!window.goat2Desktop?.setUiStrings) return;
    // A later language (or an unmount) supersedes this one, so a slow first fetch never sends a stale catalog last.
    let current = true;
    void loadDesktopUiStrings().then(
      ({ desktopUiStrings }) => {
        if (current) window.goat2Desktop?.setUiStrings?.({ locale, strings: desktopUiStrings(locale) });
      },
      (error: unknown) => console.error("GOAT 2 desktop strings did not load", error),
    );
    return () => {
      current = false;
    };
  }, [locale]);
}
