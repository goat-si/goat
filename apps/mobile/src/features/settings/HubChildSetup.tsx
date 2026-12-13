import { useAtomValue } from "@effect/atom-react";
import type { ChildSetup } from "@goat2/client-runtime/hub-devices";
import {
  CHILD_SETUP_PERMISSION_NOTE,
  CHILD_SETUP_QUOTA_NOTE,
  CHILD_STEP_OUTCOME_LABEL,
  type ChildSetupStepOutcome,
} from "@goat2/client/hub-devices";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import { useRef, useState } from "react";
import { View } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { useFormattingLocale, useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { formatSettingsError } from "./components/settingsErrorCopy";

const TONE_TEXT: Record<ChildSetup["tone"], string> = {
  progress: "text-sm text-foreground-muted",
  success: "text-sm text-primary-text",
  warning: "text-sm text-warning-foreground",
  destructive: "text-sm text-danger-foreground",
};

function childStepOutcomeLabel(outcome: ChildSetupStepOutcome, gt: SafeGTFn): string {
  switch (outcome) {
    case "pending":
      return gt("Waiting") || CHILD_STEP_OUTCOME_LABEL.pending;
    case "running":
      return gt("In progress") || CHILD_STEP_OUTCOME_LABEL.running;
    case "succeeded":
      return gt("Done") || CHILD_STEP_OUTCOME_LABEL.succeeded;
    case "failed":
      return gt("Failed") || CHILD_STEP_OUTCOME_LABEL.failed;
  }
}

/** A hub device's Child setup: the step the Home reports, what failed, and one next action. */
export function HubChildSetup({
  environmentId,
  setup,
  onRefresh,
}: {
  readonly environmentId: EnvironmentId;
  readonly setup: ChildSetup;
  readonly onRefresh: () => void;
}) {
  const gt = useSafeGT();
  const formattingLocale = useFormattingLocale();
  const allowed = useAtomValue(serverEnvironment.setupOpenCodexChild.permissionAtom(environmentId));
  const continueSetup = useAtomCommand(serverEnvironment.setupOpenCodexChild, {
    reportFailure: false,
  });
  const inFlight = useRef(false);
  const [pending, setPending] = useState(false);
  const [details, setDetails] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const repairs = setup.nextAction === "reconnect_home";
  const moving = setup.tone === "progress";
  const run = async () => {
    const host = setup.host;
    if (inFlight.current || host === null || !setup.actionable || !allowed || moving) return;
    inFlight.current = true;
    setPending(true);
    setError(null);
    // A command reports failure in its result instead of throwing.
    const result = await continueSetup({ environmentId, input: { deviceAlias: host } });
    inFlight.current = false;
    setPending(false);
    if (result._tag === "Failure") {
      const failure = squashAtomCommandFailure(result);
      setError(formatSettingsError(failure, gt("Setup could not start. Try again.")));
    } else if (result.value.kind === "error") {
      setError(formatSettingsError(result.value.failure.message, gt("Setup could not start. Try again.")));
    }
    onRefresh();
  };
  return (
    <View className="gap-2">
      <Text accessibilityLiveRegion="polite" className={TONE_TEXT[setup.tone]}>
        {setup.label}
      </Text>
      {setup.detail === null ? null : (
        <Text className="text-sm text-foreground-muted">{setup.detail}</Text>
      )}
      {setup.proof === null ? null : (
        <Text className="text-sm text-foreground-muted">
          {gt("Verified with {model} · {date}", {
            model: setup.proof.model,
            date: new Date(setup.proof.completedAt).toLocaleString(formattingLocale),
          })}
        </Text>
      )}
      {setup.steps.length === 0 ? null : (
        <>
          <Button
            tone="text"
            label={details ? gt("Hide setup steps") : gt("Show setup steps")}
            onPress={() => setDetails(!details)}
          />
          {details
            ? setup.steps.map((step) => (
                <Text key={step.label} className="text-sm text-foreground">
                  {step.label}: {childStepOutcomeLabel(step.outcome, gt)}
                </Text>
              ))
            : null}
        </>
      )}
      {setup.actionLabel === null ? null : repairs ? (
        <Text className="text-sm text-foreground-muted">
          {gt("Repair this device's link from the hub's Settings on desktop or web.")}
        </Text>
      ) : (
        <>
          <Button
            tone="primary"
            label={pending ? gt("Working…") : setup.actionLabel}
            accessibilityLabel={setup.actionLabel}
            disabled={!allowed || pending || moving || setup.host === null}
            onPress={() => void run()}
          />
          <Text className="text-sm text-foreground-muted">
            {allowed
              ? gt("Setup ends with one small request through Home, using its shared quota.") ||
                CHILD_SETUP_QUOTA_NOTE
              : gt("Managing this device needs permission on the selected Home.") ||
                CHILD_SETUP_PERMISSION_NOTE}
          </Text>
        </>
      )}
      {setup.guidance === null ? null : (
        <Text className="text-sm text-foreground-muted">{setup.guidance}</Text>
      )}
      {error === null ? null : (
        <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
          {setup.host}: {error}
        </Text>
      )}
    </View>
  );
}
