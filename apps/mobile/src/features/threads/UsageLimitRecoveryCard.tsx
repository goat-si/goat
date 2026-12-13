import { tryOpenExternalUrl } from "../../lib/openExternalUrl";
import { isRemoteMachineThread } from "../fleet/threadMachine";
import { Button } from "../../components/ui/Button";
import { limitRecoveryOwnsSnooze } from "@goat2/client-runtime/state/thread-execution";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { AsyncResult } from "effect/reactivity";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId } from "@goat2/contracts";
import {
  CHATGPT_USAGE_LIMIT_CODE,
  CHATGPT_WORKSPACE_USAGE_LIMIT_CODE,
  CHATGPT_USAGE_URL,
  CHATGPT_WORKSPACE_ADMIN_REQUEST,
} from "@goat2/shared/usageLimits";
import * as Clipboard from "expo-clipboard";
import * as DateTime from "effect/DateTime";
import { useState } from "react";
import type { UsageLimitRecovery } from "@goat2/client";
import { View } from "react-native";
import { ProviderIcon } from "../../components/ProviderIcon";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useDeadlinePassed } from "../../lib/clock";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";

export function UsageLimitRecoveryCard({
  thread,
  environmentId,
  goat2Recovery,
  onRetry,
  onDismiss,
}: {
  thread: EnvironmentThreadShell;
  environmentId: EnvironmentId;
  /** undefined: not known on this connection (not a GOAT 2 host, or not subscribed yet); null: none to show. */
  goat2Recovery?: UsageLimitRecovery | null | undefined;
  onRetry?: (runId: string) => Promise<void>;
  onDismiss?: (requestId: string) => Promise<void>;
}) {
  const gt = useSafeGT();
  const updateMetadata = useAtomCommand(threadEnvironment.updateMetadata);
  const [status, setStatus] = useState<"copied" | "copy-failed" | "open-failed" | null>(null);
  const [actionPending, setActionPending] = useState(false);
  const [pending, setPending] = useState(false);
  const [hiddenRun, setHiddenRun] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const resetAt = goat2Recovery?.resetAt ?? thread.runtime?.usageLimitResetAt ?? null;
  const canSchedule =
    !isRemoteMachineThread(thread) &&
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
  const visibleRecovery = goat2Recovery && (goat2Recovery.requestId !== null || hiddenRun !== goat2Recovery.runId) ? goat2Recovery : null;
  if (goat2Recovery?.requestId === null && goat2Recovery.runId !== null && hiddenRun === goat2Recovery.runId) return null;
  // A GOAT 2 host said there is nothing to recover (dismissed with Not now, retried, or a newer run): the failed run's
  // runtime fields must not bring the card back. Only a ChatGPT plan limit keeps its own guidance.
  if (goat2Recovery === null && !chatGptLimit) return null;
  if (
    !visibleRecovery && (thread.runtime?.status !== "failed" ||
    (thread.runtime.lastErrorClass !== "usage_limit" && !chatGptLimit) ||
    (!runId && !chatGptLimit))
  )
    return null;
  const snoozed =
    limitRecoveryOwnsSnooze({ runId, resetAt, recovery, snoozedUntil: thread.snoozedUntil }) &&
    !resetPassed;
  async function toggle(action: "resume" | "snooze") {
    if (!resetAt || !runId || !canSchedule) return;
    if (action === "snooze" && !snoozed && Date.parse(resetAt) <= Date.now()) {
      setError("The reset time has passed. Retry the thread manually.");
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
      setError(cause instanceof Error ? cause.message : "Could not change limit recovery.");
    }
  }
  async function performRecovery(action: "retry" | "dismiss") {
    if (!visibleRecovery || pending) return;
    const { runId: recoveryRun, requestId } = visibleRecovery;
    // A withdrawn request (no id) is hidden here for its run; the host has nothing left to close.
    if (action === "dismiss" && requestId === null) {
      setHiddenRun(recoveryRun);
      return;
    }
    const send =
      action === "retry"
        ? recoveryRun !== null && onRetry ? () => onRetry(recoveryRun) : null
        : requestId !== null && onDismiss ? () => onDismiss(requestId) : null;
    if (send === null) return;
    setPending(true);
    setError(null);
    const failure = await send().then(
      () => null,
      (cause: unknown) => (cause instanceof Error ? cause.message : String(cause)),
    );
    if (failure !== null) setError(failure);
    setPending(false);
  }
  return (
    <View
      accessibilityRole={chatGptLimit ? "alert" : undefined}
      className="mx-3 mb-2 gap-2 rounded-xl border border-warning-foreground/25 bg-screen p-3"
    >
      {visibleRecovery ? (
        <>
          <Text className="text-sm font-goat-medium text-foreground">
            {gt("Usage limit reached")}
          </Text>
          <Text className="text-xs text-foreground-muted">{visibleRecovery.summary}</Text>
          <View className="flex-row flex-wrap gap-2">
            {visibleRecovery.runId && onRetry ? (
              <Button
                label={gt("Retry now")}
                tone="primary"
                disabled={pending || actionPending}
                onPress={() => void performRecovery("retry")}
              />
            ) : null}
            <Button
              label={gt("Not now")}
              tone="secondary"
              disabled={pending || actionPending}
              onPress={() => void performRecovery("dismiss")}
            />
          </View>
        </>
      ) : null}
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
            disabled={actionPending || pending}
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
                ? "Could not copy the request. Try again."
                : "Could not open ChatGPT. Go to chatgpt.com → Settings → Usage."}
            </Text>
          ) : null}
        </>
      ) : null}
      {!chatGptLimit || resetAt ? (
        <Text className="text-sm text-warning-foreground">
          {visibleRecovery?.resetUnknown
            ? "The provider did not say when this limit resets."
            : resetAt
            ? `Usage limit ${resumes && !displayPassed ? "resumes" : resetPassed ? "reset" : "resets"} ${DateTime.toDateUtc(DateTime.makeUnsafe(resumes && !displayPassed ? (displayAt ?? resetAt) : resetAt)).toLocaleString()}.`
            : "The provider did not report a reset time. Retry manually when your limit is available."}
        </Text>
      ) : null}
      {canSchedule ? (
        <View className="flex-row flex-wrap gap-2">
          <Button
            label={
              scheduled ? "Cancel auto-resume" : resetPassed ? "Resume now" : "Resume at reset"
            }
            tone="secondary"
            disabled={pending || actionPending}
            onPress={() => void toggle("resume")}
          />
          <Button
            label={snoozed ? "Wake now" : "Snooze until reset"}
            tone="secondary"
            disabled={pending || actionPending || (!snoozed && resetPassed)}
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
