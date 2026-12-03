import { useFormattingLocale, useGT } from "../../i18n/I18nProvider";
import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { Button } from "../../components/ui/Button";
import { limitRecoveryOwnsSnooze } from "@goat/client-runtime/state/thread-execution";
import { squashAtomCommandFailure } from "@goat/client-runtime/state/runtime";
import { AsyncResult } from "effect/reactivity";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import type { EnvironmentId } from "@goat/contracts";
import {
  CHATGPT_USAGE_LIMIT_CODE,
  CHATGPT_WORKSPACE_USAGE_LIMIT_CODE,
  CHATGPT_USAGE_URL,
  CHATGPT_WORKSPACE_ADMIN_REQUEST,
} from "@goat/shared/usageLimits";
import * as Clipboard from "expo-clipboard";
import * as DateTime from "effect/DateTime";
import { useState } from "react";
import { View } from "react-native";
import { ProviderIcon } from "../../components/ProviderIcon";
import { AppText as Text } from "../../components/ui/AppText";
import { useDeadlinePassed } from "../../lib/clock";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";

export function UsageLimitRecoveryCard({
  thread,
  environmentId,
}: {
  thread: EnvironmentThreadShell;
  environmentId: EnvironmentId;
}) {
  const updateMetadata = useAtomCommand(threadEnvironment.updateMetadata);
  const [status, setStatus] = useState<"copied" | "copy-failed" | "open-failed" | null>(null);
  const gt = useGT();
  const locale = useFormattingLocale();
  const [actionPending, setActionPending] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const resetAt = thread.runtime?.usageLimitResetAt ?? null;
  const canSchedule =
    thread.settledOverride !== "settled" &&
    !thread.hasPendingApprovals &&
    !thread.hasPendingUserInput &&
    resetAt !== null &&
    Date.parse(resetAt) > Date.parse(thread.latestRun?.completedAt ?? thread.updatedAt);
  const resetPassed = useDeadlinePassed(resetAt === null ? null : Date.parse(resetAt));
  const runId = thread.latestRun?.runId;
  const recovery = thread.limitRecovery;
  const scheduled =
    recovery?.runId === runId && recovery?.resetAt === resetAt && recovery?.autoResume;
  const resumes = canSchedule && scheduled;
  const displayAt =
    resumes &&
    resetAt &&
    thread.snoozedUntil &&
    Date.parse(thread.snoozedUntil) > Date.parse(resetAt)
      ? thread.snoozedUntil
      : resetAt;
  const displayPassed = useDeadlinePassed(displayAt === null ? null : Date.parse(displayAt));
  const code = thread.runtime?.lastErrorCode;
  const workspaceLimit = code === CHATGPT_WORKSPACE_USAGE_LIMIT_CODE;
  const chatGptLimit = workspaceLimit || code === CHATGPT_USAGE_LIMIT_CODE;
  if (
    thread.runtime?.status !== "failed" ||
    (thread.runtime.lastErrorClass !== "usage_limit" && !chatGptLimit) ||
    (!runId && !chatGptLimit)
  )
    return null;
  const snoozed =
    limitRecoveryOwnsSnooze({ runId, resetAt, recovery, snoozedUntil: thread.snoozedUntil }) &&
    !resetPassed;
  async function toggle(action: "resume" | "snooze") {
    if (!resetAt || !runId || !canSchedule) return;
    if (action === "snooze" && !snoozed && Date.parse(resetAt) <= Date.now()) {
      setError(gt("The reset time has passed. Retry the thread manually."));
      return;
    }
    setPending(true);
    setError(null);
    const result = await updateMetadata({
      environmentId,
      input: {
        threadId: thread.id,
        limitRecovery: {
          runId,
          resetAt,
          ...(action === "resume" ? { autoResume: !scheduled } : { snooze: !snoozed }),
        },
      },
    });
    setPending(false);
    if (AsyncResult.isFailure(result)) {
      const cause = squashAtomCommandFailure(result);
      setError(cause instanceof Error ? cause.message : gt("Could not change limit recovery."));
    }
  }
  const resetTime =
    resetAt === null
      ? null
      : DateTime.toDateUtc(
          DateTime.makeUnsafe(resumes && !displayPassed ? (displayAt ?? resetAt) : resetAt),
        ).toLocaleString(locale);
  return (
    <View
      accessibilityRole={chatGptLimit ? "alert" : undefined}
      className="mx-3 mb-2 gap-2 rounded-xl border border-warning-foreground/25 bg-screen p-3"
    >
      {chatGptLimit ? (
        <>
          <View className="flex-row items-center gap-2">
            <ProviderIcon provider="codex" size={16} />
            <Text className="text-sm font-goat-medium text-foreground">
              {gt("ChatGPT usage limit reached")}
            </Text>
          </View>
          <Text className="text-xs text-foreground-muted">
            {workspaceLimit
              ? status === "copied"
                ? gt("Request copied. Send it to your workspace admin.")
                : gt(
                    "You've reached your workspace's limit for using your ChatGPT plan in other apps. Ask your workspace admin for increased usage limits.",
                  )
              : gt("Review your usage settings in ChatGPT.")}
          </Text>
          <Button
            label={workspaceLimit ? gt("Copy request for admin") : gt("Manage usage")}
            tone="primary"
            disabled={actionPending}
            onPress={() => {
              setStatus(null);
              setActionPending(true);
              if (workspaceLimit)
                void Clipboard.setStringAsync(CHATGPT_WORKSPACE_ADMIN_REQUEST)
                  .then(
                    () => setStatus("copied"),
                    () => setStatus("copy-failed"),
                  )
                  .finally(() => setActionPending(false));
              else
                void tryOpenExternalUrl(CHATGPT_USAGE_URL)
                  .then((opened) => setStatus(opened ? null : "open-failed"))
                  .finally(() => setActionPending(false));
            }}
          />
          {status === "copy-failed" || status === "open-failed" ? (
            <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
              {status === "copy-failed"
                ? gt("Could not copy the request. Try again.")
                : gt("Could not open ChatGPT. Go to chatgpt.com → Settings → Usage.")}
            </Text>
          ) : null}
        </>
      ) : null}
      {!chatGptLimit || resetAt ? (
        <Text className="text-sm text-warning-foreground">
          {resetTime !== null
            ? resumes && !displayPassed
              ? gt("Usage limit resumes {time}.", { time: resetTime })
              : resetPassed
                ? gt("Usage limit reset {time}.", { time: resetTime })
                : gt("Usage limit resets {time}.", { time: resetTime })
            : gt(
                "The provider did not report a reset time. Retry manually when your limit is available.",
              )}
        </Text>
      ) : null}
      {canSchedule ? (
        <View className="flex-row flex-wrap gap-2">
          <Button
            label={
              scheduled
                ? gt("Cancel auto-resume")
                : resetPassed
                  ? gt("Resume now")
                  : gt("Resume at reset")
            }
            tone="secondary"
            disabled={pending}
            onPress={() => void toggle("resume")}
          />
          <Button
            label={snoozed ? gt("Wake now") : gt("Snooze until reset")}
            tone="secondary"
            disabled={pending || (!snoozed && resetPassed)}
            onPress={() => void toggle("snooze")}
          />
        </View>
      ) : null}
      {error ? (
        <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
          {error}
        </Text>
      ) : null}
    </View>
  );
}
