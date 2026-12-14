import {
  mapProviderUsageWindowToV1,
  type Goat2FleetUsageUpdate,
} from "@goat2/client-runtime/goat2/usage-ledger";
import { View } from "react-native";
import { ProviderIcon } from "../../components/ProviderIcon";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import type { UsagePeer } from "./usagePeers";
import { PROVIDER_LABEL, usageProviderKind, useProviderColors } from "./usageProviders";
import { maskedAccount, UsageQuotaRow } from "./UsageQuotaRow";

// Fleet readings have no local account actions. Keep each instance under the machine
// that reported it, even if another instance has the same account key or reset times.
export function UsagePeerLimits({
  peer,
  reading,
  now,
}: {
  readonly peer: UsagePeer;
  readonly reading: Goat2FleetUsageUpdate["machines"][number] | undefined;
  readonly now: number;
}) {
  const gt = useSafeGT();
  const colors = useProviderColors();
  const providers = Array.isArray(reading?.providers)
    ? reading.providers.filter((entry) => entry?.usage && entry.usage.providerInstanceId === entry.instanceId)
    : [];
  return (
    <View className="gap-3">
      <Text className="text-base font-goat-medium text-foreground">
        {peer.machine.name || peer.machine.nodeId}
      </Text>
      {!peer.online || !providers.length ? (
        <Text className="text-sm text-foreground-muted">
          {peer.online ? gt("No reading") : gt("Offline")}
        </Text>
      ) : null}
      {providers.map(({ driver, instanceId, usage }) => {
        const kind = usageProviderKind(driver);
        const windows = Array.isArray(usage.windows)
          ? usage.windows.map(mapProviderUsageWindowToV1).filter((window) => window !== null)
          : [];
        const stale = !peer.online || reading?.state !== "online" || usage.status !== undefined;
        return (
          <View key={instanceId} className="gap-3 rounded-xl bg-grouped-card p-4">
            <View className="flex-row flex-wrap items-center gap-2">
              <ProviderIcon provider={driver} size={18} />
              <Text className="text-sm font-goat-medium text-foreground">
                {kind ? PROVIDER_LABEL[kind] : driver}
              </Text>
              {usage.accountLabel ? (
                <Text className="text-xs text-foreground-muted">
                  {maskedAccount(usage.accountLabel)}
                </Text>
              ) : null}
            </View>
            {!windows.length || stale ? (
              <Text className="text-xs text-foreground-muted">
                {windows.length ? gt("Last known limits") : gt("No reading")}
              </Text>
            ) : null}
            {windows.map((window) => (
              <UsageQuotaRow
                key={window.id}
                label={window.label}
                window={window}
                now={now}
                color={colors[kind ?? "codex"]}
              />
            ))}
          </View>
        );
      })}
    </View>
  );
}
