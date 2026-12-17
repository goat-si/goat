import { isProviderDriverKind } from "@goat2/contracts";
import {
  acpRegistryClient, makeProviderClientRegistry, cursorClient, cursorCloudClient,
  devinCloudClient, claudeCloudClient, fxClient, grokClient, museClient,
  openCodeClient, piClient, omoClient, mhcClient, type ProviderClientMeta,
} from "@goat2/client/provider-meta";

const providerClients = makeProviderClientRegistry<ProviderClientMeta>([
  cursorClient,
  cursorCloudClient,
  claudeCloudClient,
  grokClient,
  fxClient,
  museClient,
  openCodeClient,
  piClient,
  omoClient,
  mhcClient,
  acpRegistryClient,
  devinCloudClient,
]);

export function getProviderClient(driver: string | null | undefined) {
  return isProviderDriverKind(driver) ? providerClients.get(driver) : undefined;
}
