import { useLayoutEffect } from "react";
import { setV1Location } from "../surfaces.ts";
import { SETTINGS_PROVIDERS_PATH } from "./SettingsMode.tsx";

/** Settings headings, search and hash navigation read this route. Restore Providers on unmount. */
export function useSettingsV1Location(pathname: string, hash?: string): void {
  // oxlint-disable-next-line goat/react-effect-budget -- sync the lifted v1 router location (an external store) and hash with the mounted Settings page
  useLayoutEffect(() => {
    setV1Location({ pathname, ...(hash ? { hash } : {}) });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, [pathname, hash]);
}
