import { ProviderSubagentBar } from "../../../components/chat/ProviderSubagentBar";
import { deriveProviderInstanceEntries } from "../../../providerInstances";
import { toServerProvider } from "../providerPort";
import type { V1ProviderSubagentRowProps } from "../surfaces.types";

export function V1ProviderSubagentRow(props: V1ProviderSubagentRowProps) {
  const provider = props.provider === null ? null : deriveProviderInstanceEntries([toServerProvider(props.provider)])[0] ?? null;
  return <ProviderSubagentBar {...props} provider={provider} />;
}
