import { useAtomValue } from "@effect/atom-react";
import { botRoutineRows, type BotRoutineRow } from "@goat2/client-runtime/scheduledTasks";
import {
  isAtomCommandInterrupted,
  runAtomCommand,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId, ScheduledTask, ThreadId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { useRef, useState } from "react";
import { Pressable, Text, View } from "react-native";

import * as Dialog from "../../components/ui/Dialog";
import { ThemedSwitch } from "../../components/ui/ThemedSwitch";
import { useSafeGT } from "../../i18n/safeGT";
import { useNowMinuteMs } from "../../lib/clock";
import { appAtomRegistry } from "../../state/atom-registry";
import { useEnvironments } from "../../state/environments";
import { serverEnvironment } from "../../state/server";
import {
  buildRoutineRunConfirmationCopy,
  isGoat2PairedPhonePresentation,
} from "../routines/operationalRoutines";
import { MobileBotCheckInForm } from "./MobileBotCheckInForm";
import type { MobileCheckInDraft, MobileCheckInDraftUpdate } from "./mobileCheckInDraft";
import { MobileBotPanelEmpty } from "./MobileBotPanelEmpty";
import { MobileBotActionChip, MobileBotMetaChip, MobileBotSvgIcon } from "./MobileBotSvgChips";
import { MobileRoutineRunStrip } from "./MobileRoutineRunStrip";

/** The bot's routines on its home: the check-in form, then each bound routine with its switch. */
export function MobileBotRoutines(props: {
  readonly environmentId: EnvironmentId | null;
  readonly connected: boolean;
  readonly botThreadId: ThreadId | null;
  readonly botName: string;
  readonly tasks: ReadonlyArray<ScheduledTask> | null;
  readonly error: boolean;
  readonly onRetry: () => void;
  readonly showAll: boolean;
  readonly onShowAllChange: (showAll: boolean) => void;
  /** A routine the home opened on; its row reports where it sits so the list can scroll to it. */
  readonly focusRoutineId?: string | null | undefined;
  readonly onFocusedRowLayout?: ((y: number) => void) | undefined;
  /** Starts a routine request in the chat's message box; absent while the chat cannot send. */
  readonly onNewRoutine?: (() => void) | undefined;
  /** The check-in being set up, kept by the Home list across its cell unmounting. */
  readonly checkInDraft: MobileCheckInDraft;
  readonly onCheckInDraftChange: MobileCheckInDraftUpdate;
}) {
  const { environmentId, botName } = props;
  const gt = useSafeGT();
  const { presentationById } = useEnvironments();
  const environmentPresentation = environmentId ? presentationById?.get(environmentId) : undefined;
  const isGoat2Phone = isGoat2PairedPhonePresentation(environmentPresentation);
  // Avoid flashing desktop-only creation controls before the environment presentation loads.
  const hideMobileCreation =
    isGoat2Phone || (environmentId !== null && environmentPresentation === undefined);
  const machineLabel =
    environmentPresentation?.entry?.target?.label ??
    environmentPresentation?.serverConfig?.environment?.label ??
    botName;
  // The card keeps its own clock for "Next run in …", so a minute re-renders it alone, not Home.
  const now = useNowMinuteMs();
  const rows =
    props.tasks && props.botThreadId ? botRoutineRows(props.tasks, props.botThreadId, now) : [];
  // Asking the bot for a routine needs no list, so the entry point never waits on it.
  const newRoutine =
    !hideMobileCreation && props.onNewRoutine ? (
      <MobileBotActionChip icon="repeat" label={gt("New routine")} onPress={props.onNewRoutine} />
    ) : null;
  return (
    <>
      {!hideMobileCreation && props.connected && props.tasks && environmentId && props.botThreadId ? (
        <MobileBotCheckInForm
          environmentId={environmentId}
          botThreadId={props.botThreadId}
          tasks={props.tasks}
          botName={botName}
          draft={props.checkInDraft}
          onDraftChange={props.onCheckInDraftChange}
        />
      ) : null}
      {!props.connected ? (
        <Text className="text-foreground-muted">
          {gt("Routines are unavailable while {name} is offline.", { name: botName })}
        </Text>
      ) : props.error ? (
        <Pressable
          accessibilityRole="button"
          onPress={props.onRetry}
          className="min-h-[44px] justify-center"
        >
          <Text className="text-danger-foreground">{gt("Couldn't load routines. Try again")}</Text>
        </Pressable>
      ) : !props.tasks ? (
        <Text className="text-foreground-muted">{gt("Loading routines…")}</Text>
      ) : rows.length && environmentId ? (
        (props.showAll ? rows : rows.slice(0, 5)).map((routine) => (
          <MobileRoutineRow
            key={routine.id}
            environmentId={environmentId}
            row={routine}
            task={props.tasks?.find((task) => task.id === routine.id)}
            botName={botName}
            machineLabel={machineLabel}
            confirmRunOnMachine={isGoat2Phone}
            onLayout={
              routine.id === props.focusRoutineId && props.onFocusedRowLayout
                ? (y) => props.onFocusedRowLayout?.(y)
                : undefined
            }
          />
        ))
      ) : (
        <MobileBotPanelEmpty
          title={gt("No routines yet")}
          next={
            isGoat2Phone
              ? gt("Create, edit, or delete routines on desktop.")
              : newRoutine
                ? gt("Ask {name} in chat to set up a routine, or start with New routine.", {
                    name: botName,
                  })
                : gt("Ask {name} in chat to set up a routine.", { name: botName })
          }
        />
      )}
      {rows.length > 5 ? (
        <Pressable
          accessibilityRole="button"
          onPress={() => props.onShowAllChange(!props.showAll)}
          className="min-h-[44px] items-center justify-center"
        >
          <Text className="text-foreground">{props.showAll ? "Show less" : "Show more"}</Text>
        </Pressable>
      ) : null}
      {isGoat2Phone && rows.length > 0 ? (
        <Text className="pt-1 text-sm text-foreground-muted">
          {gt("Create, edit, or delete routines on desktop.")}
        </Text>
      ) : null}
    </>
  );
}

const TIMER_ROUTINE = Atom.make(true);

function MobileRoutineRow(props: {
  readonly environmentId: EnvironmentId;
  readonly row: BotRoutineRow;
  /** The routine as listed, whose recent runs draw under its first line. */
  readonly task: ScheduledTask | undefined;
  readonly botName: string;
  readonly machineLabel: string;
  readonly confirmRunOnMachine: boolean;
  readonly onLayout?: ((y: number) => void) | undefined;
}) {
  const { environmentId, row, machineLabel, confirmRunOnMachine } = props;
  const gt = useSafeGT();
  const canOperate = useAtomValue(
    serverEnvironment.setScheduledTaskEnabled.permissionAtom(environmentId),
  );
  const canRunNow = useAtomValue(
    serverEnvironment.runScheduledTaskNow.permissionAtom(environmentId),
  );
  const canManageTrigger = useAtomValue(
    row.workTrigger
      ? serverEnvironment.botTriggerSettingsPermissionAtom(environmentId)
      : TIMER_ROUTINE,
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const webhook = props.task?.schedule.type === "webhook";
  const showRun = props.task !== undefined && !webhook && canRunNow;
  const runInFlight = useRef(false);
  const [running, setRunning] = useState(false);
  const [runError, setRunError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState(false);
  const runNow = async () => {
    if (!showRun || runInFlight.current) return;
    runInFlight.current = true;
    setRunning(true);
    setRunError(null);
    const result = await runAtomCommand(
      appAtomRegistry,
      serverEnvironment.runScheduledTaskNow,
      { environmentId, input: { id: row.id } },
      { label: "GOAT Bot routine run now", reportFailure: false },
    );
    runInFlight.current = false;
    setRunning(false);
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      const failure = squashAtomCommandFailure(result);
      setRunError(failure instanceof Error ? failure.message : String(failure));
    }
  };
  const requestRunNow = () => {
    if (!showRun || runInFlight.current) return;
    if (!confirmRunOnMachine) {
      void runNow();
      return;
    }
    const copy = buildRoutineRunConfirmationCopy({
      routineTitle: row.title,
      machineLabel,
      gt,
    });
    Dialog.confirm({
      title: copy.title,
      message: copy.message,
      confirmText: copy.confirmText,
      cancelText: copy.cancelText,
      onConfirm: () => {
        void runNow();
      },
    });
  };
  const toggle = async (enabled: boolean) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    const result = await runAtomCommand(
      appAtomRegistry,
      serverEnvironment.setScheduledTaskEnabled,
      { environmentId, input: { id: row.id, enabled } },
      { label: "GOAT Bot routine enabled", reportFailure: false },
    );
    setBusy(false);
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      const failure = squashAtomCommandFailure(result);
      setError(failure instanceof Error ? failure.message : String(failure));
    }
  };
  return (
    <View
      className="gap-1 border-b border-border py-2"
      onLayout={
        props.onLayout ? (event) => props.onLayout?.(event.nativeEvent.layout.y) : undefined
      }
    >
      <View className="flex-row items-center gap-3">
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ expanded }}
          onPress={() => setExpanded((value) => !value)}
          className="min-h-[44px] flex-1 justify-center gap-1"
        >
          <Text className="font-semibold text-foreground">{row.title}</Text>
          <View className="flex-row flex-wrap items-center gap-1.5">
            <MobileBotMetaChip icon="clock" label={row.scheduleText} />
            <Text className="text-xs text-foreground-muted">{row.nextText}</Text>
          </View>
          <View className="flex-row items-center gap-1.5">
            <MobileBotSvgIcon
              name={row.lastFailed ? "alert-circle" : "check-circle"}
              size={14}
              colorClassName={row.lastFailed ? "accent-danger-foreground" : "accent-icon-muted"}
            />
            <Text
              className={
                row.lastFailed ? "text-xs text-danger-foreground" : "text-xs text-foreground-muted"
              }
            >
              {row.lastText}
            </Text>
          </View>
        </Pressable>
        <ThemedSwitch
          accessibilityLabel={`${row.enabled ? "Pause" : "Resume"} ${row.title}`}
          disabled={busy || !canOperate || (row.workTrigger && !canManageTrigger)}
          value={row.enabled}
          onValueChange={(enabled) => void toggle(enabled)}
        />
      </View>
      {props.task ? (
        <MobileRoutineRunStrip
          environmentId={environmentId}
          task={props.task}
          title={row.title}
          botName={props.botName}
        />
      ) : null}
      {expanded ? <Text className="text-foreground-muted">{row.prompt}</Text> : null}
      {webhook ? (
        <Text className="text-foreground-muted">
          {row.enabled
            ? row.workTrigger
              ? gt("Signed deliveries to the webhook URL start work in its project.")
              : gt("Deliveries to the webhook URL start this routine.")
            : gt("Resume this trigger to run it on incoming deliveries.")}{" "}
          {row.workTrigger
            ? gt("Manage the URL and signing secret on web or desktop.")
            : null}
        </Text>
      ) : null}
      {showRun ? (
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ disabled: running }}
          disabled={running}
          onPress={requestRunNow}
          className="min-h-[44px] self-start justify-center rounded-full border border-border bg-grouped-card px-3.5 py-2 active:opacity-75"
        >
          <Text className="text-sm font-medium text-foreground">{gt("Run now")}</Text>
        </Pressable>
      ) : null}
      {error !== null ? (
        <Text accessibilityRole="alert" className="text-danger-foreground">
          {row.enabled
            ? gt("Couldn't pause this routine: {error}", { error })
            : gt("Couldn't resume this routine: {error}", { error })}
        </Text>
      ) : null}
      {runError !== null ? (
        <Text accessibilityRole="alert" className="text-danger-foreground">
          {gt("Couldn't run this routine: {error}", { error: runError })}
        </Text>
      ) : null}
    </View>
  );
}

/** Runs failed or stopped work again; each tap is its own request and the server may refuse. */
