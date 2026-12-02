import type { ReactNode } from "react";
import { V1WorktreeSettingsSection } from "@v1/surfaces/settings";

/** Mount inside a HostProvider on the machine's Storage settings page.
 * Renders once the host settings feed is live.
 * The section owns its v1 styling boundary and saves to the connected host. */
export function WorktreeSettingsSection({ leadingRow }: { readonly leadingRow?: ReactNode } = {}) {
  return <V1WorktreeSettingsSection leadingRow={leadingRow} />;
}
