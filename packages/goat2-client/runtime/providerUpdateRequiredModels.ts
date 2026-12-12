import { PROVIDER_DISPLAY_NAMES, type ServerProvider } from "@goat2/contracts";
import {
  formatProviderUpdateRequiredNotice as formatNotice,
  providerUpdateChannelLags,
} from "@goat2/client/provider-update-required-models";

// Moved to @goat2/client (Cut 3D); v1 binds the contract's provider display names.
export { providerUpdateChannelLags };

export function formatProviderUpdateRequiredNotice(
  provider: Pick<ServerProvider, "driver" | "updateRequiredModels" | "versionAdvisory">,
  searchQuery = "",
): string | null {
  return formatNotice(provider, searchQuery, PROVIDER_DISPLAY_NAMES);
}
