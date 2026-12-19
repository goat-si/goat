import { useAtomValue } from "@effect/atom-react";
import { botRoutineRows, type BotRoutineRow } from "@goat2/client-runtime/scheduledTasks";
import {
  isAtomCommandInterrupted,
  runAtomCommand,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId, ScheduledTask, ThreadId } from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { Fragment, useRef, useState } from "react";
import { Pressable, Text, View } from "react-native";

import * as Dialog from "../../components/ui/Dialog";
import { ThemedSwitch } from "../../components/ui/ThemedSwitch";
import { useSafeGT } from "../../i18n/safeGT";
import { useNowMinuteMs } from "../../lib/clock";
import { appAtomRegistry } from "../../state/atom-registry";
import { useEnvironments } from "../../state/environments";
import { useHostRoutineCrud } from "../../state/hostRoutineCrud";
import { serverEnvironment } from "../../state/server";
import {
  buildRoutineRunConfirmationCopy,
  isGoat2PairedPhonePresentation,
} from "../routines/operationalRoutines";
import { MobileBotCheckInForm } from "./MobileBotCheckInForm";
import type { MobileCheckInDraft, MobileCheckInDraftUpdate } from "./mobileCheckInDraft";
import type { MobileBotSettingsPage } from "./mobileBotSuggestions";
import { MobileBotCardDivider } from "./mobileBotHomeLayout";
import { MobileBotPanelEmpty } from "./MobileBotPanelEmpty";
import { mobileBotRoutineEntry } from "./mobileBotRoutineEntry";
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
  /** Opens a Settings page over the chat (Back returns to this bot); absent while it cannot. */
  readonly onOpenSettings?: ((page: MobileBotSettingsPage) => void) | undefined;
}) {
  const { environmentId, botName } = props;
  const gt = useSafeGT();
  const { presentationById } = useEnvironments();
  const environmentPresentation = environmentId ? presentationById?.get(environmentId) : undefined;
  const isGoat2Phone = isGoat2PairedPhonePresentation(environmentPresentation);
  const mobileRoutineCrud = useHostRoutineCrud(environmentId);
  const canWrite = useAtomValue(
    environmentId === null
      ? NO_ROUTINE_WRITE
      : serverEnvironment.upsertScheduledTask.permissionAtom(environmentId),
  );
  const supportsRoutineCrud = isGoat2Phone && mobileRoutineCrud === true;
  const canManage = supportsRoutineCrud && canWrite;
  // One decision for the form, the empty card's next step and the desktop note; the section
  // header's New routine (MobileBotWork) follows the same rule: it shows whenever the chat can draft.
  const entry = mobileBotRoutineEntry(
    {
      goat2Phone: isGoat2Phone,
      presentationKnown: environmentId === null || environmentPresentation !== undefined,
      canDraft: props.onNewRoutine !== undefined,
    },
    botName,
    gt,
  );
  const machineLabel =
    environmentPresentation?.entry?.target?.label ??
    environmentPresentation?.serverConfig?.environment?.label ??
    botName;
  // The card keeps its own clock for "Next run in …", so a minute re-renders it alone, not Home.
  const now = useNowMinuteMs();
  const rows =
    props.tasks && props.botThreadId ? botRoutineRows(props.tasks, props.botThreadId, now) : [];
  const shown = props.showAll ? rows : rows.slice(0, 5);
  const listed = props.connected && !props.error && props.tasks !== null;
  const footnote = listed
    ? supportsRoutineCrud
      ? canWrite
        ? null
        : gt("Settings write permission is required on this device.")
      : entry.footnote
    : null;
  // Editing happens in Settings > Scheduled tasks, which Home opens over the chat (onOpenSettings).
  const editRoutine = (_task: ScheduledTask) => {
    if (!canManage || environmentId === null) return;
    props.onOpenSettings?.("SettingsScheduledTasks");
  };
  return (
    <>
      {(supportsRoutineCrud ? canWrite : entry.checkInForm) &&
      props.connected &&
      props.tasks &&
      environmentId &&
      props.botThreadId ? (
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
        shown.map((routine, index) => (
          // A hairline above every row but the first, so none meets the card's own edge.
          <Fragment key={routine.id}>
            {index > 0 ? <MobileBotCardDivider /> : null}
            <MobileRoutineRow
              environmentId={environmentId}
              row={routine}
              task={props.tasks?.find((task) => task.id === routine.id)}
              botName={botName}
              machineLabel={machineLabel}
              confirmRunOnMachine={isGoat2Phone}
              showCrudControls={supportsRoutineCrud}
              canManage={canManage}
              onEdit={editRoutine}
              onLayout={
                routine.id === props.focusRoutineId && props.onFocusedRowLayout
                  ? (y) => props.onFocusedRowLayout?.(y)
                  : undefined
              }
            />
          </Fragment>
        ))
      ) : (
        <MobileBotPanelEmpty title={gt("No routines yet")} next={entry.emptyNext} />
      )}
      {rows.length > 5 ? (
        <Pressable
          accessibilityRole="button"
          onPress={() => props.onShowAllChange(!props.showAll)}
          className="min-h-[44px] items-center justify-center"
        >
          <Text className="text-foreground">
            {props.showAll ? gt("Show less") : gt("Show more")}
          </Text>
        </Pressable>
      ) : null}
      {footnote !== null ? (
        <Text className="pb-3 text-xs text-foreground-muted">{footnote}</Text>
      ) : null}
    </>
  );
}

const TIMER_ROUTINE = Atom.make(true);
const NO_ROUTINE_WRITE = Atom.make(false);

function MobileRoutineRow(props: {
  readonly environmentId: EnvironmentId;
  readonly row: BotRoutineRow;
  /** The routine as listed, whose recent runs draw under its first line. */
  readonly task: ScheduledTask | undefined;
  readonly botName: string;
  readonly machineLabel: string;
  readonly confirmRunOnMachine: boolean;
  readonly showCrudControls: boolean;
  readonly canManage: boolean;
  readonly onEdit: (task: ScheduledTask) => void;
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
  const [deleteError, setDeleteError] = useState<string | null>(null);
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
  const deleteRoutine = async () => {
    if (busy || !props.canManage) return;
    setBusy(true);
    setDeleteError(null);
    const result = await runAtomCommand(
      appAtomRegistry,
      serverEnvironment.deleteScheduledTask,
      { environmentId, input: { id: row.id } },
      { label: "GOAT Bot routine delete", reportFailure: false },
    );
    setBusy(false);
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      const failure = squashAtomCommandFailure(result);
      setDeleteError(failure instanceof Error ? failure.message : String(failure));
    }
  };
  const requestDelete = () => {
    if (!props.canManage || busy) return;
    Dialog.confirm({
      title: gt("Delete routine?"),
      message: row.title,
      confirmText: gt("Delete"),
      cancelText: gt("Cancel"),
      destructive: true,
      onConfirm: () => void deleteRoutine(),
    });
  };
  return (
    <View
      className="gap-1 py-2"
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
          accessibilityLabel={
            row.enabled
              ? gt("Pause {title}", { title: row.title })
              : gt("Resume {title}", { title: row.title })
          }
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
            ? props.showCrudControls && props.canManage
              ? gt("Rotate its signing secret from Edit.")
              : gt("Manage the URL and signing secret on web or desktop.")
            : null}
        </Text>
      ) : null}
      {props.showCrudControls && props.task ? (
        <View className="flex-row flex-wrap gap-2">
          <MobileBotActionChip
            label={gt("Edit")}
            disabled={!props.canManage || busy}
            onPress={() => {
              if (props.task) props.onEdit(props.task);
            }}
          />
          <MobileBotActionChip
            label={gt("Delete")}
            disabled={!props.canManage || busy}
            onPress={requestDelete}
          />
        </View>
      ) : null}
      {showRun ? (
        <MobileBotActionChip label={gt("Run now")} disabled={running} onPress={requestRunNow} />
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
      {deleteError !== null ? (
        <Text accessibilityRole="alert" className="text-danger-foreground">
          {gt("Couldn't delete this routine: {error}", { error: deleteError })}
        </Text>
      ) : null}
    </View>
  );
}

/** Runs failed or stopped work again; each tap is its own request and the server may refuse. */
