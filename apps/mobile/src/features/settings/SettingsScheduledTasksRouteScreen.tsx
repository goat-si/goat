import { useScheduledTaskBase } from "./useScheduledTaskBase";
import { useFormattingLocale, useSafeGT } from "../../i18n/safeGT";
import * as Schema from "effect/Schema";
import {
  AuthOrchestrationOperateScope,
  AuthSettingsWriteScope,
  ScheduledTaskNotificationPolicy,
} from "@goat2/contracts";
import { FormField, SelectRow } from "./ScheduledTaskFormFields";
import { ScheduledTaskContextSections } from "./ScheduledTaskContextSections";
import { ScheduledTaskNotificationPolicySection } from "./ScheduledTaskNotificationPolicySection";
import { scheduledTaskRunPresentation } from "@goat2/client/scheduled-task-run";
import * as Dialog from "../../components/ui/Dialog";
import { useAtomValue } from "@effect/atom-react";
import { readEnvironmentScope, useEnvironmentsWithScope } from "../../state/session";
import type {
  EnvironmentId,
  ProjectId,
  ScheduledTask,
  ScheduledTaskUpsertInput,
} from "@goat2/contracts";
import {
  MAX_WEBHOOK_DELIVERY_AGE_MINUTES,
  MAX_WEBHOOK_FILTERS,
  resolveEnvironmentMachineKind,
} from "@goat2/contracts";
import { DateTimePicker } from "@expo/ui/community/datetime-picker";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
  type AtomCommandResult,
} from "@goat2/client-runtime/state/runtime";
import {
  parseMaxDeliveryAge,
  parseWebhookFilterDrafts,
} from "@goat2/client-runtime/scheduled-task-webhook";
import {
  DEFAULT_WEBHOOK_PROMPT,
  emptyWebhookFilterDraft,
  removeWebhookFilterDraft,
  WEBHOOK_FILTER_OPS,
  type WebhookFilterDraft,
} from "@goat2/client/scheduled-task-webhook";
import { scheduleTimeZoneLabel } from "@goat2/client-runtime/scheduledTasks";
import { useRef, useState, type ReactNode } from "react";
import { useNavigation, usePreventRemove } from "@react-navigation/native";
import type { NativeStackNavigationProp } from "@react-navigation/native-stack";
import { Platform, Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useScreenActive } from "../../lib/screenActivity";
import { useLiveClock } from "../../lib/useLiveClock";

import { Button } from "../../components/ui/Button";
import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView } from "../../components/ui/AppSymbol";
import {
  EnvironmentMachineSymbol,
  ENVIRONMENT_MACHINE_SYMBOLS,
} from "../../components/EnvironmentMachineSymbol";
import { Menu } from "../../components/ui/Menu";
import type { ComposerEditorSelection } from "../../components/ComposerEditor";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { ThemedSwitch } from "../../components/ui/ThemedSwitch";
import { webhookAddress } from "@goat2/client-runtime/webhook-address";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { withImplicitFastModeSelection } from "../../lib/providerOptions";
import { usePreparedConnection } from "../../state/session";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { useEnvironmentServerConfig } from "../../state/entities";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { withNativeGlassHeaderItem } from "../layout/native-glass-header-items";
import { useVoiceInputController } from "../voice-input/useVoiceInputController";
import { ScheduledTaskPromptField } from "./components/ScheduledTaskPromptField";
import {
  AndroidSettingsEnvironmentFilter,
  SettingsEnvironmentFilterHeader,
} from "./components/SettingsEnvironmentFilterHeader";
import { SettingsScreen } from "./components/SettingsScreen";
import { SettingsSection } from "./components/SettingsSection";
import { formatSettingsError } from "./components/settingsErrorCopy";
import { useSettingsEnvironmentFilter, type SettingsTarget } from "./settings-environment-filter";
import {
  editDraft,
  parseIntervalMinutes,
  scheduledTaskContextFields,
  scheduleFromDraft,
  type ScheduledTaskDraft as Draft,
} from "./scheduledTaskDraft";
import { settingsTargetsForProject } from "./settings-environment-filter.logic";
import { useScheduledTaskEditor } from "./scheduled-task-editor";
import {
  discardScheduledTaskEditor,
  markScheduledTaskEditorSaved,
  scheduledTaskEditorSessionAtom,
} from "./scheduled-task-editor-state";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  DAYS,
  describeSchedule,
  formatNextScheduledTaskRun,
  formatTime,
  localizedDayLabel,
  repeatLabel,
  scheduledMemoryAccess,
  timePickerValue,
} from "./scheduledTaskPresentation";
import { OperationalRoutinesSection } from "../routines/OperationalRoutinesSection";
import { WebhookSecretOnceSheet } from "./WebhookSecretOnceSheet";
import { PLAN_MODE_ENABLED } from "../../state/legacy-plan-mode";
import { useHostRoutineCrudCapabilities } from "../../state/hostRoutineCrud";
import {
  canCreateRoutinesInTargets,
  isGoat2PairedPhonePresentation,
} from "../routines/operationalRoutines";

const isNotificationPolicy = Schema.is(ScheduledTaskNotificationPolicy);

type ScheduledTaskRoutes = {
  SettingsScheduledTaskNew: undefined;
  SettingsScheduledTaskEdit: undefined;
  SettingsScheduledTaskModel: undefined;
  SettingsScheduledTaskBranch: undefined;
};

function WebhookFilterRows(props: {
  readonly filters: ReadonlyArray<WebhookFilterDraft>;
  readonly disabled: boolean;
  readonly onChange: (filters: ReadonlyArray<WebhookFilterDraft>) => void;
}) {
  const gt = useSafeGT();
  const update = (index: number, patch: Partial<WebhookFilterDraft>) =>
    props.onChange(
      props.filters.map((filter, at) => (at === index ? { ...filter, ...patch } : filter)),
    );
  return (
    <>
      {props.filters.map((filter, index) => (
        <View key={filter.id}>
          <View className="flex-row items-center gap-3 border-t border-border-subtle px-4 pt-3">
            <Text className="min-w-0 flex-1 text-sm text-foreground-muted">
              {gt("Filter {number}", { number: index + 1 })}
            </Text>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Remove filter {number}", { number: index + 1 })}
              disabled={props.disabled}
              hitSlop={8}
              onPress={() => props.onChange(removeWebhookFilterDraft(props.filters, filter.id))}
              className="active:opacity-70"
            >
              <SymbolView name="trash" size={16} tintColorClassName="accent-danger-foreground" />
            </Pressable>
          </View>
          <FormField
            label={gt("Path")}
            value={filter.path}
            placeholder="body.action"
            disabled={props.disabled}
            onChange={(path) => update(index, { path })}
          />
          <SelectRow
            label={gt("Test")}
            value={WEBHOOK_FILTER_OPS.find((option) => option.op === filter.op)?.label ?? ""}
            actions={WEBHOOK_FILTER_OPS.map((option) => ({
              id: option.op,
              title: option.label,
              state: option.op === filter.op ? ("on" as const) : undefined,
            }))}
            onSelect={(id) => {
              const known = WEBHOOK_FILTER_OPS.find((option) => option.op === id);
              if (known) update(index, { op: known.op });
            }}
          />
          {filter.op === "exists" ? null : (
            <FormField
              label={filter.op === "in" ? gt("Values, comma-separated") : gt("Value")}
              value={filter.value}
              placeholder={filter.op === "in" ? "opened, reopened" : "opened"}
              disabled={props.disabled}
              onChange={(value) => update(index, { value })}
            />
          )}
        </View>
      ))}
      {props.filters.length < MAX_WEBHOOK_FILTERS ? (
        <Pressable
          accessibilityRole="button"
          disabled={props.disabled}
          onPress={() => props.onChange([...props.filters, emptyWebhookFilterDraft()])}
          className="min-h-14 flex-row items-center gap-3 border-t border-border-subtle px-4 py-3 active:opacity-70"
        >
          <Text className="min-w-0 flex-1 text-lg text-foreground">{gt("Add filter")}</Text>
          <SymbolView name="plus" size={16} tintColorClassName="accent-icon" />
        </Pressable>
      ) : null}
      {props.filters.length > 0 ? (
        <Text className="px-4 pb-3 text-sm text-foreground-muted">
          {gt(
            "Runs only when every filter matches. Other requests are logged as filtered. Separate “is one of” values with commas; a value can't contain a comma.",
          )}
        </Text>
      ) : null}
    </>
  );
}

export function SettingsScheduledTasksRouteScreen() {
  const gt = useSafeGT();
  // Next-run labels tick each minute only while this screen is focused and the app is active.
  const [now] = useLiveClock(useScreenActive(), Date.now);
  const { availableTargets, selectedTargets, selectedProjectKey, projectGroups } =
    useSettingsEnvironmentFilter();
  const selectedGroup = projectGroups.find((group) => group.key === selectedProjectKey);
  const visibleEnvironments = settingsTargetsForProject(
    selectedTargets,
    selectedProjectKey === null ? null : selectedGroup,
  );
  const routineCrud = useHostRoutineCrudCapabilities(
    visibleEnvironments.map((target) => target.environmentId),
  );
  const writableEnvironments = useEnvironmentsWithScope(
    visibleEnvironments,
    AuthSettingsWriteScope,
  );
  const canUseRoutineTarget = (target: SettingsTarget) =>
    !isGoat2PairedPhonePresentation(target) ||
    (routineCrud.get(target.environmentId) === true &&
      writableEnvironments.has(target.environmentId));
  const canCreate = canCreateRoutinesInTargets(visibleEnvironments, canUseRoutineTarget);
  const { startEditor, draftForEnvironment } = useScheduledTaskEditor();
  const navigation = useNavigation<NativeStackNavigationProp<ScheduledTaskRoutes>>();
  const insets = useSafeAreaInsets();
  const newTask = () => {
    if (!canCreate) return;
    const target = visibleEnvironments.find(canUseRoutineTarget);
    if (!target) return;
    startEditor({
      environmentId: target.environmentId,
      environmentLabel: target.label,
      draft: draftForEnvironment(target.environmentId),
    });
    navigation.navigate("SettingsScheduledTaskNew");
  };

  return (
    <>
      <SettingsEnvironmentFilterHeader
        trailingItems={
          canCreate
            ? [
                withNativeGlassHeaderItem({
                  type: "button",
                  label: "",
                  accessibilityLabel: gt("New task"),
                  icon: { type: "sfSymbol", name: "plus" } as const,
                  disabled: visibleEnvironments.length === 0,
                  onPress: newTask,
                }),
              ]
            : []
        }
      />
      <SettingsScreen
        title={gt("Scheduled Tasks")}
        trailing={
          <View className="flex-row items-center">
            <AndroidSettingsEnvironmentFilter />
            {canCreate ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("New task")}
                accessibilityState={{ disabled: visibleEnvironments.length === 0 }}
                disabled={visibleEnvironments.length === 0}
                onPress={newTask}
                className="size-[44px] items-center justify-center rounded-full disabled:opacity-50"
              >
                <SymbolView name="plus" size={22} tintColorClassName="accent-icon" />
              </Pressable>
            ) : null}
          </View>
        }
      >
        <ScrollView
          keyboardShouldPersistTaps="handled"
          keyboardDismissMode="on-drag"
          contentInsetAdjustmentBehavior="automatic"
          showsVerticalScrollIndicator={false}
          className="flex-1"
          contentContainerClassName="gap-5 px-5 pt-4"
          contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
        >
          {visibleEnvironments.length > 0 ? (
            visibleEnvironments.map((environment) => {
              const projectIds =
                selectedProjectKey === null
                  ? null
                  : (selectedGroup?.members
                      .filter(
                        (member) => member.project.environmentId === environment.environmentId,
                      )
                      .map((member) => member.project.id) ?? []);
              if (isGoat2PairedPhonePresentation(environment)) {
                if (routineCrud.get(environment.environmentId) === true) {
                  return (
                    <EnvironmentTasks
                      key={environment.environmentId}
                      environment={environment}
                      now={now}
                      projectIds={projectIds}
                      goat2Phone
                      mobileRoutineCrud
                      onEdit={(task) => {
                        startEditor({
                          environmentId: environment.environmentId,
                          environmentLabel: environment.label,
                          draft: editDraft(task),
                        });
                        navigation.navigate("SettingsScheduledTaskEdit");
                      }}
                    />
                  );
                }
                return (
                  <OperationalRoutinesSection
                    key={environment.environmentId}
                    environment={environment}
                    now={now}
                    projectIds={projectIds}
                  />
                );
              }
              return (
                <EnvironmentTasks
                  key={environment.environmentId}
                  environment={environment}
                  now={now}
                  projectIds={projectIds}
                  onEdit={(task) => {
                    startEditor({
                      environmentId: environment.environmentId,
                      environmentLabel: environment.label,
                      draft: editDraft(task),
                    });
                    navigation.navigate("SettingsScheduledTaskEdit");
                  }}
                />
              );
            })
          ) : (
            <Text className="px-2 text-base text-foreground-muted">
              {availableTargets.length === 0
                ? gt("Connect an environment to view and create scheduled tasks.")
                : gt("No environments match these filters. Change the filter above.")}
            </Text>
          )}
        </ScrollView>
      </SettingsScreen>
    </>
  );
}

// The "New task" action and takeScheduledTaskNewLink clear the editor before
// this screen opens, so it starts from the default target.
export function SettingsScheduledTaskNewRouteScreen() {
  const gt = useSafeGT();
  return <SettingsScheduledTaskEditorScreen title={gt("New scheduled task")} />;
}

export function SettingsScheduledTaskEditRouteScreen() {
  const gt = useSafeGT();
  return <SettingsScheduledTaskEditorScreen title={gt("Edit scheduled task")} />;
}

function SettingsScheduledTaskEditorScreen({ title }: { readonly title: string }) {
  const gt = useSafeGT();
  const taskEditor = useScheduledTaskEditor();
  const { editor, voiceOwnerKey, readEditor, setEditor, hasChanges, draftForEnvironment } =
    taskEditor;
  const { availableTargets: allTargets } = useSettingsEnvironmentFilter();
  const routineCrud = useHostRoutineCrudCapabilities(
    allTargets.map((target) => target.environmentId),
  );
  const writableEnvironments = useEnvironmentsWithScope(allTargets, AuthSettingsWriteScope);
  const availableTargets = allTargets.filter(
    (target) =>
      !isGoat2PairedPhonePresentation(target) ||
      (routineCrud.get(target.environmentId) === true &&
        writableEnvironments.has(target.environmentId)),
  );
  const editorTarget = editor
    ? allTargets.find((target) => target.environmentId === editor.environmentId)
    : undefined;
  const goat2Phone = isGoat2PairedPhonePresentation(editorTarget);
  const mobileRoutineCrud = editor ? (routineCrud.get(editor.environmentId) ?? null) : null;
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  // Set once the save lands, so the removal guard lets the editor close.
  const saved = useRef(false);
  const ownerKey = editor ? `${voiceOwnerKey}:${editor.environmentId}` : null;
  const prompt = editor?.draft.prompt ?? "";
  const [selectionState, setSelectionState] = useState<{
    readonly ownerKey: string | null;
    readonly selection: ComposerEditorSelection;
  } | null>(null);
  const selection =
    selectionState?.ownerKey === ownerKey
      ? selectionState.selection
      : { start: prompt.length, end: prompt.length };
  const setSelection = (next: ComposerEditorSelection) =>
    setSelectionState({ ownerKey, selection: next });
  const setPrompt = (next: string) =>
    setEditor((current) =>
      current
        ? {
            ...current,
            draft: { ...current.draft, prompt: next },
          }
        : current,
    );
  const voiceInput = useVoiceInputController({
    ownerKey,
    environmentId: editor?.environmentId ?? null,
    label: editor?.draft.title.trim() || title,
    subscribeToDraftChanges: (onChange) =>
      appAtomRegistry.subscribe(scheduledTaskEditorSessionAtom, onChange),
    selection,
    readDraftMessage: () => {
      const current = readEditor();
      if (current?.environmentId !== editor?.environmentId) return null;
      return current?.draft.prompt ?? null;
    },
    onChangeSelection: setSelection,
    onChangeDraftMessage: (text) => {
      if (readEditor()?.environmentId === editor?.environmentId) setPrompt(text);
    },
    disabled: taskEditor.saving,
  });
  const preventRemove = hasChanges || taskEditor.saving;
  usePreventRemove(preventRemove, ({ data }) => {
    if (saved.current) {
      navigation.dispatch(data.action);
      return;
    }
    if (taskEditor.saving) {
      Dialog.alert(gt("Saving task"), gt("Wait for the task to finish saving before leaving."));
      return;
    }
    Dialog.alert(gt("Discard changes?"), gt("Your unsaved changes will be lost."), [
      { text: gt("Keep editing"), style: "cancel" },
      {
        text: gt("Discard changes"),
        style: "destructive",
        onPress: () => {
          if (voiceInput.isBusy) voiceInput.cancel();
          discardScheduledTaskEditor();
          navigation.dispatch(data.action);
        },
      },
    ]);
  });
  return (
    <SettingsScreen title={title}>
      {Platform.OS === "ios" ? (
        <NativeStackScreenOptions
          options={{
            headerBackVisible: false,
            gestureEnabled: !preventRemove,
            // Native Back pops before removal guards; a bar action lets the guard run first.
            unstable_headerLeftItems: () => [
              withNativeGlassHeaderItem({
                type: "button",
                label: "",
                accessibilityLabel: gt("Back"),
                icon: { type: "sfSymbol", name: "chevron.backward" },
                onPress: () => navigation.goBack(),
              }),
            ],
          }}
        />
      ) : null}
      <ScrollView
        keyboardShouldPersistTaps="handled"
        keyboardDismissMode="on-drag"
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-5 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
      >
        {editor ? (
          <TaskForm
            key={editor.environmentId}
            environmentId={editor.environmentId}
            environmentLabel={
              availableTargets.find((target) => target.environmentId === editor.environmentId)
                ?.label ?? editor.environmentLabel
            }
            availableTargets={availableTargets}
            goat2Phone={goat2Phone}
            mobileRoutineCrud={mobileRoutineCrud}
            draft={editor.draft}
            saving={taskEditor.saving}
            setSaving={taskEditor.setSaving}
            dictationPending={voiceInput.blocksSubmission}
            promptField={
              <ScheduledTaskPromptField
                value={prompt}
                onChange={setPrompt}
                selection={selection}
                onChangeSelection={setSelection}
                disabled={taskEditor.saving}
                voiceInput={voiceInput}
              />
            }
            setDraft={(draft) => {
              if (!taskEditor.saving) setEditor({ ...editor, draft });
            }}
            onSaved={() => {
              saved.current = true;
              markScheduledTaskEditorSaved();
              if (navigation.isFocused()) navigation.goBack();
            }}
            onChangeEnvironment={(target) => {
              if (target.environmentId === editor.environmentId) return;
              setEditor({
                environmentId: target.environmentId,
                environmentLabel: target.label,
                draft: {
                  ...draftForEnvironment(target.environmentId),
                  title: editor.draft.title,
                  prompt: editor.draft.prompt,
                  schedule: editor.draft.schedule,
                  enabled: editor.draft.enabled,
                },
              });
            }}
          />
        ) : (
          <Text className="px-2 text-base text-foreground-muted">
            {availableTargets.length === 0
              ? gt("Connect an environment to create a scheduled task.")
              : gt(
                  "No environments match the current filters. Change the filters to create a task.",
                )}
          </Text>
        )}
      </ScrollView>
    </SettingsScreen>
  );
}

export function TaskForm({
  environmentId,
  environmentLabel,
  availableTargets,
  goat2Phone,
  mobileRoutineCrud,
  draft,
  saving,
  setSaving,
  dictationPending,
  promptField,
  setDraft,
  onSaved,
  onChangeEnvironment,
}: {
  readonly environmentId: EnvironmentId;
  readonly environmentLabel: string;
  readonly availableTargets: readonly SettingsTarget[];
  readonly goat2Phone: boolean;
  readonly mobileRoutineCrud: boolean | null;
  readonly draft: Draft;
  readonly saving: boolean;
  readonly setSaving: (saving: boolean) => void;
  readonly dictationPending: boolean;
  readonly promptField: ReactNode;
  readonly setDraft: (draft: Draft) => void;
  readonly onSaved: () => void;
  readonly onChangeEnvironment: (target: SettingsTarget) => void;
}) {
  const gt = useSafeGT();
  const formattingLocale = useFormattingLocale();
  const navigation = useNavigation<NativeStackNavigationProp<ScheduledTaskRoutes>>();
  const tasks = useEnvironmentQuery(
    serverEnvironment.scheduledTasksLive({ environmentId, input: {} }),
  );
  const { projects, baseLoading, worktreeBase } = useScheduledTaskBase(environmentId, draft);
  const config = useEnvironmentServerConfig(environmentId);
  const threadModes = config?.environment?.capabilities?.scheduledTaskThreadModes === true;
  const canWrite = useAtomValue(
    serverEnvironment.upsertScheduledTask.permissionAtom(environmentId),
  );
  const canManage = canWrite && (!goat2Phone || mobileRoutineCrud === true);
  const webhookReadOnly = goat2Phone && draft.task?.schedule.type === "webhook";
  const upsert = useAtomCommand(serverEnvironment.upsertScheduledTask, {
    label: "scheduled task upsert",
    reportFailure: false,
  });
  const submissionPending = useRef(false);
  const [timePickerOpen, setTimePickerOpen] = useState(false);
  const taskMissing =
    draft.task !== null &&
    tasks.data !== null &&
    !tasks.data.tasks.some((task) => task.id === draft.task?.id);
  const runAtZone = scheduleTimeZoneLabel(tasks.data?.timeZone);
  const environmentUnavailable = !availableTargets.some(
    (target) => target.environmentId === environmentId,
  );

  const failure = (title: string, result: AtomCommandResult<unknown, unknown>) => {
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      Dialog.alert(title, String(squashAtomCommandFailure(result)));
    }
  };

  const save = async () => {
    if (
      !canManage ||
      webhookReadOnly ||
      !readEnvironmentScope(environmentId, AuthOrchestrationOperateScope) ||
      submissionPending.current ||
      saving ||
      dictationPending ||
      taskMissing ||
      environmentUnavailable ||
      baseLoading
    )
      return;
    // Preserve signatures edited on other clients by sending the task's current value.
    const liveTask = tasks.data?.tasks.find((task) => task.id === draft.task?.id);
    const schedule = scheduleFromDraft(
      draft.schedule.mode === "webhook" && liveTask?.schedule.type === "webhook"
        ? { ...draft.schedule, signature: liveTask.schedule.signature }
        : draft.schedule,
    );
    if (
      draft.schedule.mode === "webhook" &&
      parseMaxDeliveryAge(draft.schedule.maxDeliveryAgeMinutes) === undefined
    ) {
      Dialog.alert(
        gt("Invalid age limit"),
        gt("Enter whole minutes from 1 to {max}, or leave it blank.", {
          max: MAX_WEBHOOK_DELIVERY_AGE_MINUTES,
        }),
      );
      return;
    }
    const parsedFilters = parseWebhookFilterDrafts(draft.schedule.filters);
    if (draft.schedule.mode === "webhook" && "error" in parsedFilters) {
      Dialog.alert(gt("Invalid filter"), parsedFilters.error);
      return;
    }
    if (draft.schedule.mode === "webhook" && schedule === null) {
      Dialog.alert(
        gt("Invalid webhook settings"),
        gt(
          "Each dedupe key must contain a valid request placeholder. The coalesce window must be whole seconds from 10 to 3600, or blank.",
        ),
      );
      return;
    }
    const context = scheduledTaskContextFields(
      { ...draft, baseRef: worktreeBase },
      projects.map((project) => project.id),
    );
    if (!draft.title.trim() || !draft.prompt.trim() || !schedule || context.kind === "incomplete") {
      Dialog.alert(
        gt("Incomplete task"),
        gt("Add a name, prompt, project, model, valid schedule, and checkout path if needed."),
      );
      return;
    }
    if (context.kind === "project_unavailable") {
      Dialog.alert(gt("Project unavailable"), gt("Choose a project in this environment."));
      return;
    }
    const input: ScheduledTaskUpsertInput = {
      ...(draft.task ? { id: draft.task.id, requireExisting: true } : {}),
      // A GOAT 2 host's edit sends only what changed since the editor opened the task.
      ...(draft.task && goat2Phone ? { baselineTask: draft.task } : {}),
      title: draft.title.trim(),
      prompt: draft.prompt.trim(),
      projectId: context.projectId,
      modelSelection: withImplicitFastModeSelection(
        context.modelSelection,
        config?.providers ?? [],
      ),
      schedule,
      enabled: draft.enabled,
      ...(isNotificationPolicy(draft.notificationPolicy)
        ? { notificationPolicy: draft.notificationPolicy }
        : {}),
      threadId: draft.task?.threadId ?? null,
      ...(threadModes ? { threadMode: draft.threadMode } : {}),
      workspaceStrategy: context.workspaceStrategy,
      runtimeMode: draft.runtimeMode,
      // Plan mode is off (owner 2026-12-05): a task saved in plan is saved back as default.
      interactionMode: PLAN_MODE_ENABLED ? (draft.task?.interactionMode ?? "default") : "default",
      creationSource: draft.task?.creationSource ?? "mobile",
    };
    submissionPending.current = true;
    setSaving(true);
    const result = await upsert({ environmentId, input });
    setSaving(false);
    if (result._tag === "Failure") {
      submissionPending.current = false;
      failure(gt("Could not save task"), result);
      return;
    }
    if (
      input.notificationPolicy !== undefined &&
      result.value.task.notificationPolicy !== input.notificationPolicy
    ) {
      submissionPending.current = false;
      Dialog.alert(
        gt("Unsupported environment"),
        gt("This environment did not save the notification policy. Update it and try again."),
      );
      return;
    }
    onSaved();
  };

  return (
    <View className="gap-5">
      <View
        className="gap-5"
        pointerEvents={saving ? "none" : "auto"}
        accessibilityElementsHidden={saving}
        importantForAccessibility={saving ? "no-hide-descendants" : "auto"}
      >
        {taskMissing ? (
          <Text className="px-1 text-base text-danger-foreground">
            {gt("This task no longer exists.")}
          </Text>
        ) : null}

        {environmentUnavailable ? (
          <Text className="px-1 text-base text-danger-foreground">
            {gt("This environment is disconnected. Reconnect before saving.")}
          </Text>
        ) : null}
        <SettingsSection>
          <SelectRow
            label={gt("Runs on")}
            value={environmentLabel}
            valueIcon={
              <EnvironmentMachineSymbol
                kind={resolveEnvironmentMachineKind(config)}
                size={18}
                tintColorClassName="accent-foreground-muted"
              />
            }
            actions={
              draft.task || saving || dictationPending
                ? []
                : availableTargets.map((target) => ({
                    id: target.environmentId,
                    title: target.label,
                    image:
                      ENVIRONMENT_MACHINE_SYMBOLS[
                        resolveEnvironmentMachineKind(target.serverConfig)
                      ],
                    state: target.environmentId === environmentId ? "on" : undefined,
                  }))
            }
            onSelect={(id) => {
              const target = availableTargets.find((entry) => entry.environmentId === id);
              if (target) onChangeEnvironment(target);
            }}
          />
        </SettingsSection>
        <SettingsSection title={gt("Task")}>
          <FormField
            label={gt("Name")}
            disabled={saving}
            value={draft.title}
            placeholder={gt("Check for issues")}
            onChange={(title) => setDraft({ ...draft, title })}
          />
          {promptField}
        </SettingsSection>

        <ScheduledTaskContextSections
          draft={draft}
          setDraft={setDraft}
          config={config}
          projects={projects}
          saving={saving}
          locked={saving || dictationPending || environmentUnavailable}
          onPickModel={() => navigation.navigate("SettingsScheduledTaskModel")}
          onPickBranch={() => navigation.navigate("SettingsScheduledTaskBranch")}
          baseBranch={baseLoading ? null : worktreeBase}
          fixedRunContext={goat2Phone === true}
        />

        <SettingsSection title={gt("Schedule")}>
          <View className="px-4 py-3">
            <SegmentedControl
              options={
                webhookReadOnly
                  ? [{ value: "webhook" as const, label: gt("On webhook") }]
                  : [
                      { value: "fixed_time" as const, label: gt("At a time") },
                      { value: "interval" as const, label: gt("Interval") },
                      ...(!goat2Phone
                        ? [{ value: "webhook" as const, label: gt("On webhook") }]
                        : []),
                    ]
              }
              selected={draft.schedule.mode}
              onSelect={(mode) => {
                setTimePickerOpen(false);
                setDraft({
                  ...draft,
                  prompt:
                    mode === "webhook" && !draft.prompt.trim()
                      ? DEFAULT_WEBHOOK_PROMPT
                      : draft.prompt,
                  schedule: { ...draft.schedule, mode },
                });
              }}
            />
          </View>
          {draft.schedule.mode === "fixed_time" ? (
            <>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Time, {time}", {
                  time: `${formatTime(draft.schedule.timeOfDay, formattingLocale)}${runAtZone ? ` ${runAtZone}` : ""}`,
                })}
                onPress={() => setTimePickerOpen((open) => !open)}
                className="min-h-14 flex-row items-center gap-3 border-t border-border-subtle px-4 py-3 active:opacity-70"
              >
                <Text className="text-lg text-foreground">{gt("Time")}</Text>
                <Text className="min-w-0 flex-1 text-right text-base text-foreground-muted">
                  {formatTime(draft.schedule.timeOfDay, formattingLocale)}
                  {runAtZone ? ` ${runAtZone}` : ""}
                </Text>
                <SymbolView
                  name="chevron.right"
                  size={14}
                  tintColorClassName="accent-chevron"
                  type="monochrome"
                />
              </Pressable>
              {timePickerOpen ? (
                <DateTimePicker
                  value={timePickerValue(draft.schedule.timeOfDay)}
                  mode="time"
                  display={Platform.OS === "ios" ? "spinner" : "default"}
                  onDismiss={() => setTimePickerOpen(false)}
                  onValueChange={(_, selected) => {
                    if (Platform.OS === "android") setTimePickerOpen(false);
                    const timeOfDay = `${String(selected.getHours()).padStart(2, "0")}:${String(selected.getMinutes()).padStart(2, "0")}`;
                    setDraft({ ...draft, schedule: { ...draft.schedule, timeOfDay } });
                  }}
                />
              ) : null}
              <SelectRow
                label={gt("Repeat")}
                value={repeatLabel(draft.schedule.weekdays, gt)}
                borderTop
                actions={[
                  {
                    id: "every_day",
                    title: gt("Every day"),
                    state: draft.schedule.weekdays.length === 7 ? "on" : undefined,
                  },
                  {
                    id: "weekdays",
                    title: gt("Weekdays"),
                    state:
                      draft.schedule.weekdays.length === 5 &&
                      [1, 2, 3, 4, 5].every((d) => draft.schedule.weekdays.includes(d))
                        ? "on"
                        : undefined,
                  },
                  ...DAYS.map((day) => ({
                    id: String(day.index),
                    title: localizedDayLabel(day.index, gt),
                    attributes: { keepsMenuPresented: true },
                    state: draft.schedule.weekdays.includes(day.index)
                      ? ("on" as const)
                      : undefined,
                  })),
                ]}
                onSelect={(id) => {
                  const weekdays =
                    id === "every_day"
                      ? DAYS.map((day) => day.index)
                      : id === "weekdays"
                        ? [1, 2, 3, 4, 5]
                        : (() => {
                            const day = DAYS.find((item) => String(item.index) === id);
                            if (!day) return draft.schedule.weekdays;
                            return draft.schedule.weekdays.includes(day.index)
                              ? draft.schedule.weekdays.filter((index) => index !== day.index)
                              : [...draft.schedule.weekdays, day.index];
                          })();
                  setDraft({ ...draft, schedule: { ...draft.schedule, weekdays } });
                }}
              />
            </>
          ) : draft.schedule.mode === "webhook" ? (
            <>
              <WebhookScheduleDetails
                environmentId={environmentId}
                // Use the live row for rotated URLs; hide the URL once a loaded list no longer contains the task.
                task={
                  tasks.data
                    ? (tasks.data.tasks.find((task) => task.id === draft.task?.id) ?? null)
                    : draft.task
                }
                signatureConfigured={draft.schedule.signature !== null}
                disabled={!canManage || saving || environmentUnavailable}
                goat2Phone={goat2Phone}
              />
              <FormField
                label={gt("Skip requests older than (minutes)")}
                value={draft.schedule.maxDeliveryAgeMinutes}
                placeholder={gt("Run every request")}
                keyboardType="number-pad"
                disabled={saving}
                borderTop
                onChange={(maxDeliveryAgeMinutes) =>
                  setDraft({ ...draft, schedule: { ...draft.schedule, maxDeliveryAgeMinutes } })
                }
              />
              <WebhookFilterRows
                filters={draft.schedule.filters}
                disabled={saving}
                onChange={(filters) =>
                  setDraft({ ...draft, schedule: { ...draft.schedule, filters } })
                }
              />
              <FormField
                label={gt("Duplicate request key")}
                value={draft.schedule.replayKey}
                placeholder="{{headers.delivery-id}}"
                disabled={saving}
                borderTop
                onChange={(replayKey) =>
                  setDraft({ ...draft, schedule: { ...draft.schedule, replayKey } })
                }
              />
              <Text className="px-4 pb-3 text-sm text-foreground-muted">
                {gt("Requests with the same key run only once within 7 days.")}
              </Text>
              <FormField
                label={gt("Coalesce key template")}
                value={draft.schedule.coalesceKey}
                placeholder="{{body.id}}"
                disabled={saving}
                borderTop
                onChange={(coalesceKey) =>
                  setDraft({ ...draft, schedule: { ...draft.schedule, coalesceKey } })
                }
              />
              <FormField
                label={gt("Coalesce window (seconds, 10–3600)")}
                value={draft.schedule.coalesceWindowSeconds}
                placeholder="120"
                keyboardType="number-pad"
                disabled={saving}
                borderTop
                onChange={(coalesceWindowSeconds) =>
                  setDraft({ ...draft, schedule: { ...draft.schedule, coalesceWindowSeconds } })
                }
              />
              <Text className="px-4 pb-3 text-sm text-foreground-muted">
                {gt(
                  "Coalescing runs the latest payload when the window from the first delivery closes. Empty keys run normally.",
                )}
              </Text>
            </>
          ) : (
            <>
              <FormField
                label={gt("Minutes between runs")}
                value={draft.schedule.intervalMinutes}
                keyboardType="decimal-pad"
                disabled={saving}
                borderTop
                onChange={(intervalMinutes) =>
                  setDraft({ ...draft, schedule: { ...draft.schedule, intervalMinutes } })
                }
              />
              {!(parseIntervalMinutes(draft.schedule.intervalMinutes) >= 1) ? (
                <Text className="px-4 pb-3 text-sm text-danger-foreground">
                  {gt("Intervals must be at least 1 minute. Update this interval before saving.")}
                </Text>
              ) : draft.task?.schedule.type === "interval" &&
                draft.task.schedule.everyMs < 60_000 ? (
                <Text className="px-4 pb-3 text-sm text-foreground-muted">
                  {gt(
                    "This task previously ran more than once per minute. Saving requires an interval of at least 1 minute.",
                  )}
                </Text>
              ) : null}
            </>
          )}
          <ScheduledTaskNotificationPolicySection
            draft={draft}
            threadModes={threadModes}
            disabled={saving}
            onChange={setDraft}
          />
          <View className="min-h-14 flex-row items-center gap-3 border-t border-border-subtle px-4 py-3">
            <Text className="min-w-0 flex-1 text-lg text-foreground">{gt("Enabled")}</Text>
            <ThemedSwitch
              accessibilityLabel={gt("Task enabled")}
              value={draft.enabled}
              onValueChange={(enabled) => setDraft({ ...draft, enabled })}
            />
          </View>
        </SettingsSection>
        {draft.schedule.mode === "fixed_time" ? (
          <Text className="px-2 text-sm text-foreground-muted">
            {gt("Time uses the environment's time zone, which may differ from your phone's.")}
          </Text>
        ) : null}
        {webhookReadOnly ? (
          <Text className="px-2 text-sm text-foreground-muted">
            {gt("This host supports rotating this webhook's URL, but not editing its schedule.")}
          </Text>
        ) : null}
      </View>
      <Button
        tone="primary"
        fullWidth
        loading={saving}
        disabled={
          !canManage ||
          webhookReadOnly ||
          dictationPending ||
          taskMissing ||
          environmentUnavailable ||
          baseLoading
        }
        onPress={() => void save()}
        label={saving ? gt("Saving…") : draft.task ? gt("Save changes") : gt("Create task")}
      />
    </View>
  );
}

export function WebhookScheduleDetails({
  environmentId,
  task,
  signatureConfigured,
  disabled,
  goat2Phone = false,
}: {
  readonly environmentId: EnvironmentId;
  readonly task: ScheduledTask | null;
  readonly signatureConfigured: boolean;
  readonly disabled: boolean;
  /**
   * A paired phone on a GOAT 2 host rotates only a signed routine's signing secret (shown once);
   * the URL token rotates at the desktop. Other hosts keep URL rotation.
   */
  readonly goat2Phone?: boolean;
}) {
  const gt = useSafeGT();
  const [rotating, setRotating] = useState(false);
  const [webhookSecretOnce, setWebhookSecretOnce] = useState<string | null>(null);
  const [secretAlreadyRevealed, setSecretAlreadyRevealed] = useState(false);
  const rotateUrl = useAtomCommand(serverEnvironment.rotateScheduledTaskWebhookToken, {
    label: "scheduled task rotate webhook token",
    reportFailure: false,
  });
  const rotateSecret = useAtomCommand(serverEnvironment.rotateScheduledTaskWebhookSecret, {
    label: "scheduled task rotate webhook secret",
    reportFailure: false,
  });
  const canRotate = !goat2Phone || signatureConfigured;
  const preparedConnection = usePreparedConnection(environmentId);
  const httpBaseUrl =
    preparedConnection._tag === "Some" ? preparedConnection.value.httpBaseUrl : null;
  const webhook = task?.schedule.type === "webhook" ? task.webhook : undefined;
  const resolved = webhook ? webhookAddress(webhook, httpBaseUrl) : null;
  return (
    <>
      <View className="gap-2 border-t border-border-subtle px-4 py-3">
        <Text className="text-sm text-foreground-muted">
          {gt("The prompt can use {variables}. The filled-in prompt is all the agent sees.", {
            variables: "{{body.a.b}}, {{headers.name}}, {{query.name}}, {{body}}, {{request}}",
          })}
        </Text>
        {task === null || resolved === null ? (
          <Text className="text-sm text-foreground-muted">
            {gt("Save the task to get its webhook URL.")}
          </Text>
        ) : (
          <>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Copy webhook URL")}
              accessibilityHint={gt("Copies the URL to the clipboard")}
              disabled={!resolved.copyable}
              onPress={() => void tryCopyTextWithHaptic(resolved.address)}
              className="gap-1 active:opacity-70"
            >
              <Text className="text-lg text-foreground">
                {resolved.copyable ? gt("Webhook URL") : gt("Webhook path")}
              </Text>
              <Text className="text-sm text-foreground-muted" numberOfLines={2} selectable>
                {resolved.address}
              </Text>
            </Pressable>
            {resolved.note !== null ? (
              <Text className="text-sm text-foreground-muted">{resolved.note}</Text>
            ) : null}
            {canRotate ? (
              <Button
                label={
                  rotating
                    ? gt("Rotating…")
                    : goat2Phone
                      ? gt("Rotate signing secret")
                      : gt("Rotate URL")
                }
                tone="danger"
                disabled={disabled || rotating}
                onPress={() =>
                  Dialog.alert(
                    goat2Phone ? gt("Rotate signing secret?") : gt("Rotate URL?"),
                    goat2Phone
                      ? gt("Senders using the current secret are refused immediately.")
                      : gt("The current URL stops working immediately."),
                    [
                      { text: gt("Cancel"), style: "cancel" },
                      {
                        text: gt("Rotate"),
                        style: "destructive",
                        onPress: () => {
                          setRotating(true);
                          setSecretAlreadyRevealed(false);
                          const input = { environmentId, input: { id: task.id } };
                          if (!goat2Phone) {
                            void rotateUrl(input).then((result) => {
                              setRotating(false);
                              if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
                                Dialog.alert(
                                  gt("Could not rotate URL"),
                                  String(squashAtomCommandFailure(result)),
                                );
                              }
                            });
                            return;
                          }
                          void rotateSecret(input).then((result) => {
                            setRotating(false);
                            if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
                              Dialog.alert(
                                gt("Could not rotate signing secret"),
                                String(squashAtomCommandFailure(result)),
                              );
                            } else if (result._tag === "Success") {
                              if (result.value.webhookSecretOnce !== undefined) {
                                setWebhookSecretOnce(result.value.webhookSecretOnce);
                              } else if (result.value.secretAlreadyRevealed) {
                                setSecretAlreadyRevealed(true);
                              }
                            }
                          });
                        },
                      },
                    ],
                  )
                }
                loading={rotating}
              />
            ) : null}
            {secretAlreadyRevealed ? (
              <Text className="text-sm text-foreground-muted">
                {gt("This rotation already happened. Rotate again for a new secret.")}
              </Text>
            ) : null}
          </>
        )}
        {signatureConfigured ? (
          <Text className="text-sm text-foreground-muted">
            {gt("Signature check configured on desktop/web.")}
          </Text>
        ) : null}
      </View>
      {webhookSecretOnce !== null ? (
        <WebhookSecretOnceSheet
          secret={webhookSecretOnce}
          onClose={() => setWebhookSecretOnce(null)}
        />
      ) : null}
    </>
  );
}

export function EnvironmentTasks({
  environment,
  now,
  projectIds,
  onEdit,
  goat2Phone = false,
  mobileRoutineCrud = null,
}: {
  readonly environment: SettingsTarget;
  readonly now: number;
  readonly projectIds: readonly ProjectId[] | null;
  readonly onEdit: (task: ScheduledTask) => void;
  readonly goat2Phone?: boolean;
  readonly mobileRoutineCrud?: boolean | null;
}) {
  const gt = useSafeGT();
  const formattingLocale = useFormattingLocale();
  const environmentId = environment.environmentId;
  const tasks = useEnvironmentQuery(
    serverEnvironment.scheduledTasksLive({ environmentId, input: {} }),
  );
  const visibleTasks = tasks.data?.tasks.filter(
    (task) => projectIds === null || projectIds.includes(task.projectId),
  );
  const canWrite = useAtomValue(
    serverEnvironment.upsertScheduledTask.permissionAtom(environmentId),
  );
  const canManage = canWrite && (!goat2Phone || mobileRoutineCrud === true);
  const canToggle = useAtomValue(
    serverEnvironment.setScheduledTaskEnabled.permissionAtom(environmentId),
  );
  const canRunNow = useAtomValue(
    serverEnvironment.runScheduledTaskNow.permissionAtom(environmentId),
  );
  const setEnabled = useAtomCommand(serverEnvironment.setScheduledTaskEnabled, {
    label: "scheduled task enabled",
    reportFailure: false,
  });
  const runNow = useAtomCommand(serverEnvironment.runScheduledTaskNow, {
    label: "scheduled task run",
    reportFailure: false,
  });
  const remove = useAtomCommand(serverEnvironment.deleteScheduledTask, {
    label: "scheduled task delete",
    reportFailure: false,
  });
  const failure = (title: string, result: AtomCommandResult<unknown, unknown>) => {
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      Dialog.alert(title, String(squashAtomCommandFailure(result)));
    }
  };

  const act = async (task: ScheduledTask, action: "run" | "toggle" | "delete") => {
    if (!readEnvironmentScope(environmentId, AuthOrchestrationOperateScope)) return;
    if (
      (action === "delete" && !canManage) ||
      (action === "toggle" && !canToggle) ||
      (action === "run" && !canRunNow)
    )
      return;
    const result =
      action === "run"
        ? await runNow({ environmentId, input: { id: task.id } })
        : action === "toggle"
          ? await setEnabled({ environmentId, input: { id: task.id, enabled: !task.enabled } })
          : await remove({ environmentId, input: { id: task.id } });
    failure(
      action === "toggle"
        ? gt("Could not update task")
        : action === "run"
          ? gt("Could not run task")
          : gt("Could not delete task"),
      result,
    );
  };

  return (
    <SettingsSection
      title={environment.label}
      footer={
        goat2Phone && !canWrite
          ? gt("Settings write permission is required on this device.")
          : undefined
      }
      titleIcon={
        <EnvironmentMachineSymbol
          kind={resolveEnvironmentMachineKind(environment.serverConfig)}
          size={16}
          tintColorClassName={
            Platform.OS === "android" ? "accent-primary" : "accent-foreground-muted"
          }
        />
      }
    >
      {tasks.error ? (
        <Text className="p-4 text-base text-danger-foreground">
          {formatSettingsError(tasks.error, gt("Could not load scheduled tasks."))}
        </Text>
      ) : !tasks.data ? (
        <View className="gap-2.5 p-4" accessibilityState={{ busy: true }}>
          <View className="h-3.5 w-2/5 rounded-full bg-subtle" />
          <View className="h-3 w-3/4 rounded-full bg-subtle" />
          <Text className="text-sm text-foreground-muted">{gt("Loading tasks…")}</Text>
        </View>
      ) : visibleTasks?.length === 0 ? (
        <Text className="p-4 text-base text-foreground-muted">
          {projectIds === null ? gt("No scheduled tasks yet.") : gt("No tasks in this project.")}
        </Text>
      ) : (
        visibleTasks?.map((task, index) => (
          <View
            key={task.id}
            className={
              index === 0
                ? "flex-row items-start gap-1 px-4 py-4"
                : "flex-row items-start gap-1 border-t border-border-subtle px-4 py-4"
            }
          >
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Edit {title}", { title: task.title })}
              accessibilityState={{ disabled: !canManage }}
              disabled={!canManage}
              onPress={() => {
                if (canManage) onEdit(task);
              }}
              className="min-w-0 flex-1 gap-1 active:opacity-70 disabled:opacity-50"
            >
              <Text className="text-lg font-goat-medium text-foreground" numberOfLines={1}>
                {task.title}
              </Text>
              <Text className="text-sm text-foreground-muted" numberOfLines={2}>
                {`${describeSchedule(task, tasks.data?.timeZone, gt, formattingLocale)} · ${scheduledTaskRunPresentation(task).label}`}
                {!task.enabled
                  ? ` · ${gt("Paused")}`
                  : task.nextRunAt
                    ? ` · ${formatNextScheduledTaskRun(task.nextRunAt, now, gt, formattingLocale)}`
                    : ""}
              </Text>
              {scheduledMemoryAccess(task, gt) ? (
                <Text className="text-sm text-foreground-muted">
                  {scheduledMemoryAccess(task, gt)}
                </Text>
              ) : null}
              {scheduledTaskRunPresentation(task).error ? (
                <Text className="text-sm text-danger-foreground" numberOfLines={2}>
                  {gt("Run: {error}", { error: scheduledTaskRunPresentation(task).error })}
                </Text>
              ) : null}
            </Pressable>
            <Menu
              actions={[
                { id: "edit", title: gt("Edit"), attributes: { disabled: !canManage } },
                {
                  id: "toggle",
                  title: task.enabled ? gt("Pause") : gt("Resume"),
                  attributes: { disabled: !canToggle },
                },
                ...(task.schedule.type === "webhook"
                  ? []
                  : [{ id: "run", title: gt("Run now"), attributes: { disabled: !canRunNow } }]),
                {
                  id: "delete",
                  title: gt("Delete"),
                  attributes: { destructive: true, disabled: !canManage },
                },
              ]}
              onPressAction={({ nativeEvent }) => {
                const action = nativeEvent.event;
                if (action === "edit") {
                  if (canManage) onEdit(task);
                } else if (action === "delete") {
                  Dialog.alert(gt("Delete task?"), task.title, [
                    { text: gt("Cancel"), style: "cancel" },
                    {
                      text: gt("Delete"),
                      style: "destructive",
                      onPress: () => void act(task, "delete"),
                    },
                  ]);
                } else if (action === "toggle" || action === "run") {
                  void act(task, action);
                }
              }}
            >
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Actions for {title}", { title: task.title })}
                className="size-[44px] items-center justify-center"
              >
                <SymbolView
                  name="ellipsis"
                  size={18}
                  tintColorClassName="accent-icon"
                  type="monochrome"
                />
              </Pressable>
            </Menu>
          </View>
        ))
      )}
    </SettingsSection>
  );
}
