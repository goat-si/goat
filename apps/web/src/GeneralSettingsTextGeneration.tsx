import { HostErrorText } from "./i18n/HostErrorText";
import { type ReactNode } from "react";
import { useWebT } from "./i18n/index.ts";
import {
  SettingResetButton,
  SettingsRow,
  SettingsSection,
} from "./components/settings/settingsLayout";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "./components/ui/select";
import { Switch } from "./components/ui/switch";
import { Textarea } from "./components/ui/textarea";
import { toastManager } from "./components/ui/toast";
import {
  DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
  THREAD_TITLE_INSTRUCTIONS_MAX_UTF16,
  modelSelectionsEqual,
  normalizeTextGenerationSelection,
  validateThreadTitleInstructions,
  type HostGeneralSettingsState,
} from "./generalSettingsHost";
import { ModelChip } from "./providers/ModelChip.tsx";
import { RemoteProvidersScope } from "./providers/RemoteProvidersScope.tsx";
import { KeptTextChanged } from "./ui-state/KeptTextChanged.tsx";
import { keptPlace, useKeptEdit } from "./ui-state/keptText.ts";

export interface GeneralSettingsModelPickerSlotProps {
  readonly selection: {
    readonly instanceId: string;
    readonly model: string;
    readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
  };
  readonly disabled: boolean;
  readonly onChange: (next: {
    readonly instanceId: string;
    readonly model: string;
    readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
  }) => void;
}

/** Wired to live HostSettings.textGenerationModelSelection & threadTitleInstructions via update_settings. */
export function TextGenerationSection({
  host,
  renderModelPicker,
}: {
  readonly host: HostGeneralSettingsState;
  readonly renderModelPicker?: ((props: GeneralSettingsModelPickerSlotProps) => ReactNode) | undefined;
}) {
  const webT = useWebT();
  const notLive = host.status !== "live";
  const loading = host.status === "loading";
  const unavailable = host.status === "unavailable";
  const modelSaving = host.saving.textGenerationModelSelection === true;
  const modelError = host.errors.textGenerationModelSelection ?? null;
  const selection = host.settings.textGenerationModelSelection;
  const isModelDirty = !modelSelectionsEqual(selection, DEFAULT_TEXT_GENERATION_MODEL_SELECTION);

  const commitModel = (next: {
    readonly instanceId: string;
    readonly model: string;
    readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
  }) => {
    const normalized = normalizeTextGenerationSelection(next);
    void host
      .save("textGenerationModelSelection", { textGenerationModelSelection: normalized })
      .then((outcome) => {
        if (!outcome.ok && !outcome.toastFired) {
          toastManager.add({
            type: "error",
            title: webT("settings.general.textGeneration.modelNotSaved"),
            description: outcome.error,
          });
        }
      });
  };

  const resetModel = () => {
    void host
      .save("textGenerationModelSelection", {
        textGenerationModelSelection: DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
      })
      .then((outcome) => {
        if (!outcome.ok && !outcome.toastFired) {
          toastManager.add({
            type: "error",
            title: webT("settings.general.textGeneration.modelNotSaved"),
            description: outcome.error,
          });
        }
      });
  };

  const pickerDisabled = notLive || modelSaving;

  return (
    <SettingsSection
      id="text-generation"
      title={webT("settings.general.section.textGeneration")}
      className="relative z-10"
    >
      <SettingsRow
        id="text-generation-model"
        className="relative z-20"
        title={webT("settings.general.textGeneration.modelTitle")}
        description={webT("settings.general.textGeneration.modelDescription")}
        status={
          modelError ? (
            <span role="alert" className="text-destructive-foreground">
              {modelError}
            </span>
          ) : loading ? (
            webT("settings.general.hostLoading")
          ) : unavailable ? (
            host.unavailableReason ?? webT("settings.general.hostUnavailable")
          ) : null
        }
        resetAction={
          !notLive && isModelDirty ? (
            <SettingResetButton
              label={webT("settings.general.textGeneration.modelResetLabel")}
              disabled={modelSaving}
              onClick={resetModel}
            />
          ) : null
        }
        control={
          <div className="flex flex-wrap items-center justify-end gap-1.5">
            {renderModelPicker ? (
              renderModelPicker({
                selection,
                disabled: pickerDisabled,
                onChange: commitModel,
              })
            ) : host.isRemoteScope && host.remoteMachine ? (
              <RemoteProvidersScope key={host.remoteMachine.nodeId} machine={host.remoteMachine}>
                <ModelChip
                  variant="field"
                  popupAlign="end"
                  selection={selection}
                  label={webT("settings.general.section.textGeneration")}
                  disabled={pickerDisabled}
                  onChange={commitModel}
                />
              </RemoteProvidersScope>
            ) : (
              <ModelChip
                variant="field"
                popupAlign="end"
                selection={selection}
                label={webT("settings.general.section.textGeneration")}
                disabled={pickerDisabled}
                onChange={commitModel}
              />
            )}
          </div>
        }
      />

      <ThreadTitleInstructionsRow host={host} />
      <SourceControlWritingRows host={host} />
    </SettingsSection>
  );
}

/** v1 SourceControlWritingSettings.tsx:54-74, 212-369 @ 064e2b2814d. */
function SourceControlWritingRows({ host }: { readonly host: HostGeneralSettingsState }) {
  const style = host.settings.sourceControlWritingStyle ?? "repo_conventions";
  const instructions = host.settings.sourceControlCustomInstructions ?? "";
  const templates = host.settings.followChangeRequestTemplates ?? true;
  const webT = useWebT();
  const labels = {
    repo_conventions: webT("settings.general.sourceControl.style.repoConventions"),
    conventional_commits: webT("settings.general.sourceControl.style.conventionalCommits"),
    custom: webT("settings.general.sourceControl.style.custom"),
  };
  const descriptions = {
    repo_conventions: webT("settings.general.sourceControl.description.repoConventions"),
    conventional_commits: webT("settings.general.sourceControl.description.conventionalCommits"),
    custom: webT("settings.general.sourceControl.description.custom"),
  };
  const disabled = host.status !== "live";
  const edit = useKeptEdit(keptPlace("commit-style-instructions", host.remoteMachine?.nodeId), disabled ? null : instructions);
  const saveInstructions = async () => {
    const next = edit.text.trim();
    if (next === instructions) { edit.drop(); return; }
    if ((await host.save("sourceControlCustomInstructions", { sourceControlCustomInstructions: next })).ok) edit.saved(edit.text);
  };
  return <>
    <SettingsRow id="source-control-writing-style" title={webT("settings.general.sourceControl.title")} description={descriptions[style]} status={host.errors.sourceControlWritingStyle ? <span role="alert">{host.errors.sourceControlWritingStyle}</span> : null} control={
      <Select value={style} disabled={disabled || host.saving.sourceControlWritingStyle === true} onValueChange={(value) => {
        if (value === "repo_conventions" || value === "conventional_commits" || value === "custom") void host.save("sourceControlWritingStyle", { sourceControlWritingStyle: value });
      }}>
        <SelectTrigger aria-label={webT("settings.general.sourceControl.title")}><SelectValue>{labels[style]}</SelectValue></SelectTrigger>
        <SelectPopup align="end" alignItemWithTrigger={false}>
          {Object.entries(labels).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}
        </SelectPopup>
      </Select>
    } />
    {style === "custom" ? <div className="mt-3 max-w-2xl pb-3.5"><Textarea value={edit.text} onChange={(event) => edit.write(event.target.value)} disabled={disabled || host.saving.sourceControlCustomInstructions === true} aria-label={webT("settings.general.sourceControl.customAria")} rows={4} placeholder={webT("settings.general.sourceControl.customPlaceholder")} onBlur={() => { if (edit.edited && !edit.newer) void saveInstructions(); }} />{edit.newer ? <div className="mt-2"><KeptTextChanged disabled={host.saving.sourceControlCustomInstructions === true} onUseNew={edit.drop} onReplace={() => void saveInstructions()} /></div> : null}{host.errors.sourceControlCustomInstructions ? <span role="alert">{host.errors.sourceControlCustomInstructions}</span> : null}</div> : null}
    <SettingsRow id="follow-change-request-templates" title={webT("settings.general.sourceControl.templatesTitle")} description={webT("settings.general.sourceControl.templatesDescription")} status={host.errors.followChangeRequestTemplates ? <span role="alert">{host.errors.followChangeRequestTemplates}</span> : null} control={<Switch aria-label={webT("settings.general.sourceControl.templatesTitle")} checked={templates} disabled={disabled || host.saving.followChangeRequestTemplates === true} onCheckedChange={(checked) => void host.save("followChangeRequestTemplates", { followChangeRequestTemplates: Boolean(checked) })} />} />
  </>;
}

/** Adapted from GOAT v1 ThreadTitleInstructionsSettings.tsx @916b5ccc1b2, wired to HostSettings.threadTitleInstructions. */
function ThreadTitleInstructionsRow({ host }: { readonly host: HostGeneralSettingsState }) {
  const webT = useWebT();
  const notLive = host.status !== "live";
  const loading = host.status === "loading";
  const unavailable = host.status === "unavailable";
  const saving = host.saving.threadTitleInstructions === true;
  const hostError = host.errors.threadTitleInstructions ?? null;
  const saved = host.settings.threadTitleInstructions;

  const edit = useKeptEdit(keptPlace("thread-title-instructions", host.remoteMachine?.nodeId), notLive ? null : saved);
  const draft = edit.text;
  const checkedDraft = edit.edited ? validateThreadTitleInstructions(draft) : null;
  const validationError = checkedDraft && !checkedDraft.ok ? checkedDraft.error : null;

  const trimmedLength = draft.trim().length;
  const overLimit = trimmedLength > THREAD_TITLE_INSTRUCTIONS_MAX_UTF16;
  const statusError = validationError ?? hostError;

  const commit = async (
    raw: string,
  ): Promise<{ readonly ok: true } | { readonly ok: false; readonly error: string }> => {
    const checked = validateThreadTitleInstructions(raw);
    if (!checked.ok) return checked;
    if (checked.value === saved) {
      edit.drop();
      return { ok: true };
    }
    const outcome = await host.save("threadTitleInstructions", {
      threadTitleInstructions: checked.value,
    });
    if (outcome.ok) edit.saved(raw);
    if (!outcome.ok && !outcome.toastFired) {
      toastManager.add({
        type: "error",
        title: webT("settings.general.textGeneration.titleInstructionsNotSaved"),
        description: outcome.error,
      });
    }
    return outcome;
  };

  const handleReset = () => {
    void commit("").then((outcome) => {
      if (outcome.ok) edit.drop();
    });
  };

  return (
    <SettingsRow
      id="thread-title-instructions"
      title={webT("settings.general.textGeneration.titleInstructionsTitle")}
      description={webT("settings.general.textGeneration.titleInstructionsDescription")}
      status={
        statusError ? (
          <span role="alert" className="text-destructive-foreground">
            <HostErrorText message={statusError} />
          </span>
        ) : loading ? (
          webT("settings.general.hostLoading")
        ) : unavailable ? (
          webT("settings.general.hostUnavailable")
        ) : null
      }
      resetAction={
        !notLive && (saved !== "" || draft.trim() !== "") ? (
          // Prevent mousedown from blurring the textarea before Reset's click runs,
          // so clicking Reset clears to "" instead of racing a blur-save of the edited draft.
          <span onMouseDown={(event) => event.preventDefault()}>
            <SettingResetButton
              label={webT("settings.general.textGeneration.titleInstructionsResetLabel")}
              disabled={saving}
              onClick={handleReset}
            />
          </span>
        ) : null
      }
    >
      <div className="mt-3 max-w-2xl pb-3.5">
        <Textarea
          aria-label={webT("settings.general.textGeneration.titleInstructionsTitle")}
          rows={4}
          disabled={notLive || saving}
          value={draft}
          placeholder={webT("settings.general.textGeneration.titleInstructionsPlaceholder")}
          onChange={(event) => edit.write(event.target.value)}
          onBlur={(event) => {
            if (saving || notLive || edit.newer) return;
            void commit(event.target.value);
          }}
        />
        {edit.newer ? <div className="mt-2"><KeptTextChanged disabled={saving} onUseNew={edit.drop} onReplace={() => void commit(draft)} /></div> : null}
        {trimmedLength > 0 ? (
          <div className="mt-1 flex justify-end text-xs text-muted-foreground tabular-nums">
            <span className={overLimit ? "text-destructive-foreground" : undefined}>
              {`${trimmedLength} / ${THREAD_TITLE_INSTRUCTIONS_MAX_UTF16}`}
            </span>
          </div>
        ) : null}
      </div>
    </SettingsRow>
  );
}
