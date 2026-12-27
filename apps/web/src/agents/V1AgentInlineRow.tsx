import type { V1ProviderSubagentRowProps } from "../surfaces.types";
import { ProviderInstanceIcon } from "../components/chat/ProviderInstanceIcon";
import { deriveProviderInstanceEntries } from "../providerInstances";
import { tryToServerProvider } from "../providerPort";
import { ProviderGlyph } from "@goat2/provider-icons";

export function V1AgentProviderIcon({ provider, driver }: {
  readonly provider: V1ProviderSubagentRowProps["provider"];
  readonly driver?: string | null;
}) {
  const decoded = provider ? tryToServerProvider(provider) : null;
  const entry = decoded ? deriveProviderInstanceEntries([decoded])[0] : null;
  if (!entry) return <span data-provider-fallback={driver ?? "unknown"}><ProviderGlyph driver={driver || "?"} size={16} /></span>;
  return (
    <ProviderInstanceIcon
      driverKind={entry.driverKind}
      displayName={entry.displayName}
      accentColor={entry.accentColor}
      acpRegistryAgentId={entry.acpRegistryAgentId}
      acpRegistryIconUrl={entry.acpRegistryIconUrl}
      showBadge={false}
      className="size-4 shrink-0"
      iconClassName="size-4"
    />
  );
}
