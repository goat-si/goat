import { evaluateMobileOfflineHubRecovery, isSleepProneMachine } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
import { useEffect, useState, useSyncExternalStore } from "react";
import { Pressable, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { mobileOneHopDemand } from "../../connection/one-hop-demand-instance";
import { useSafeGT } from "../../i18n/safeGT";
import {
  QUIET_RESUME_MS,
  standbyHubRecovery,
  standbyHubRecoveryDetail,
} from "../home/workspace-connection-status";

export interface OfflineHubBannerEnvironment {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly connectionState: string;
  readonly isEnabled: boolean;
  readonly machineKind?: string | null;
  readonly serverUpdateRequired?: boolean;
}

export interface OfflineHubRecoveryBannerProps {
  readonly catalogReady: boolean;
  readonly environments: ReadonlyArray<OfflineHubBannerEnvironment>;
  readonly preferredHubId: EnvironmentId | null;
  readonly onSwitchToMachine?: (environmentId: EnvironmentId) => void;
  readonly onPromoteToHub: (environmentId: EnvironmentId) => Promise<void>;
  readonly onRetryHub?: (environmentId: EnvironmentId) => void;
  readonly onManageMachines?: () => void;
  /** Skip the 5s quiet delay when rendered on an explicit Machines settings screen. */
  readonly immediate?: boolean;
}

/**
 * Honest offline-Hub recovery banner for Mobile.
 * Gated on `catalogReady` AND `QUIET_RESUME_MS` (5s) on main workspace screens (unless failover is
 * already active at >= 10s), so cold boot and brief reconnects never flicker.
 */
export function OfflineHubRecoveryBanner(props: OfflineHubRecoveryBannerProps) {
  const gt = useSafeGT();
  const [busy, setBusy] = useState(false);
  const hubFailover = useSyncExternalStore(
    mobileOneHopDemand.subscribe,
    mobileOneHopDemand.hubFailover,
    mobileOneHopDemand.hubFailover,
  );

  const recovery = evaluateMobileOfflineHubRecovery({
    catalogReady: props.catalogReady,
    environments: props.environments.map((env) => ({
      environmentId: String(env.environmentId),
      label: env.label,
      connectionState: env.connectionState,
      isEnabled: env.isEnabled,
      machineKind: env.machineKind,
      serverUpdateRequired: env.serverUpdateRequired,
    })),
    preferredHubId: props.preferredHubId !== null ? String(props.preferredHubId) : null,
    activeHubId: hubFailover.activeHubId !== null ? String(hubFailover.activeHubId) : null,
    failedOver: hubFailover.failedOver,
  });

  const active = recovery.kind !== "none";
  const skipDelay = props.immediate === true || recovery.kind === "failed_over_to_standby";
  const [delayElapsed, setDelayElapsed] = useState(skipDelay);

  useEffect(() => {
    if (!active) {
      setDelayElapsed(false);
      return;
    }
    if (skipDelay) {
      setDelayElapsed(true);
      return;
    }
    setDelayElapsed(false);
    const timer = setTimeout(() => setDelayElapsed(true), QUIET_RESUME_MS);
    return () => clearTimeout(timer);
  }, [active, skipDelay, recovery.kind, recovery.offlineHubId]);

  if (!active || !delayElapsed) return null;

  const standby = recovery.recommendedStandby;
  const standbyId = standby ? (standby.environmentId as EnvironmentId) : null;
  const offlineHubId = recovery.offlineHubId ? (recovery.offlineHubId as EnvironmentId) : null;
  const offlineLabel = recovery.offlineHubLabel ?? gt("Hub");
  const onStandby = recovery.kind === "failed_over_to_standby" && standby !== null;

  const confirmPromote = () => {
    if (standby === null || standbyId === null || busy) return;
    const sleepProne = isSleepProneMachine(standby.label, standby.machineKind);
    const baseBody = gt(
      "Make {target} your primary Hub? {current} stays saved on this phone and will reconnect automatically when it returns.",
      { target: standby.label, current: offlineLabel },
    );
    const warning = sleepProne
      ? `\n\n${gt("Laptops sleep when closed. Hub works best on an always-on machine like a Mac Studio, Mac mini, or Linux server.")}`
      : "";
    Dialog.alert(
      gt("Set {name} as Hub?", { name: standby.label }),
      `${baseBody}${warning}`,
      [
        { text: gt("Cancel"), style: "cancel" },
        {
          text: gt("Set as Hub"),
          onPress: () => {
            setBusy(true);
            void props.onPromoteToHub(standbyId).finally(() => setBusy(false));
          },
        },
      ],
    );
  };

  const title = onStandby
    ? gt("Connected through standby Hub {standby}", { standby: standby.label })
    : gt("Hub ({offline}) is offline", { offline: offlineLabel });

  const preferredHub = props.environments.find((env) => env.environmentId === offlineHubId);
  const detail = onStandby
    ? standbyHubRecoveryDetail(
        gt,
        offlineLabel,
        standbyHubRecovery(
          preferredHub?.connectionState ?? null,
          offlineHubId !== null && hubFailover.failbackProbeId === offlineHubId,
        ),
      )
    : standby !== null
      ? gt("Switch to {standby} now or promote it as your primary Hub.", {
          standby: standby.label,
        })
      : gt("Bring it back online or manage your saved machines.");

  return (
    <View
      testID="offline-hub-recovery-banner"
      accessibilityRole={onStandby ? undefined : "alert"}
      accessibilityLiveRegion="polite"
      className="mx-4 my-2 gap-2.5 rounded-2xl border border-border bg-grouped-card p-3.5"
    >
      <View className="flex-row items-start gap-2.5">
        <View
          className={`mt-1.5 size-2 rounded-full ${onStandby ? "bg-foreground-muted" : "bg-attention"}`}
        />
        <View className="min-w-0 flex-1 gap-0.5">
          <Text className="font-goat-semibold text-sm text-foreground">{title}</Text>
          <Text className="text-xs leading-snug text-foreground-muted">{detail}</Text>
        </View>
      </View>

      <View className="flex-row flex-wrap items-center gap-2">
        {standby !== null && standbyId !== null ? (
          <>
            {props.onSwitchToMachine && recovery.kind === "hub_offline_standby_available" ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Use {name}", { name: standby.label })}
                onPress={() => props.onSwitchToMachine?.(standbyId)}
                className="min-h-11 items-center justify-center rounded-full bg-secondary px-4 active:opacity-70"
              >
                <Text className="font-goat-medium text-xs text-secondary-foreground">
                  {gt("Use {name}", { name: standby.label })}
                </Text>
              </Pressable>
            ) : null}
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Set {name} as Hub", { name: standby.label })}
              disabled={busy}
              onPress={confirmPromote}
              className="min-h-11 items-center justify-center rounded-full bg-foreground px-4 active:opacity-70"
            >
              <Text className="font-goat-semibold text-xs text-screen">
                {gt("Set {name} as Hub", { name: standby.label })}
              </Text>
            </Pressable>
          </>
        ) : (
          <>
            {props.onRetryHub && offlineHubId !== null ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Retry")}
                onPress={() => props.onRetryHub?.(offlineHubId)}
                className="min-h-11 items-center justify-center rounded-full bg-foreground px-4 active:opacity-70"
              >
                <Text className="font-goat-semibold text-xs text-screen">{gt("Retry")}</Text>
              </Pressable>
            ) : null}
            {props.onManageMachines ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Manage machines")}
                onPress={props.onManageMachines}
                className="min-h-11 items-center justify-center rounded-full bg-secondary px-4 active:opacity-70"
              >
                <Text className="font-goat-medium text-xs text-secondary-foreground">
                  {gt("Manage machines")}
                </Text>
              </Pressable>
            ) : null}
          </>
        )}
      </View>
    </View>
  );
}
