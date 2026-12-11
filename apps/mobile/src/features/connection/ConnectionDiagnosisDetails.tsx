import { useAtomValue } from "@effect/atom-react";
import {
  AVAILABLE_CONNECTION_STATE,
  type ConnectionDiagnosis,
  connectionDiagnosisText,
  connectionRoutes,
  hasRelayRoute,
  presentConnectionDiagnosis,
  type EnvironmentPresentation,
} from "@goat2/client-runtime/connection";
import type { EnvironmentId } from "@goat2/contracts";
import Constants from "expo-constants";
import * as Option from "effect/Option";
import { AsyncResult } from "effect/reactivity";
import { Linking, Platform, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { environmentCatalog } from "../../connection/catalog";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { cn } from "../../lib/cn";
import { copyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";

const HOP_MARK = { ok: "✓", failed: "✕", unchecked: "–" } as const;

function hopNote(result: "ok" | "failed" | "unchecked", gt: SafeGTFn): string {
  switch (result) {
    case "ok":
      return "";
    case "failed":
      return gt(" · Failed");
    case "unchecked":
      return gt(" · Not checked");
  }
}

/** Same model as the web Settings row; null while connected, off, or not failed. */
export function useConnectionDiagnosis(
  environmentId: EnvironmentId,
  presentation: EnvironmentPresentation | null,
) {
  const state = Option.getOrElse(
    AsyncResult.value(useAtomValue(environmentCatalog.stateAtom(environmentId))),
    () => AVAILABLE_CONNECTION_STATE,
  );
  if (presentation === null || !presentation.entry.enabled) return { diagnosis: null, state };
  const phase = presentation.connection.phase;
  if (phase === "connected" || phase === "unsupported") return { diagnosis: null, state };
  const relayOnly =
    connectionRoutes(presentation.entry).length === 1 && hasRelayRoute(presentation.entry);
  const diagnosis = presentConnectionDiagnosis({
    hostLabel: presentation.entry.target.label,
    state,
    via: relayOnly ? "relay" : "direct",
    clientVersion: Constants.expoConfig?.version,
    serverVersion: presentation.serverConfig?.environment.serverVersion,
  });
  return { diagnosis, state };
}

export function ConnectionDiagnosisDetails(props: {
  readonly hostLabel: string;
  readonly diagnosis: ConnectionDiagnosis;
}) {
  const gt = useSafeGT();
  const { diagnosis } = props;
  const { moreInfoUrl } = diagnosis;
  const showIosLocalNetworkSettings =
    Platform.OS === "ios" &&
    diagnosis.hops.some((hop) => hop.hop === "device" && hop.result === "ok") &&
    diagnosis.hops.some((hop) => hop.hop === "server" && hop.result === "failed") &&
    !diagnosis.hops.some((hop) => hop.hop === "relay" || hop.hop === "tunnel");

  return (
    <View className="gap-3">
      <View className="gap-0.5">
        {diagnosis.hops.map((hop) => (
          <Text
            key={hop.hop}
            className={cn(
              "text-sm",
              hop.result === "failed" ? "text-danger-foreground" : "text-foreground-muted",
            )}
          >
            {`${HOP_MARK[hop.result]}  ${hop.label}${hopNote(hop.result, gt)}`}
          </Text>
        ))}
      </View>
      <View className="gap-0.5">
        <Text className="text-sm font-goat-semibold text-foreground">{gt("What to try")}</Text>
        {diagnosis.steps.map((step, index) => (
          <Text key={step} className="text-sm text-foreground-muted">
            {`${index + 1}. ${step}`}
          </Text>
        ))}
      </View>
      <Text selectable className="font-mono text-xs text-foreground-muted">
        {diagnosis.facts.map(([label, value]) => `${label}: ${value}`).join("\n")}
      </Text>
      <Button
        label={gt("Copy diagnostics")}
        icon="doc.on.doc"
        onPress={() => {
          copyTextWithHaptic(connectionDiagnosisText(props.hostLabel, diagnosis), {
            target: "connection-diagnostics",
          });
        }}
      />
      {showIosLocalNetworkSettings ? (
        <Button
          label={gt("Open Settings")}
          icon="gearshape"
          tone="secondary"
          onPress={() => void Linking.openSettings()}
        />
      ) : null}
      {moreInfoUrl ? (
        <Button
          label={gt("More info")}
          icon="safari"
          tone="secondary"
          onPress={() => void tryOpenExternalUrl(moreInfoUrl)}
        />
      ) : null}
    </View>
  );
}
