import { useId, useRef, useState, useSyncExternalStore, type CSSProperties, type FormEvent } from "react";
import type { ScheduledTaskSchedule, TeamRoutineStepFailurePolicy, TeamRoutineStepView, TeamRoutineView } from "@goat2/contracts-rs";
import { HostErrorText } from "../../i18n/HostErrorText";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { useWebT, type WebLocale } from "../../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../../providers/ui.tsx";
import { keptPlace, useKeptForm, useKeptText } from "../../ui-state/keptText.ts";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import {
  CARD_STYLE,
  CardHeader,
  disabledStyle,
  INPUT_STYLE,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SELECT_STYLE,
  FactRow,
  StatusPill,
  SUBTLE_BOX_STYLE,
} from "../projects/styles.tsx";
import {
  computeTeamRoutineStages,
  createHostTeamRoutinesCatalog,
  createTeamRoutinesResource,
  parseInlineTeamRoutinePrompt,
  parseTeamRoutineRefPrompt,
  serializeInlineTeamRoutinePrompt,
  type TeamRoutinesCatalogPort,
} from "./teamRoutinesClient.ts";
import {
  formatRoutineSchedule,
  MIN_ROUTINE_INTERVAL_MS,
  normalizeWeekdays,
  validateTimeOfDay,
  type CreateRoutineInput,
  type RoutineBotOption,
  type RoutineEntry,
  type RoutineSchedule,
  type RoutinesMutationResult,
} from "./types.ts";

const FIELD_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 5,
  minWidth: 0,
};

const FORM_GRID: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(180px, 1fr))",
  gap: 12,
};

const ERROR_STYLE: CSSProperties = text(12, "var(--signal-danger, var(--goat2-danger, #D83A3A))");

const DANGER_BUTTON: CSSProperties = {
  ...SECONDARY_BUTTON,
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
  color: "var(--signal-danger, var(--goat2-danger, #D83A3A))",
};

const BADGE_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  gap: 6,
  flexWrap: "wrap",
  fontVariantNumeric: "tabular-nums",
};

function toRoutineSchedule(schedule: ScheduledTaskSchedule): RoutineSchedule {
  if (schedule.type === "interval") return { type: "interval", everyMs: schedule.everyMs };
  if (schedule.type === "fixed_time") {
    const weekdays = normalizeWeekdays(schedule.weekdays);
    return { type: "fixed_time", timeOfDay: schedule.timeOfDay, ...(weekdays ? { weekdays } : {}) };
  }
  if (schedule.type === "app_event") return schedule;
  if (schedule.type === "webhook") {
    return {
      type: "webhook",
      ...(schedule.signature?.secretSet !== undefined ? { signatureSet: schedule.signature.secretSet } : {}),
      ...(schedule.signature?.header !== undefined ? { signatureHeader: schedule.signature.header } : {}),
    };
  }
  // The host refuses mcp_event and thread_event in team routine files until the routine screens
  // support those kinds.
  const unsupported: "mcp_event" | "thread_event" = schedule.type;
  throw new Error(`Unsupported team routine schedule: ${unsupported}`);
}

function failurePolicyLabel(policy: TeamRoutineStepFailurePolicy, t: ReturnType<typeof useWebT>): string {
  if (policy === "skip_dependents") return t("settings.routines.team.onFailure.skip_dependents");
  if (policy === "continue") return t("settings.routines.team.onFailure.continue");
  return t("settings.routines.team.onFailure.abort");
}

function safeTeamRoutineId(name: string, existingIds: ReadonlySet<string>): string {
  const normalized = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64);
  const base = normalized || "team-routine";
  if (!existingIds.has(base)) return base;
  let suffix = 2;
  while (suffix < 10_000) {
    const ending = `-${suffix}`;
    const candidate = `${base.slice(0, 64 - ending.length)}${ending}`;
    if (!existingIds.has(candidate)) return candidate;
    suffix += 1;
  }
  return base;
}

function resolvableFileSpecId(spec: TeamRoutineView): string | null {
  const file = spec.sourceFile?.trim();
  if (!file) return null;
  const match = /^([A-Za-z0-9_-]{1,64})\.(toml|json)$/.exec(file);
  return match && match[1] === spec.id ? spec.id : null;
}

interface TeamRoutineDisplay {
  readonly key: string;
  readonly spec: TeamRoutineView;
  readonly scheduledRoutine: RoutineEntry | null;
  readonly inline: boolean;
  readonly resolvableFile: boolean;
}

interface TeamRoutineCardProps {
  readonly display: TeamRoutineDisplay;
  readonly bots: readonly RoutineBotOption[];
  readonly locale: WebLocale;
  readonly onCreateScheduledRoutine: (input: CreateRoutineInput) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onToggleEnabled: (id: string, enabled: boolean) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onRunNow: (id: string) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onDeleteScheduledRoutine: (id: string) => Promise<RoutinesMutationResult>;
}

function TeamRoutineCard({
  display,
  bots,
  locale,
  onCreateScheduledRoutine,
  onToggleEnabled,
  onRunNow,
  onDeleteScheduledRoutine,
}: TeamRoutineCardProps) {
  const t = useWebT();
  const { spec, scheduledRoutine, inline } = display;
  const [pending, setPending] = useState<"schedule" | "run" | "toggle" | "remove" | null>(null);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const pendingRef = useRef(false);
  const stages = computeTeamRoutineStages(spec.steps);
  const botNames = new Map(bots.map((bot) => [bot.botId, bot.name]));
  const busy = pending !== null;
  const running = scheduledRoutine?.lastRunStatus === "running";

  const perform = async (kind: "schedule" | "run" | "toggle" | "remove") => {
    if (busy || pendingRef.current) return;
    pendingRef.current = true;
    setPending(kind);
    setActionError(null);
    await (async () => {
      try {
        let result: RoutinesMutationResult<RoutineEntry> | RoutinesMutationResult;
        if (kind === "schedule") {
          result = await onCreateScheduledRoutine({
            title: spec.name,
            prompt: `team-routine:${spec.id}`,
            enabled: spec.enabled,
            schedule: toRoutineSchedule(spec.schedule),
            notificationPolicy: "all_runs",
            boundThreadId: null,
          });
        } else if (scheduledRoutine) {
          if (kind === "run") result = await onRunNow(scheduledRoutine.id);
          else if (kind === "toggle") result = await onToggleEnabled(scheduledRoutine.id, !scheduledRoutine.enabled);
          else result = await onDeleteScheduledRoutine(scheduledRoutine.id);
        } else {
          return;
        }
        if (!result.ok) setActionError(result.message || t("settings.routines.team.actionFailed"));
        else if (kind === "remove") setConfirmingDelete(false);
      } catch {
        setActionError(t("settings.routines.team.actionFailed"));
      }
    })().finally(() => {
      pendingRef.current = false;
      setPending(null);
    });
  };

  const sourceLabel = inline
    ? t("settings.routines.team.sourceInline")
    : scheduledRoutine
      ? t("settings.routines.team.sourceScheduled")
      : t("settings.routines.team.sourceUnscheduled");

  return (
    <article
      aria-label={spec.name}
      data-team-routine-card={spec.id}
      data-team-routine-key={display.key}
      data-scheduled-task-id={scheduledRoutine?.id}
      style={{ ...CARD_STYLE, gap: 12 }}
    >
      <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
        <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 8, flex: "1 1 320px" }}>
          <div style={text(14, INK, 600)}>{spec.name}</div>
          <FactRow>
            <StatusPill label={formatRoutineSchedule(scheduledRoutine ? scheduledRoutine.schedule : toRoutineSchedule(spec.schedule), locale)} />
            <StatusPill label={sourceLabel} tone={scheduledRoutine ? "ready" : "muted"} />
            {spec.sourceFile ? <StatusPill label={t("settings.routines.team.sourceFile", { file: spec.sourceFile })} /> : null}
            <StatusPill label={t("settings.routines.team.parallelBadge", { count: spec.maxParallelSteps })} />
            <StatusPill label={t("settings.routines.team.stepsBadge", { count: spec.steps.length })} />
            {spec.gateScript ? <StatusPill label={t("settings.routines.gate.configuredBadge")} /> : null}
          </FactRow>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          {scheduledRoutine ? (
            <>
              <button
                type="button"
                disabled={busy || running}
                onClick={() => void perform("run")}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy || running) }}
              >
                {pending === "run" ? t("settings.routines.team.runningButton") : t("settings.routines.team.runNowButton")}
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => void perform("toggle")}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
              >
                {scheduledRoutine.enabled ? t("settings.routines.team.pauseButton") : t("settings.routines.team.resumeButton")}
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => {
                  if (inline) setConfirmingDelete(true);
                  else void perform("remove");
                }}
                style={{ ...SECONDARY_BUTTON, color: "var(--signal-danger, var(--goat2-danger, #D83A3A))", ...disabledStyle(busy) }}
              >
                {t("settings.routines.team.removeScheduleButton")}
              </button>
            </>
          ) : (
            <button
              type="button"
              disabled={busy || !display.resolvableFile}
              onClick={() => void perform("schedule")}
              style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy || !display.resolvableFile) }}
            >
              {pending === "schedule" ? t("settings.routines.team.schedulingButton") : t("settings.routines.team.scheduleButton")}
            </button>
          )}
        </div>
      </div>

      {confirmingDelete && inline && scheduledRoutine ? (
        <div
          role="region"
          aria-label={t("settings.routines.confirmDeleteButton")}
          data-team-routine-delete-confirm=""
          style={{
            ...SUBTLE_BOX_STYLE,
            border: "1px solid var(--goat2-danger-border, #F2C9C9)",
          }}
        >
          <div style={{ ...text(12, INK), maxWidth: "65ch" }}>
            {t("settings.routines.deleteConfirmPrompt", { title: spec.name })}
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              data-team-routine-btn="danger"
              disabled={busy}
              onClick={() => void perform("remove")}
              style={{ ...DANGER_BUTTON, ...disabledStyle(busy) }}
            >
              {pending === "remove" ? t("settings.routines.deletingButton") : t("settings.routines.confirmDeleteButton")}
            </button>
            <button
              type="button"
              data-team-routine-btn="secondary"
              disabled={busy}
              onClick={() => setConfirmingDelete(false)}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {t("settings.routines.cancelButton")}
            </button>
          </div>
        </div>
      ) : null}

      {actionError ? <div role="alert" style={ERROR_STYLE}><HostErrorText message={actionError} /></div> : null}

      {stages.hasCycle ? (
        <div role="alert" style={ERROR_STYLE}>{t("settings.routines.team.validationCycle")}</div>
      ) : (
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          {stages.stages.map((stage, stageIndex) => (
            <section
              key={stageIndex}
              aria-label={t("settings.routines.team.stageHeading", { index: stageIndex + 1 })}
              data-team-routine-stage={stageIndex + 1}
              style={{ display: "flex", flexDirection: "column", gap: 7 }}
            >
              <h4 style={{ ...text(12, MUTED, 600), margin: 0, fontVariantNumeric: "tabular-nums" }}>
                {t("settings.routines.team.stageHeading", { index: stageIndex + 1 })}
              </h4>
              <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))", gap: 8 }}>
                {stage.map((step) => {
                  const dependencies = step.dependsOn ?? [];
                  return (
                    <div
                      key={step.id}
                      data-team-routine-step={step.id}
                      style={{ ...SUBTLE_BOX_STYLE, gap: 7, minWidth: 0, backgroundColor: "var(--surface-code-well)" }}
                    >
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
                        <span style={{ ...MONO_TEXT, ...text(12, INK, 600) }}>{step.id}</span>
                        <span style={text(12, MUTED, 500)}>{step.botId ? (botNames.get(step.botId) ?? step.botId) : t("settings.routines.team.mainBot")}</span>
                      </div>
                      <div
                        style={{
                          ...text(12, MUTED),
                          display: "-webkit-box",
                          WebkitBoxOrient: "vertical",
                          WebkitLineClamp: 3,
                          overflow: "hidden",
                          overflowWrap: "anywhere",
                        }}
                      >
                        {step.prompt}
                      </div>
                      <FactRow>
                        <StatusPill label={failurePolicyLabel(step.onFailure, t)} />
                        {step.gateScript ? <StatusPill label={t("settings.routines.gate.configuredBadge")} /> : null}
                      </FactRow>
                      {dependencies.length > 0 ? (
                        <div style={{ ...MONO_TEXT, ...text(12, FAINT) }}>
                          {t("settings.routines.team.dependsOn", { deps: dependencies.join(", ") })}
                        </div>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            </section>
          ))}
        </div>
      )}
    </article>
  );
}

interface BuilderStep {
  readonly key: number;
  readonly id: string;
  readonly botId: string;
  readonly prompt: string;
  readonly dependsOn: readonly string[];
  readonly onFailure: TeamRoutineStepFailurePolicy;
}

interface TeamRoutineBuilderProps {
  readonly bots: readonly RoutineBotOption[];
  readonly existingIds: ReadonlySet<string>;
  readonly onCreateScheduledRoutine: (input: CreateRoutineInput) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onClose: () => void;
}

interface TeamRoutineForm {
  readonly name: string;
  readonly scheduleType: "interval" | "fixed_time";
  readonly intervalMinutes: string;
  readonly timeOfDay: string;
  readonly maxParallelSteps: string;
  readonly steps: readonly BuilderStep[];
}
const TEAM_ROUTINE_PLACE = keptPlace("new-team-routine");
const NEW_TEAM_ROUTINE: TeamRoutineForm = {
  name: "", scheduleType: "interval", intervalMinutes: "60", timeOfDay: "09:00", maxParallelSteps: "2",
  steps: [{ key: 1, id: "step-1", botId: "", prompt: "", dependsOn: [], onFailure: "abort" }],
};

function TeamRoutineBuilder({ bots, existingIds, onCreateScheduledRoutine, onClose }: TeamRoutineBuilderProps) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();
  const idPrefix = useId();
  const form = useKeptForm<TeamRoutineForm>(TEAM_ROUTINE_PLACE, NEW_TEAM_ROUTINE);
  const { name, scheduleType, intervalMinutes, timeOfDay, maxParallelSteps, steps } = form.values;
  const setName = form.set("name");
  const setScheduleType = form.set("scheduleType");
  const setIntervalMinutes = form.set("intervalMinutes");
  const setTimeOfDay = form.set("timeOfDay");
  const setMaxParallelSteps = form.set("maxParallelSteps");
  const setSteps = form.set("steps");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const savingRef = useRef(false);

  /** Its bot was removed or is not known now. It is neither shown nor saved as the main bot. */
  const botGone = (step: BuilderStep) => step.botId !== "" && !bots.some((bot) => bot.botId === step.botId);

  const addStep = () => {
    setSteps((current) => {
      let number = current.length + 1;
      while (current.some((step) => step.id === `step-${number}`)) number += 1;
      const step: BuilderStep = {
        key: Math.max(0, ...current.map((item) => item.key)) + 1,
        id: `step-${number}`,
        botId: "",
        prompt: "",
        dependsOn: [],
        onFailure: "abort",
      };
      return [...current, step];
    });
    setError(null);
  };

  const removeStep = (key: number) => {
    setSteps((current) => {
      const removed = current.find((step) => step.key === key);
      return current
        .filter((step) => step.key !== key)
        .map((step) => ({ ...step, dependsOn: step.dependsOn.filter((dependency) => dependency !== removed?.id) }));
    });
    setError(null);
  };

  const updateStep = (key: number, patch: Partial<Omit<BuilderStep, "key">>) => {
    setSteps((current) => current.map((step) => (step.key === key ? { ...step, ...patch } : step)));
    setError(null);
  };

  const changeStepId = (key: number, nextId: string) => {
    setSteps((current) => {
      const previousId = current.find((step) => step.key === key)?.id;
      return current.map((step) => {
        if (step.key === key) return { ...step, id: nextId };
        if (!previousId || !step.dependsOn.includes(previousId)) return step;
        return { ...step, dependsOn: Array.from(new Set(step.dependsOn.map((dependency) => dependency === previousId ? nextId : dependency))) };
      });
    });
    setError(null);
  };

  const toggleDependency = (key: number, dependency: string) => {
    setSteps((current) => current.map((step) => {
      if (step.key !== key) return step;
      const dependsOn = step.dependsOn.includes(dependency)
        ? step.dependsOn.filter((item) => item !== dependency)
        : [...step.dependsOn, dependency];
      return { ...step, dependsOn };
    }));
    setError(null);
  };

  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (saving || savingRef.current) return;
    const trimmedName = name.trim();
    let nextError: string | null = null;
    let schedule: RoutineSchedule | null = null;
    if (!trimmedName) nextError = t("settings.routines.team.validationNameRequired");
    const ids = new Set<string>();
    let duplicate = false;
    for (const step of steps) {
      if (ids.has(step.id)) duplicate = true;
      ids.add(step.id);
    }
    const wireSteps: TeamRoutineStepView[] = steps.map((step) => ({
      id: step.id,
      ...(step.botId ? { botId: step.botId } : {}),
      prompt: step.prompt.trim(),
      dependsOn: [...step.dependsOn],
      onFailure: step.onFailure,
    }));
    const invalidSteps = steps.length === 0 || steps.length > 16 || wireSteps.some((step) =>
      !/^[A-Za-z0-9_-]{1,64}$/.test(step.id) ||
      !step.prompt ||
      (step.dependsOn ?? []).some((dependency) => dependency === step.id || !ids.has(dependency))
    );
    if (!nextError && invalidSteps) nextError = t("settings.routines.team.validationStepInvalid");
    if (!nextError && steps.some(botGone)) nextError = t("settings.routines.team.validationBotUnavailable");
    if (!nextError && duplicate) nextError = t("settings.routines.team.validationDuplicateStep");
    if (!nextError && computeTeamRoutineStages(wireSteps).hasCycle) nextError = t("settings.routines.team.validationCycle");

    if (scheduleType === "interval") {
      const minutes = Number(intervalMinutes.trim());
      if (!Number.isInteger(minutes) || minutes < 1) {
        if (!nextError) nextError = t("settings.routines.intervalInvalidError");
      } else {
        schedule = { type: "interval", everyMs: Math.max(MIN_ROUTINE_INTERVAL_MS, minutes * 60_000) };
      }
    } else {
      const normalizedTime = validateTimeOfDay(timeOfDay);
      if (!normalizedTime) {
        if (!nextError) nextError = t("settings.routines.timeInvalidError");
      } else {
        schedule = { type: "fixed_time", timeOfDay: normalizedTime };
      }
    }
    const parallel = Number(maxParallelSteps);
    if (!Number.isInteger(parallel) || parallel < 1 || parallel > 4) {
      if (!nextError) nextError = t("settings.routines.team.validationStepInvalid");
    }
    setError(nextError);
    if (nextError || !schedule) return;

    savingRef.current = true;
    setSaving(true);
    await (async () => {
      try {
        const id = safeTeamRoutineId(trimmedName, existingIds);
        const prompt = serializeInlineTeamRoutinePrompt({
          id,
          name: trimmedName,
          enabled: true,
          schedule,
          maxParallelSteps: parallel,
          steps: wireSteps,
        });
        const result = await onCreateScheduledRoutine({
          title: trimmedName,
          prompt,
          enabled: true,
          schedule,
          notificationPolicy: "all_runs",
          boundThreadId: null,
        });
        if (!result.ok) {
          setError(result.message || t("settings.routines.team.actionFailed"));
          return;
        }
        form.clear();
        onClose();
      } catch {
        setError(t("settings.routines.team.actionFailed"));
      }
    })().finally(() => {
      savingRef.current = false;
      setSaving(false);
    });
  };

  return (
    <section aria-label={t("settings.routines.team.builderTitle")} data-team-routine-builder="" style={CARD_STYLE}>
      <CardHeader title={t("settings.routines.team.builderTitle")} />
      <form {...imeForm} noValidate onSubmit={(event) => void submit(event)} style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <div style={FORM_GRID}>
          <div style={FIELD_STYLE}>
            <label htmlFor={`${idPrefix}-name`} style={text(12, INK, 500)}>{t("settings.routines.team.builderNameLabel")}</label>
            <input
              id={`${idPrefix}-name`}
              value={name}
              disabled={saving}
              placeholder={t("settings.routines.team.builderNamePlaceholder")}
              onChange={(event) => { setName(event.target.value); setError(null); }}
              style={INPUT_STYLE}
            />
          </div>
          <div style={FIELD_STYLE}>
            <label htmlFor={`${idPrefix}-schedule`} style={text(12, INK, 500)}>{t("settings.routines.scheduleTypeFieldLabel")}</label>
            <select
              id={`${idPrefix}-schedule`}
              className="goat2-select"
              value={scheduleType}
              disabled={saving}
              onChange={(event) => setScheduleType(event.target.value as "interval" | "fixed_time")}
              style={SELECT_STYLE}
            >
              <option value="interval">{t("settings.routines.scheduleTypes.interval")}</option>
              <option value="fixed_time">{t("settings.routines.scheduleTypes.fixedTime")}</option>
            </select>
          </div>
          {scheduleType === "interval" ? (
            <div style={FIELD_STYLE}>
              <label htmlFor={`${idPrefix}-interval`} style={text(12, INK, 500)}>{t("settings.routines.intervalMinutesLabel")}</label>
              <input
                id={`${idPrefix}-interval`}
                type="number"
                min="1"
                step="1"
                value={intervalMinutes}
                disabled={saving}
                onChange={(event) => setIntervalMinutes(event.target.value)}
                style={{ ...INPUT_STYLE, fontVariantNumeric: "tabular-nums" }}
              />
            </div>
          ) : (
            <div style={FIELD_STYLE}>
              <label htmlFor={`${idPrefix}-time`} style={text(12, INK, 500)}>{t("settings.routines.timeOfDayLabel")}</label>
              <input
                id={`${idPrefix}-time`}
                type="time"
                value={timeOfDay}
                disabled={saving}
                onChange={(event) => setTimeOfDay(event.target.value)}
                style={{ ...INPUT_STYLE, fontVariantNumeric: "tabular-nums" }}
              />
            </div>
          )}
          <div style={FIELD_STYLE}>
            <label htmlFor={`${idPrefix}-parallel`} style={text(12, INK, 500)}>{t("settings.routines.team.builderParallelLabel")}</label>
            <input
              id={`${idPrefix}-parallel`}
              type="number"
              min="1"
              max="4"
              step="1"
              value={maxParallelSteps}
              disabled={saving}
              onChange={(event) => setMaxParallelSteps(event.target.value)}
              style={{ ...INPUT_STYLE, fontVariantNumeric: "tabular-nums" }}
            />
          </div>
        </div>

        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
          <h3 style={{ ...text(13, INK, 600), margin: 0 }}>{t("settings.routines.team.builderStepsHeading")}</h3>
          <button type="button" disabled={saving || steps.length >= 16} onClick={addStep} style={{ ...SECONDARY_BUTTON, ...disabledStyle(saving || steps.length >= 16) }}>
            {t("settings.routines.team.builderAddStep")}
          </button>
        </div>

        {steps.map((step, index) => {
          const stepPrefix = `${idPrefix}-step-${step.key}`;
          const earlierSteps = steps.slice(0, index).filter((candidate) => candidate.id.length > 0);
          return (
            <section key={step.key} data-team-builder-step={step.id} style={{ ...SUBTLE_BOX_STYLE, gap: 10 }}>
              <div style={{ display: "flex", justifyContent: "flex-end" }}>
                <button
                  type="button"
                  disabled={saving || steps.length === 1}
                  onClick={() => removeStep(step.key)}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(saving || steps.length === 1) }}
                >
                  {t("settings.routines.team.builderRemoveStep")}
                </button>
              </div>
              <div style={FORM_GRID}>
                <div style={FIELD_STYLE}>
                  <label htmlFor={`${stepPrefix}-id`} style={text(12, INK, 500)}>{t("settings.routines.team.builderStepIdLabel")}</label>
                  <input
                    id={`${stepPrefix}-id`}
                    value={step.id}
                    disabled={saving}
                    maxLength={64}
                    onChange={(event) => changeStepId(step.key, event.target.value)}
                    style={{ ...INPUT_STYLE, ...MONO_TEXT }}
                  />
                </div>
                <div style={FIELD_STYLE}>
                  <label htmlFor={`${stepPrefix}-bot`} style={text(12, INK, 500)}>{t("settings.routines.team.builderStepBotLabel")}</label>
                  <select
                    id={`${stepPrefix}-bot`}
                    className="goat2-select"
                    value={step.botId}
                    disabled={saving}
                    onChange={(event) => updateStep(step.key, { botId: event.target.value })}
                    style={SELECT_STYLE}
                  >
                    <option value="">{t("settings.routines.team.mainBot")}</option>
                    {bots.map((bot) => <option key={bot.botId} value={bot.botId}>{bot.name}</option>)}
                    {botGone(step) ? <option value={step.botId} disabled>{step.botId} — {t("settings.routines.appEvent.unavailableConnection")}</option> : null}
                  </select>
                </div>
                <div style={FIELD_STYLE}>
                  <label htmlFor={`${stepPrefix}-failure`} style={text(12, INK, 500)}>{t("settings.routines.team.builderStepFailureLabel")}</label>
                  <select
                    id={`${stepPrefix}-failure`}
                    className="goat2-select"
                    value={step.onFailure}
                    disabled={saving}
                    onChange={(event) => updateStep(step.key, { onFailure: event.target.value as TeamRoutineStepFailurePolicy })}
                    style={SELECT_STYLE}
                  >
                    <option value="abort">{t("settings.routines.team.onFailure.abort")}</option>
                    <option value="skip_dependents">{t("settings.routines.team.onFailure.skip_dependents")}</option>
                    <option value="continue">{t("settings.routines.team.onFailure.continue")}</option>
                  </select>
                </div>
              </div>
              <div style={FIELD_STYLE}>
                <label htmlFor={`${stepPrefix}-prompt`} style={text(12, INK, 500)}>{t("settings.routines.team.builderStepPromptLabel")}</label>
                <textarea
                  id={`${stepPrefix}-prompt`}
                  rows={3}
                  value={step.prompt}
                  disabled={saving}
                  placeholder={t("settings.routines.team.builderStepPromptPlaceholder")}
                  onChange={(event) => updateStep(step.key, { prompt: event.target.value })}
                  style={{ ...INPUT_STYLE, resize: "vertical" }}
                />
              </div>
              {earlierSteps.length > 0 ? (
                <fieldset style={{ border: 0, padding: 0, margin: 0, display: "flex", flexDirection: "column", gap: 6 }}>
                  <legend style={{ ...text(12, INK, 500), padding: 0 }}>{t("settings.routines.team.builderStepDependsLabel")}</legend>
                  <div style={BADGE_ROW}>
                    {earlierSteps.map((candidate) => (
                      <label key={candidate.key} style={{ display: "inline-flex", alignItems: "center", gap: 5, ...text(12, MUTED) }}>
                        <input
                          type="checkbox"
                          checked={step.dependsOn.includes(candidate.id)}
                          disabled={saving}
                          onChange={() => toggleDependency(step.key, candidate.id)}
                        />
                        <span style={MONO_TEXT}>{candidate.id}</span>
                      </label>
                    ))}
                  </div>
                </fieldset>
              ) : null}
            </section>
          );
        })}

        {error ? <div role="alert" style={ERROR_STYLE}><HostErrorText message={error} /></div> : null}
        <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
          <button type="submit" disabled={saving} style={{ ...PRIMARY_BUTTON, ...disabledStyle(saving) }}>
            {saving ? t("settings.routines.team.builderSavingButton") : t("settings.routines.team.builderSaveButton")}
          </button>
          <button type="button" disabled={saving} onClick={() => { form.clear(); onClose(); }} style={{ ...SECONDARY_BUTTON, ...disabledStyle(saving) }}>
            {t("settings.routines.cancelButton")}
          </button>
        </div>
      </form>
    </section>
  );
}

export interface TeamRoutinesPanelProps {
  readonly catalog?: TeamRoutinesCatalogPort;
  readonly routines: readonly RoutineEntry[];
  readonly bots: readonly RoutineBotOption[];
  readonly locale: WebLocale;
  readonly onCreateScheduledRoutine: (input: CreateRoutineInput) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onToggleEnabled: (id: string, enabled: boolean) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onRunNow: (id: string) => Promise<RoutinesMutationResult<RoutineEntry>>;
  readonly onDeleteScheduledRoutine: (id: string) => Promise<RoutinesMutationResult>;
}

export function TeamRoutinesPanel({
  catalog,
  routines,
  bots,
  locale,
  onCreateScheduledRoutine,
  onToggleEnabled,
  onRunNow,
  onDeleteScheduledRoutine,
}: TeamRoutinesPanelProps) {
  const t = useWebT();
  const hostClient = useOptionalHostClient();
  const [bound, setBound] = useState(() => {
    const resolved = catalog ?? createHostTeamRoutinesCatalog(hostClient);
    return {
      catalog,
      hostClient,
      resource: createTeamRoutinesResource(resolved),
    };
  });
  if (bound.catalog !== catalog || bound.hostClient !== hostClient) {
    const resolved = catalog ?? createHostTeamRoutinesCatalog(hostClient);
    setBound({
      catalog,
      hostClient,
      resource: createTeamRoutinesResource(resolved),
    });
  }
  const catalogState = useSyncExternalStore(bound.resource.subscribe, bound.resource.getSnapshot);
  // A half-written team routine opens the builder on it again.
  const [keptBuilder] = useKeptText<TeamRoutineForm>(TEAM_ROUTINE_PLACE);
  const [builderOpen, setBuilderOpen] = useState(keptBuilder !== undefined);

  const displays: readonly TeamRoutineDisplay[] = (() => {
    const referencedByFileId = new Map<string, RoutineEntry[]>();
    const inlineEntries: Array<{ readonly spec: TeamRoutineView; readonly routine: RoutineEntry }> = [];
    for (const routine of routines) {
      const reference = parseTeamRoutineRefPrompt(routine.prompt);
      if (reference) {
        const list = referencedByFileId.get(reference);
        if (list) list.push(routine);
        else referencedByFileId.set(reference, [routine]);
      }
      const spec = parseInlineTeamRoutinePrompt(routine.prompt);
      if (spec) inlineEntries.push({ spec, routine });
    }
    const fileRoutines = catalogState.status === "ready" ? catalogState.result.routines : [];
    const items: TeamRoutineDisplay[] = [];
    for (const [index, spec] of fileRoutines.entries()) {
      const resolvableId = resolvableFileSpecId(spec);
      const matches = resolvableId ? (referencedByFileId.get(resolvableId) ?? []) : [];
      if (matches.length === 0) {
        items.push({
          key: `file:${spec.sourceFile ?? `${spec.id}:${index}`}`,
          spec,
          scheduledRoutine: null,
          inline: false,
          resolvableFile: resolvableId !== null,
        });
      } else {
        for (const scheduledRoutine of matches) {
          items.push({
            key: `file-schedule:${scheduledRoutine.id}`,
            spec,
            scheduledRoutine,
            inline: false,
            resolvableFile: true,
          });
        }
      }
    }
    for (const entry of inlineEntries) {
      items.push({
        key: `inline:${entry.routine.id}`,
        spec: entry.spec,
        scheduledRoutine: entry.routine,
        inline: true,
        resolvableFile: false,
      });
    }
    return items;
  })();

  const existingIds = new Set(displays.map((display) => display.spec.id));
  const issues = catalogState.status === "ready" ? catalogState.result.issues : [];

  return (
    <section aria-label={t("settings.routines.team.title")} style={{ display: "flex", flexDirection: "column", gap: 14 }}>
      <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{t("settings.routines.team.title")}</h2>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>{t("settings.routines.team.subtitle")}</p>
        </div>
        <button
          type="button"
          onClick={() => setBuilderOpen((open) => !open)}
          style={builderOpen ? SECONDARY_BUTTON : PRIMARY_BUTTON}
        >
          {builderOpen ? t("settings.routines.team.closeBuilderButton") : t("settings.routines.team.newButton")}
        </button>
      </div>

      {builderOpen ? (
        <TeamRoutineBuilder
          bots={bots}
          existingIds={existingIds}
          onCreateScheduledRoutine={onCreateScheduledRoutine}
          onClose={() => setBuilderOpen(false)}
        />
      ) : null}

      {issues.length > 0 ? (
        <section role="alert" aria-label={t("settings.routines.team.issuesHeading", { count: issues.length })} style={SUBTLE_BOX_STYLE}>
          <div style={{ display: "inline-flex", alignItems: "center", gap: 6, ...text(12, INK, 600), fontVariantNumeric: "tabular-nums" }}>
            <span aria-hidden="true" style={{ width: 6, height: 6, borderRadius: 999, backgroundColor: "var(--signal-warning)", flexShrink: 0 }} />
            <span>{t("settings.routines.team.issuesHeading", { count: issues.length })}</span>
          </div>
          {issues.map((issue) => (
            <div key={`${issue.file}:${issue.error}`} style={{ display: "flex", flexDirection: "column", gap: 2 }}>
              <span style={{ ...MONO_TEXT, ...text(12, INK, 500) }}>{issue.file}</span>
              <span style={text(12, MUTED)}>{issue.error}</span>
            </div>
          ))}
        </section>
      ) : null}

      {catalogState.status === "loading" ? (
        <div role="status" style={{ ...CARD_STYLE, gap: 10 }}>
          <span style={text(12, MUTED)}>{t("settings.routines.team.loading")}</span>
          <div aria-hidden="true" style={{ ...SUBTLE_BOX_STYLE, height: 72, padding: 0 }} />
        </div>
      ) : catalogState.status === "error" && displays.length === 0 ? (
        <div role="alert" style={CARD_STYLE}>
          <div style={text(13, INK, 600)}>{t("settings.routines.team.errorTitle")}</div>
          {catalogState.message ? <div style={text(12, MUTED)}><HostErrorText message={catalogState.message} /></div> : null}
          <div>
            <button type="button" onClick={() => bound.resource.reload()} style={SECONDARY_BUTTON}>
              {t("settings.routines.team.retryButton")}
            </button>
          </div>
        </div>
      ) : (catalogState.status === "unavailable" || catalogState.status === "disconnected") && displays.length === 0 ? (
        <div role="status" style={{ ...CARD_STYLE, ...text(12, MUTED) }}>{t("settings.routines.team.unavailable")}</div>
      ) : displays.length === 0 ? (
        <div style={CARD_STYLE}>
          <div style={text(13, INK, 600)}>{t("settings.routines.team.emptyTitle")}</div>
          <div style={text(12, MUTED)}>{t("settings.routines.team.emptyBody")}</div>
        </div>
      ) : (
        displays.map((display) => (
          <TeamRoutineCard
            key={display.key}
            display={display}
            bots={bots}
            locale={locale}
            onCreateScheduledRoutine={onCreateScheduledRoutine}
            onToggleEnabled={onToggleEnabled}
            onRunNow={onRunNow}
            onDeleteScheduledRoutine={onDeleteScheduledRoutine}
          />
        ))
      )}
    </section>
  );
}
