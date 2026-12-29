import { ProviderDriverKind } from "@goat2/contracts";
import * as meta from "@goat2/client/provider-meta";

const providers: readonly meta.ProviderClientMeta[] = [
  { driverKind: "codex", label: "Codex", acpRegistryAgentIds: ["codex-acp"] },
  { driverKind: "claudeAgent", label: "Claude", acpRegistryAgentIds: ["claude-acp"] },
  meta.claudeCloudClient,
  meta.grokClient,
  meta.fxClient,
  meta.openCodeClient,
  { driverKind: "antigravity", label: "Antigravity", acpRegistryAgentIds: ["antigravity-acp"] },
  { driverKind: "aside", label: "Aside" },
  meta.museClient,
  meta.piClient,
  meta.omoClient,
  meta.mhcClient,
  meta.acpRegistryClient,
  meta.devinCloudClient,
];

export const providerClients = meta.makeProviderClientRegistry(
  providers.map((provider) => ({ ...provider, driverKind: ProviderDriverKind.make(provider.driverKind) })),
);
