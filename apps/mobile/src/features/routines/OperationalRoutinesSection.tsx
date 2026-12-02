import { useAtomValue } from "@effect/atom-react";
import { scheduledTaskRunPresentation } from "@goat/client-runtime/scheduled-task-run";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat/client-runtime/state/runtime";
import {
  resolveEnvironmentMachineKind,
  type EnvironmentId,
  type ProjectId,
  type ScheduledTask,
} from "@goat/contracts";
import { useRef, useState } from "react";
import { Platform, Pressable, View } from "react-native";

import { EnvironmentMachineSymbol } from "../../components/EnvironmentMachineSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { ThemedSwitch } from "../../components/ui/ThemedSwitch";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsSection } from "../settings/components/SettingsSection";
import {
  describeSchedule,
  formatNextScheduledTaskRun,
} from "../settings/scheduledTaskPresentation";
import type { SettingsTarget } from "../settings/settings-environment-filter";
import {
  buildRoutineRunConfirmationCopy,
  routineStatusLabel,
} from "./operationalRoutines";

/**
 * Operational routines view for paired GOAT 2 phone sessions:
 * read status & schedule, pause/resume (enabled-only), and run-now with explicit machine confirmation.
 * Creating, editing, and deleting routines remain desktop-only with progressive disclosure.
 */
export function OperationalRoutinesSection(props: {
  readonly environment: SettingsTarget;
  readonly now: number;
  readonly projectIds: readonly ProjectId[] | null;
}) {
  const { environment, now, projectIds } = props;
  const environmentId = environment.environmentId;
  const gt = useSafeGT();
  const tasks = useEnvironmentQuery(
    serverEnvironment.scheduledTasksLive({ environmentId, input: {} }),
  );
  const visibleTasks = tasks.data?.tasks.filter(
    (task) => projectIds === null || projectIds.includes(task.projectId),
  );
  const canToggle = useAtomValue(
    serverEnvironment.setScheduledTaskEnabled.permissionAtom(environmentId),
  );
  const canRunNow = useAtomValue(
    serverEnvironment.runScheduledTaskNow.permissionAtom(environmentId),
  );

  return (
    <SettingsSection
      title={environment.label}
      titleIcon={
        <EnvironmentMachineSymbol
          kind={resolveEnvironmentMachineKind(environment.serverConfig)}
          size={16}
          tintColorClassName={
            Platform.OS === "android" ? "accent-primary" : "accent-foreground-muted"
          }
        />
      }
      footer={gt("Create, edit, or delete routines on desktop.")}
    >
      {tasks.error ? (
        <View className="gap-2 px-4 py-4">
          <Text accessibilityRole="alert" className="text-base text-danger-foreground">
            {gt("Could not load routines.")}
          </Text>
          <Text className="text-sm text-foreground-muted">{tasks.error}</Text>
          <Pressable
            accessibilityRole="button"
            onPress={() => tasks.refresh()}
            className="min-h-[44px] self-start justify-center rounded-lg border border-border-subtle px-3 active:opacity-70"
          >
            <Text className="text-base font-goat-medium text-foreground">{gt("Try again")}</Text>
          </Pressable>
        </View>
      ) : !tasks.data ? (
        <View className="min-h-14 justify-center px-4 py-4">
          <Text className="text-base text-foreground-muted">{gt("Loading routines…")}</Text>
        </View>
      ) : visibleTasks && visibleTasks.length === 0 ? (
        <View className="gap-1 px-4 py-4">
          <Text className="text-base text-foreground-muted">
            {projectIds === null
              ? gt("No routines on {machine} yet.", { machine: environment.label })
              : gt("No routines in this project on {machine}.", { machine: environment.label })}
          </Text>
        </View>
      ) : (
        visibleTasks?.map((task, index) => (
          <OperationalRoutineRow
            key={task.id}
            environmentId={environmentId}
            machineLabel={environment.label}
            task={task}
            timeZone={tasks.data?.timeZone}
            now={now}
            canToggle={canToggle}
            canRunNow={canRunNow}
            borderTop={index > 0}
          />
        ))
      )}
    </SettingsSection>
  );
}

function OperationalRoutineRow(props: {
  readonly environmentId: EnvironmentId;
  readonly machineLabel: string;
  readonly task: ScheduledTask;
  readonly timeZone: string | undefined;
  readonly now: number;
  readonly canToggle: boolean;
  readonly canRunNow: boolean;
  readonly borderTop: boolean;
}) {
  const { environmentId, machineLabel, task, timeZone, now, canToggle, canRunNow, borderTop } =
    props;
  const gt = useSafeGT();
  const setEnabled = useAtomCommand(serverEnvironment.setScheduledTaskEnabled, {
    label: "operational routine enabled",
    reportFailure: false,
  });
  const runNow = useAtomCommand(serverEnvironment.runScheduledTaskNow, {
    label: "operational routine run now",
    reportFailure: false,
  });

  const [toggling, setToggling] = useState(false);
  const [running, setRunning] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const runInFlight = useRef(false);

  const runPresentation = scheduledTaskRunPresentation(task);
  const isWebhook = task.schedule.type === "webhook";
  const statusText = routineStatusLabel(task, gt);

  const handleToggle = async (nextEnabled: boolean) => {
    if (toggling || !canToggle) return;
    setToggling(true);
    setActionError(null);
    const result = await setEnabled({
      environmentId,
      input: { id: task.id, enabled: nextEnabled },
    });
    setToggling(false);
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      const failure = squashAtomCommandFailure(result);
      const detail = failure instanceof Error ? failure.message : String(failure);
      const prefix = nextEnabled ? gt("Could not resume routine") : gt("Could not pause routine");
      setActionError(`${prefix}: ${detail}`);
    }
  };

  const executeRunNow = async () => {
    if (runInFlight.current || !canRunNow || isWebhook) return;
    runInFlight.current = true;
    setRunning(true);
    setActionError(null);
    const result = await runNow({
      environmentId,
      input: { id: task.id },
    });
    runInFlight.current = false;
    setRunning(false);
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      const failure = squashAtomCommandFailure(result);
      const detail = failure instanceof Error ? failure.message : String(failure);
      setActionError(`${gt("Could not start routine")}: ${detail}`);
    }
  };

  const requestRunNow = () => {
    if (running || !canRunNow || isWebhook) return;
    const copy = buildRoutineRunConfirmationCopy({
      routineTitle: task.title,
      machineLabel,
      gt,
    });
    Dialog.confirm({
      title: copy.title,
      message: copy.message,
      confirmText: copy.confirmText,
      cancelText: copy.cancelText,
      onConfirm: () => {
        void executeRunNow();
      },
    });
  };

  const nextRunText =
    task.enabled && task.nextRunAt ? formatNextScheduledTaskRun(task.nextRunAt, now) : null;

  return (
    <View className={borderTop ? "gap-2.5 border-t border-border-subtle px-4 py-4" : "gap-2.5 px-4 py-4"}>
      <View className="flex-row items-start gap-3">
        <View className="min-w-0 flex-1 gap-1">
          <View className="flex-row items-center gap-2">
            <Text className="min-w-0 flex-shrink text-lg font-goat-medium text-foreground" numberOfLines={1}>
              {task.title}
            </Text>
            <Text
              className={
                task.enabled
                  ? "text-xs font-goat-medium text-foreground-muted"
                  : "text-xs font-goat-medium text-foreground-muted opacity-70"
              }
            >
              {statusText}
            </Text>
          </View>
          <Text className="text-sm text-foreground-muted" numberOfLines={2}>
            {`${describeSchedule(task, timeZone)} · ${runPresentation.label}`}
            {nextRunText ? ` · ${nextRunText}` : ""}
          </Text>
          <Text className="text-xs text-foreground-muted" numberOfLines={1}>
            {gt("Runs on {machine}", { machine: machineLabel })}
          </Text>
          {runPresentation.error ? (
            <Text className="text-sm text-danger-foreground" numberOfLines={2}>
              {gt("Run failed: {error}", { error: runPresentation.error })}
            </Text>
          ) : null}
        </View>
        <ThemedSwitch
          accessibilityLabel={
            task.enabled
              ? gt("Pause {title}", { title: task.title })
              : gt("Resume {title}", { title: task.title })
          }
          disabled={toggling || !canToggle}
          value={task.enabled}
          onValueChange={(nextEnabled) => void handleToggle(nextEnabled)}
        />
      </View>

      {!isWebhook ? (
        <View className="flex-row items-center gap-2">
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={`${gt("Run now")} ${task.title}`}
            accessibilityState={{ disabled: running || !canRunNow }}
            disabled={running || !canRunNow}
            onPress={requestRunNow}
            className="min-h-[44px] self-start justify-center rounded-lg border border-border-subtle px-3 active:opacity-70 disabled:opacity-50"
          >
            <Text className="text-sm font-goat-medium text-foreground">
              {running ? gt("Starting…") : gt("Run now")}
            </Text>
          </Pressable>
        </View>
      ) : null}

      {actionError !== null ? (
        <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
          {actionError}
        </Text>
      ) : null}
    </View>
  );
}
