// Seam (G20) for v1 apps/web/src/hooks/useSshWorkspaceFetchBack.ts @916b5ccc1b2:
// SSH workspace fetch-back is not available in GOAT 2 yet.
import type { ScopedThreadRef } from "@goat2/contracts";
import { webT } from "../../../i18n/index.ts";

export function useSshWorkspaceFetchBack(_threadRef: ScopedThreadRef | null) {
  return {
    visible: false,
    disabled: true,
    pending: false,
    label: webT("sourceControl.fetchBackToLocal"),
    disabledReason: null as string | null,
    target: null,
    run: async (): Promise<void> => {},
  };
}
