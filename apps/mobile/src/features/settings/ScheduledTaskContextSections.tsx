import { type ScheduledTaskThreadMode, type ServerConfig } from "@goat2/contracts";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { resolvePastedPath } from "@goat2/client/path";
import { resolveHostProviderEnabledForProject } from "@goat2/shared/projectSettings";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { buildModelOptions } from "../../lib/modelOptions";
import { resolveNewTaskBranchLabel } from "../threads/new-task-context-presentation";
import { SettingsSection } from "./components/SettingsSection";
import { FormField, SelectRow } from "./ScheduledTaskFormFields";
import {
  scheduledTaskDefaultModel,
  type ScheduledTaskDraft as Draft,
  keepsThread,
  withProject,
  withThreadMode,
} from "./scheduledTaskDraft";
import { type SafeGTFn, useSafeGT } from "../../i18n/safeGT";

const THREAD_MODES: readonly ScheduledTaskThreadMode[] = [
  "new_thread",
  "continue",
  "fresh_session",
];

function threadModeLabel(gt: SafeGTFn, mode: ScheduledTaskThreadMode): string {
  switch (mode) {
    case "new_thread":
      return gt("New thread each run");
    case "continue":
      return gt("One thread, same conversation");
    case "fresh_session":
      return gt("One thread, fresh session");
  }
}

function PickerRow(props: {
  readonly label: string;
  readonly value: string;
  readonly onPress: () => void;
  readonly disabled?: boolean;
  readonly borderTop?: boolean;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={`${props.label}, ${props.value}`}
      accessibilityState={{ disabled: props.disabled }}
      disabled={props.disabled}
      onPress={props.onPress}
      className={
        props.borderTop
          ? "min-h-14 flex-row items-center gap-3 border-t border-border-subtle px-4 py-3 active:opacity-70 disabled:opacity-50"
          : "min-h-14 flex-row items-center gap-3 px-4 py-3 active:opacity-70 disabled:opacity-50"
      }
    >
      <Text className="text-lg text-foreground">{props.label}</Text>
      <Text className="min-w-0 flex-1 text-right text-base text-foreground-muted" numberOfLines={1}>
        {props.value}
      </Text>
      <SymbolView
        name="chevron.right"
        size={14}
        tintColorClassName="accent-chevron"
        type="monochrome"
      />
    </Pressable>
  );
}

/**
 * Where and with what a task runs. GOAT Bot answers its routines with its own model, so for one of
 * those the project, model and workspace are neither shown nor changed.
 */
export function ScheduledTaskContextSections({
  draft,
  setDraft,
  config,
  projects,
  saving,
  locked,
  onPickModel,
  onPickBranch,
  baseBranch,
  fixedRunContext = false,
}: {
  readonly draft: Draft;
  readonly baseBranch: string | null;
  readonly setDraft: (draft: Draft) => void;
  readonly config: ServerConfig | null;
  readonly projects: ReadonlyArray<EnvironmentProject>;
  readonly saving: boolean;
  /** Saving, dictating, or the environment is gone. */
  readonly locked: boolean;
  readonly onPickModel: () => void;
  readonly onPickBranch: () => void;
  /**
   * A GOAT 2 host sets where and with what a routine runs: its bound thread's model and folder, or
   * the machine's default model in the project folder. Its frames carry no model or workspace, so
   * those pickers are not offered, and a saved routine keeps its project.
   */
  readonly fixedRunContext?: boolean;
}) {
  const gt = useSafeGT();
  if (draft.task?.goatBotRoutine === true)
    return (
      <SettingsSection title={gt("GOAT Bot")}>
        <View className="min-h-14 flex-row items-center gap-3 px-4 py-3">
          <Text className="text-lg text-foreground">{gt("Model")}</Text>
          <Text className="min-w-0 flex-1 text-right text-base text-foreground-muted">
            {gt("GOAT Bot's model")}
          </Text>
        </View>
        <Text className="border-t border-border-subtle px-4 py-3 text-sm text-foreground-muted">
          {gt(
            "This routine sends its prompt to GOAT Bot. GOAT Bot answers with its own model settings, so a model chosen here would not be used.",
          )}
        </Text>
      </SettingsSection>
    );
  if (fixedRunContext) {
    const projectTitle =
      projects.find((project) => project.id === draft.projectId)?.title ??
      (projects.length ? gt("Choose project") : gt("No projects available"));
    return (
      <SettingsSection title={gt("Context")}>
        {draft.task ? (
          <PickerRow label={gt("Project")} value={projectTitle} onPress={() => undefined} disabled />
        ) : (
          <SelectRow
            label={gt("Project")}
            value={projectTitle}
            actions={projects.map((project) => ({
              id: project.id,
              title: project.title,
              state: project.id === draft.projectId ? "on" : undefined,
            }))}
            onSelect={(id) => {
              const project = projects.find((item) => item.id === id);
              if (project) setDraft(withProject(draft, project.id, false));
            }}
          />
        )}
        <Text className="border-t border-border-subtle px-4 py-3 text-sm text-foreground-muted">
          {gt(
            "Runs with the bound thread's model and folder, or this machine's default model in the project folder.",
          )}
        </Text>
      </SettingsSection>
    );
  }
  const modelOptions = buildModelOptions(config, null, undefined, draft.projectId);
  return (
    <>
      <SettingsSection title={gt("Context")}>
        <SelectRow
          label={gt("Project")}
          value={
            projects.find((project) => project.id === draft.projectId)?.title ??
            (projects.length ? gt("Choose project") : gt("No projects available"))
          }
          actions={projects.map((project) => ({
            id: project.id,
            title: project.title,
            state: project.id === draft.projectId ? "on" : undefined,
          }))}
          onSelect={(id) => {
            const project = projects.find((item) => item.id === id);
            if (!project) return;
            const keepsExplicitModel =
              draft.modelSelectionIsExplicit &&
              (draft.modelSelection === null ||
                !config?.settings ||
                resolveHostProviderEnabledForProject(
                  config.settings,
                  project.id,
                  config.providers.find(
                    (provider) => provider.instanceId === draft.modelSelection?.instanceId,
                  ) ?? { instanceId: draft.modelSelection.instanceId, enabled: false },
                  config.environment?.capabilities?.hostProviderEnablement === true,
                ));
            const next = {
              ...draft,
              modelSelection: keepsExplicitModel
                ? draft.modelSelection
                : scheduledTaskDefaultModel(config, project),
              modelSelectionIsExplicit: keepsExplicitModel,
            };
            // Only a server with thread modes moves a task off its thread with its project.
            setDraft(
              withProject(
                next,
                project.id,
                config?.environment?.capabilities?.scheduledTaskThreadModes === true,
              ),
            );
          }}
        />
        <PickerRow
          label={gt("Model")}
          borderTop
          value={
            modelOptions.find(
              (option) =>
                option.selection.instanceId === draft.modelSelection?.instanceId &&
                option.selection.model === draft.modelSelection?.model,
            )?.label ??
            draft.modelSelection?.model ??
            (modelOptions.length ? gt("Choose model") : gt("No models available"))
          }
          onPress={onPickModel}
          disabled={locked}
        />
      </SettingsSection>

      {config?.environment?.capabilities?.scheduledTaskThreadModes === true ? (
        <SettingsSection
          title={gt("Destination")}
          footer={
            draft.threadMode === "new_thread"
              ? gt("Each run starts a new thread.")
              : keepsThread(draft)
                ? draft.threadMode === "continue"
                  ? gt("Each run continues this conversation. Deleting the thread also deletes this task.")
                  : gt(
                      "Each run starts a fresh session in this thread, without earlier runs' context. Deleting the thread also deletes this task.",
                    )
                : draft.threadMode === "continue"
                  ? gt(
                      "Runs continue one conversation. The first run starts the thread. Deleting it also deletes this task.",
                    )
                  : gt(
                      "Runs share one thread, each in a fresh session without earlier runs' context. The first run starts the thread. Deleting it also deletes this task.",
                    )
          }
        >
          <SelectRow
            label={gt("Runs go to")}
            value={threadModeLabel(gt, draft.threadMode)}
            actions={THREAD_MODES.map((mode) => ({
              id: mode,
              title: threadModeLabel(gt, mode),
              state: draft.threadMode === mode ? "on" : undefined,
            }))}
            onSelect={(id) => {
              if (id === "new_thread" || id === "continue" || id === "fresh_session")
                setDraft(withThreadMode(draft, id));
            }}
          />
        </SettingsSection>
      ) : null}

      <SettingsSection title={gt("Workspace")}>
        <SelectRow
          label={gt("Run in")}
          value={
            draft.workspace === "worktree"
              ? gt("New worktree")
              : draft.workspace === "root"
                ? gt("Project checkout")
                : gt("Specific checkout")
          }
          actions={[
            {
              id: "worktree",
              title: gt("New worktree"),
              state: draft.workspace === "worktree" ? "on" : undefined,
            },
            {
              id: "root",
              title: gt("Project checkout"),
              state: draft.workspace === "root" ? "on" : undefined,
            },
            {
              id: "existing_worktree",
              title: gt("Specific checkout"),
              state: draft.workspace === "existing_worktree" ? "on" : undefined,
            },
          ]}
          onSelect={(id) => {
            if (id === "worktree" || id === "root" || id === "existing_worktree")
              setDraft({ ...draft, workspace: id });
          }}
        />
        {draft.workspace === "worktree" ? (
          <PickerRow
            label={gt("Base branch")}
            value={resolveNewTaskBranchLabel({
              branchName: baseBranch,
              startFromOrigin: draft.startFromOrigin,
              workspaceMode: "worktree",
            })}
            borderTop
            disabled={!draft.projectId || locked}
            onPress={onPickBranch}
          />
        ) : null}
        {draft.workspace === "existing_worktree" ? (
          <FormField
            label={gt("Checkout path")}
            disabled={saving}
            value={draft.checkoutPath}
            borderTop
            onChange={(checkoutPath) =>
              setDraft({
                ...draft,
                checkoutPath: resolvePastedPath(draft.checkoutPath, checkoutPath),
              })
            }
          />
        ) : null}
      </SettingsSection>
    </>
  );
}
