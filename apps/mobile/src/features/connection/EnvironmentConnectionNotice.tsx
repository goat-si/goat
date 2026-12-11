import {
  type EnvironmentConnectionPhase,
  type EnvironmentConnectionPresentation,
} from "@goat2/client-runtime/connection";
import { useSyncExternalStore } from "react";
import { View } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { mobileOneHopDemand } from "../../connection/one-hop-demand-instance";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { useWorkspaceState } from "../../state/workspace";
import {
  hubFailoverStatusPresentation,
  standbyHubRecoveryDetail,
} from "../home/workspace-connection-status";
import { ConnectionTraceId } from "./ConnectionTraceId";

function noticeTitle(
  phase: EnvironmentConnectionPhase,
  environmentLabel: string,
  gt: SafeGTFn,
): string {
  switch (phase) {
    case "offline":
      return gt("You are offline");
    case "connecting":
      return gt("Connecting to {machine}…", { machine: environmentLabel });
    case "reconnecting":
      return gt("Reconnecting to {machine}…", { machine: environmentLabel });
    case "unsupported":
      return gt("Client not supported");
    case "error":
      return gt("{machine} is unavailable", { machine: environmentLabel });
    case "available":
      return gt("{machine} is disconnected", { machine: environmentLabel });
    case "connected":
      return "";
  }
}

function noticeDetail(
  phase: EnvironmentConnectionPhase,
  resourceName: string,
  error: string | null,
  gt: SafeGTFn,
): string {
  if (error) {
    return phase === "reconnecting"
      ? gt("The app will keep retrying automatically. {error}", { error })
      : error;
  }

  switch (phase) {
    case "offline":
      return gt(
        "Cached data remains available. The {resource} will load when your connection returns.",
        { resource: resourceName },
      );
    case "connecting":
    case "reconnecting":
      return gt("The {resource} will load as soon as the environment is ready.", {
        resource: resourceName,
      });
    case "unsupported":
      return gt("Use compatible versions of the app and server to connect.");
    case "available":
    case "error":
      return gt("Reconnect the environment to load the {resource}.", { resource: resourceName });
    case "connected":
      return "";
  }
}

/** The standby serving this phone while the preferred Hub is away, once it is connected. */
function useStandbyHub() {
  const hubFailover = useSyncExternalStore(
    mobileOneHopDemand.subscribe,
    mobileOneHopDemand.hubFailover,
    mobileOneHopDemand.hubFailover,
  );
  const { environments } = useWorkspaceState();
  return hubFailoverStatusPresentation(hubFailover, environments)?.failover ?? null;
}

export function EnvironmentConnectionNotice(props: {
  readonly environmentLabel: string;
  readonly connection: EnvironmentConnectionPresentation;
  readonly resourceName: string;
  readonly onRetry: () => void;
}) {
  const gt = useSafeGT();
  const servingStandby = useStandbyHub();
  const phase = props.connection.phase;
  // Offline and unsupported are about this phone or app, which no standby changes.
  const standby =
    phase === "offline" || phase === "unsupported" || phase === "connected" ? null : servingStandby;
  const isOfflineHub = standby !== null && standby.offline === props.environmentLabel.trim();
  const isRetrying =
    props.connection.phase === "connecting" || props.connection.phase === "reconnecting";
  const isAlert =
    props.connection.phase === "error" ||
    props.connection.phase === "offline" ||
    props.connection.phase === "unsupported";

  return (
    <View
      accessibilityLiveRegion="polite"
      accessibilityRole={isAlert ? "alert" : undefined}
      className="flex-1 items-center justify-center px-8"
    >
      <View className="max-w-[320px] items-center gap-3">
        {isRetrying ? (
          <AppActivityIndicator size="small" colorClassName={"accent-icon-muted"} />
        ) : (
          <SymbolView
            name={props.connection.phase === "offline" ? "wifi.slash" : "bolt.horizontal.circle"}
            size={24}
            tintColorClassName={"accent-icon-muted"}
            type="monochrome"
          />
        )}

        <Text className="text-center text-lg font-goat-semibold text-foreground">
          {noticeTitle(props.connection.phase, props.environmentLabel, gt)}
        </Text>
        <Text className="text-center text-sm leading-normal text-foreground-muted">
          {isOfflineHub && !props.connection.error
            ? gt("The {resource} will load when {machine} is back.", {
                resource: props.resourceName,
                machine: props.environmentLabel,
              })
            : noticeDetail(props.connection.phase, props.resourceName, props.connection.error, gt)}
          {props.connection.traceId ? (
            <ConnectionTraceId traceId={props.connection.traceId} />
          ) : null}
        </Text>

        {standby !== null ? (
          <View className="items-center gap-0.5">
            <Text className="text-center text-sm font-goat-medium text-foreground">
              {gt("Connected through standby Hub {standby}", { standby: standby.via })}
            </Text>
            {!isOfflineHub && standby.offline !== null ? (
              <Text className="text-center text-xs leading-snug text-foreground-muted">
                {standbyHubRecoveryDetail(gt, standby.offline, standby.recovery)}
              </Text>
            ) : null}
          </View>
        ) : null}

        {props.connection.phase !== "offline" && props.connection.phase !== "unsupported" ? (
          <View className="mt-1">
            <Button label={gt("Retry now")} tone="secondary" onPress={props.onRetry} />
          </View>
        ) : null}
      </View>
    </View>
  );
}
