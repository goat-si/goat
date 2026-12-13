import {
  computerUseReadinessSteps,
  type ReadinessStepState,
} from "@goat2/client-runtime/computerUse/readinessSteps";
import type { ComputerUseSetupStatus } from "@goat2/client-runtime/computer-use-linux-setup";
import type { EnvironmentId } from "@goat2/contracts";
import { View } from "react-native";

import { AppText as Text } from "../../../components/ui/AppText";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import { useEnvironmentQuery } from "../../../state/query";
import { serverEnvironment } from "../../../state/server";
import { SettingsActionRow } from "../components/SettingsActionRow";
import { SettingsDisclosure } from "../components/SettingsMotion";
import { SettingsSection } from "../components/SettingsSection";
import { formatSettingsError } from "../components/settingsErrorCopy";
import { useComputerUseAdvanced } from "./ComputerUseAdvancedRow";

function readinessStateLabel(state: ReadinessStepState, gt: SafeGTFn): string {
  switch (state) {
    case "ok":
      return gt("Ready");
    case "pending":
      return gt("Waiting");
    case "blocked":
      return gt("Needs attention");
    case "unsupported":
      return gt("Unsupported");
    case "unknown":
      return gt("Not checked");
  }
}

function setupStatusLabel(status: ComputerUseSetupStatus, gt: SafeGTFn): string {
  switch (status) {
    case "done":
      return gt("Done");
    case "action":
      return gt("To do");
    case "waiting":
      return gt("Waiting");
    case "limited":
      return gt("Limited");
    case "unavailable":
      return gt("Unavailable");
  }
}

export function ComputerUseReadiness({
  details = true,
  ...input
}: Parameters<typeof computerUseReadinessSteps>[0] & {
  /** False shows only the one-line summary; the steps live under Advanced. */
  readonly details?: boolean;
}) {
  const gt = useSafeGT();
  const result = computerUseReadinessSteps(input);
  const unavailableReason =
    (input.display?.capability === "unavailable" && input.display.reason.trim()) ||
    (result.report === "unsupported"
      ? input.failure?.trim() || gt("Computer use is unsupported on this platform.")
      : null);
  return (
    <View accessibilityLabel={gt("Computer use readiness")} className="gap-4 p-4">
      <Text textRole="body">
        {result.ready
          ? gt("Computer use is ready on this host.")
          : result.startsWithNextTurn
            ? gt("Computer use is ready on this host. It starts with the next agent turn.")
            : result.rechecksWithNextTurn
              ? gt("Computer use checks itself again before the next agent uses it on this host.")
              : unavailableReason || gt("Computer use setup needs attention.")}
      </Text>
      {details ? <ComputerUseReadinessDetails result={result} /> : null}
    </View>
  );
}

function ComputerUseReadinessDetails({
  result,
}: {
  readonly result: ReturnType<typeof computerUseReadinessSteps>;
}) {
  const gt = useSafeGT();
  return (
    <>
      {result.steps.map((step, index) => (
        <View key={step.id} className="gap-1">
          <Text textRole="body">
            {index + 1}. {step.title} · {readinessStateLabel(step.state, gt)}
          </Text>
          {[...new Set(step.detail)].map((line) => (
            <Text key={line} textRole="footnote" selectable>
              {line}
            </Text>
          ))}
          {step.grants.map((row) => (
            <View key={row.grant} className="gap-1 pl-3">
              <Text textRole="body">
                {row.title} · {readinessStateLabel(row.status, gt)}
              </Text>
              {[...new Set(row.detail)].map((line) => (
                <Text key={line} textRole="footnote" selectable>
                  {line}
                </Text>
              ))}
            </View>
          ))}
        </View>
      ))}
      {result.linuxSetup ? (
        <View accessibilityLabel={gt("Set up computer use on Linux")} className="gap-3">
          <Text textRole="body">{gt("Set up on Linux")}</Text>
          {result.linuxSetup.steps.map((step) => (
            <View key={step.id} className="gap-1">
              <Text textRole="body">
                {step.title} · {setupStatusLabel(step.status, gt)}
              </Text>
              <Text textRole="footnote" selectable>
                {step.detail}
              </Text>
              {step.guidance.map((line) => (
                <Text
                  key={line.text}
                  textRole="footnote"
                  selectable
                  className={line.kind === "command" ? "font-mono" : undefined}
                >
                  {line.text}
                </Text>
              ))}
            </View>
          ))}
        </View>
      ) : null}
      <Text textRole="footnote" className="text-foreground-muted">
        {gt("Permissions must be granted on this host's desktop.")}
      </Text>
    </>
  );
}

export function ComputerUseHostReadiness({
  environmentId,
  machine,
}: {
  readonly environmentId: EnvironmentId;
  readonly machine?: string | undefined;
}) {
  const gt = useSafeGT();
  const query = useEnvironmentQuery(serverEnvironment.computerUse({ environmentId, input: {} }));
  const advanced = useComputerUseAdvanced();
  const readinessInput = {
    platform: query.data?.platform,
    machine,
    readiness: query.data?.readiness,
    tools: query.data?.tools,
    signals: query.data?.signals,
    failure: query.data?.failure,
    display: query.data?.display,
  };
  const result = computerUseReadinessSteps(readinessInput);
  return (
    <SettingsSection title={gt("Computer use")}>
      {query.error ? (
        <Text
          textRole="footnote"
          accessibilityRole="alert"
          className="px-4 pt-3 text-danger-foreground"
        >
          {formatSettingsError(query.error, gt("Could not check computer use readiness."))}
        </Text>
      ) : null}
      <ComputerUseReadiness {...readinessInput} details={false} />
      <SettingsDisclosure
        collapsedLabel={gt("Advanced")}
        expandedLabel={gt("Hide advanced")}
        expanded={advanced.expanded}
        onToggle={advanced.toggle}
        separated
      >
        <View className="gap-4 p-4">
          <ComputerUseReadinessDetails result={result} />
        </View>
      </SettingsDisclosure>
      <SettingsActionRow
        icon="arrow.clockwise"
        label={gt("Refresh computer use readiness")}
        disabled={query.isPending}
        onPress={query.refresh}
      />
    </SettingsSection>
  );
}
