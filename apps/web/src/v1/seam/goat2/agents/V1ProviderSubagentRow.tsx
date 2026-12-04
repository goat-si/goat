import { ProviderSubagentBar } from "../../../components/chat/ProviderSubagentBar";
import { deriveProviderInstanceEntries } from "../../../providerInstances";
import { tryToServerProvider } from "../providerPort";
import type { V1ProviderSubagentRowProps } from "../surfaces.types";

export function V1ProviderSubagentRow(props: V1ProviderSubagentRowProps) {
  const decoded = props.provider === null ? null : tryToServerProvider(props.provider);
  const provider = decoded === null ? null : deriveProviderInstanceEntries([decoded])[0] ?? null;
  return <ProviderSubagentBar {...props} provider={provider} />;
}
