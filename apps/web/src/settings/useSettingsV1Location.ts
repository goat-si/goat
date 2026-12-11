import { useLayoutEffect } from "react";
import { setV1Location } from "../surfaces.ts";
import { SETTINGS_PROVIDERS_PATH } from "./SettingsMode.tsx";

/**
 * Points the lifted v1 router seam at this Settings page while it is mounted (SettingsPageLead, search targets and
 * #hash scroll rows read their path from it), and back to the seam's default page, Providers, when it unmounts.
 */
export function useSettingsV1Location(pathname: string, hash?: string): void {
  // oxlint-disable-next-line goat/react-effect-budget -- sync the lifted v1 router location (an external store) and hash with the mounted Settings page
  useLayoutEffect(() => {
    setV1Location({ pathname, ...(hash ? { hash } : {}) });
    return () => setV1Location({ pathname: SETTINGS_PROVIDERS_PATH });
  }, [pathname, hash]);
}
