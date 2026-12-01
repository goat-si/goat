import { V1WorktreeSettingsSection } from "@v1/surfaces";

/** Mount inside a HostProvider on the machine's Storage settings page.
 * Renders once the host settings feed is live.
 * The section owns its v1 styling boundary and saves to the connected host. */
export function WorktreeSettingsSection() {
  return <V1WorktreeSettingsSection />;
}
