// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/ComputerUseRunCard.tsx @916b5cc.
// Renders an expanded computer-use call's status, target app/action summary, elapsed duration,
// expandable action steps when present, and linked input history.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useState } from "react";
import * as DateTime from "effect/DateTime";
import { computerUseItemResult } from "@goat2/client/runtime/work-log/computerUse";
import {
  computerUseObservedTarget,
  type ComputerUseRun,
  type ComputerUseRunStatus,
} from "@goat2/client/work-log";
import type { EnvironmentId, OrchestrationV2ProjectedTurnItem } from "@goat2/contracts";
import { localizeDurationText } from "../../durationText.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../../i18n/index.ts";
import { computerUseNoteLabel, computerUseSummaryLabel, computerUseTargetLabel } from "../../timeline/computerUseText.ts";
import { screenOutcomeLabel } from "../../timeline/screenCellRow.ts";
import { ComputerUseIcon } from "../icons/SurfaceUseIcons.tsx";
import { ChevronDownIcon, ClockIcon } from "../solar";
import { Badge } from "../ui/badge";
import { cn } from "../../lib/utils";
import { ComputerUseHistorySection } from "./ComputerUseHistorySection.tsx";
import { asRecord } from "~/lib/records.ts";

export interface ComputerUseRunCardProps {
  readonly run: ComputerUseRun;
  readonly status: ComputerUseRunStatus | null | unknown;
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly environmentId: EnvironmentId;
}

interface ActionStepView {
  readonly id: string;
  readonly label: string;
  readonly status?: string;
}

const STATUS_VARIANT: Readonly<Record<ComputerUseRunStatus, "info" | "success" | "warning" | "error" | "secondary">> = {
  running: "info",
  succeeded: "success",
  unsettled: "warning",
  failed: "error",
  denied: "warning",
  stopped: "secondary",
};

const STATUS_LABEL_KEY: Readonly<Record<ComputerUseRunStatus, WebTranslationKey>> = {
  running: "computerUse.status.running",
  succeeded: "computerUse.status.succeeded",
  unsettled: "computerUse.status.unsettled",
  failed: "computerUse.status.failed",
  denied: "computerUse.status.denied",
  stopped: "computerUse.status.stopped",
};

function normalizeStatus(status: unknown): ComputerUseRunStatus | null {
  if (typeof status !== "string") return null;
  switch (status) {
    case "running":
    case "inProgress":
    case "in_progress":
      return "running";
    case "succeeded":
    case "completed":
    case "done":
      return "succeeded";
    case "unsettled":
      return "unsettled";
    case "failed":
    case "error":
      return "failed";
    case "denied":
    case "declined":
      return "denied";
    case "stopped":
    case "cancelled":
    case "canceled":
      return "stopped";
    default:
      return null;
  }
}

function toEpochMs(value: unknown): number {
  if (value == null) return Number.NaN;
  if (typeof value === "number") return Number.isFinite(value) ? value : Number.NaN;
  if (typeof value === "string") return Date.parse(value);
  if (DateTime.isDateTime(value)) return DateTime.toEpochMillis(value);
  return Number.NaN;
}

function extractScreenRunRecord(output: unknown): Record<string, unknown> | null {
  return asRecord(asRecord(output)?.screenRun);
}

function isGenericScreenSummary(value: string): boolean {
  const lower = value.trim().toLowerCase();
  return lower.length === 0 || lower === "screen tool" || lower === "goat_screen_run";
}

function screenRunSummary(screenRun: Record<string, unknown> | null): string | null {
  if (!screenRun || typeof screenRun.title !== "string") return null;
  const trimmed = screenRun.title.trim();
  return isGenericScreenSummary(trimmed) ? null : trimmed;
}

function screenRunTarget(screenRun: Record<string, unknown> | null): string | null {
  if (!screenRun || !Array.isArray(screenRun.targets)) return null;
  const labels: string[] = [];
  for (const entry of screenRun.targets) {
    const target = asRecord(entry);
    if (!target) continue;
    const label =
      (typeof target.label === "string" && target.label.trim()) ||
      (typeof target.bundleId === "string" && target.bundleId.trim()) ||
      "";
    if (label && !labels.includes(label)) {
      labels.push(label);
    }
  }
  return labels.length > 0 ? labels.join(", ") : null;
}

function parseDurationMs(item: OrchestrationV2ProjectedTurnItem["item"]): number | null {
  const rawItem = asRecord(item);
  const direct = rawItem?.durationMs;
  if (typeof direct === "number" && Number.isFinite(direct) && direct >= 0) {
    return direct;
  }
  const output = item.type === "dynamic_tool" ? asRecord(item.output) : null;
  const screenRun = extractScreenRunRecord(output);
  const outputDuration = output?.durationMs ?? output?.duration_ms ?? screenRun?.durationMs;
  if (typeof outputDuration === "number" && Number.isFinite(outputDuration) && outputDuration >= 0) {
    return outputDuration;
  }
  const start = toEpochMs(item.startedAt);
  const end = toEpochMs(item.completedAt);
  if (Number.isFinite(start) && Number.isFinite(end) && end >= start) {
    return end - start;
  }
  return null;
}

function formatDuration(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
  const mins = Math.floor(seconds / 60);
  const rem = Math.round(seconds % 60);
  return rem === 0 ? `${mins}m` : `${mins}m ${rem}s`;
}

function extractActionSteps(
  run: ComputerUseRun,
  item: OrchestrationV2ProjectedTurnItem["item"],
): ReadonlyArray<ActionStepView> {
  const candidates: unknown[] = [];
  const runRecord = asRecord(run);
  if (Array.isArray(runRecord?.steps)) candidates.push(...runRecord.steps);
  if (item.type === "dynamic_tool") {
    const input = asRecord(item.input);
    const output = asRecord(item.output);
    const structured = asRecord(output?.structuredContent);
    const screenRun = extractScreenRunRecord(output);
    if (Array.isArray(input?.steps)) candidates.push(...input.steps);
    if (Array.isArray(output?.steps)) candidates.push(...output.steps);
    if (Array.isArray(output?.actions)) candidates.push(...output.actions);
    if (Array.isArray(structured?.steps)) candidates.push(...structured.steps);
    if (Array.isArray(screenRun?.steps)) candidates.push(...screenRun.steps);
  }
  const steps: ActionStepView[] = [];
  for (let index = 0; index < candidates.length; index += 1) {
    const entry = candidates[index];
    if (typeof entry === "string" && entry.trim()) {
      steps.push({ id: `step-${index}`, label: entry.trim() });
      continue;
    }
    const obj = asRecord(entry);
    if (!obj) continue;
    const rawLabel =
      (typeof obj.summary === "string" && obj.summary.trim()) ||
      (typeof obj.description === "string" && obj.description.trim()) ||
      (typeof obj.label === "string" && obj.label.trim()) ||
      (typeof obj.action === "string" && obj.action.trim()) ||
      (typeof obj.tool === "string" && obj.tool.trim()) ||
      "";
    if (!rawLabel) continue;
    const stepStatus = typeof obj.status === "string" && obj.status.trim() ? obj.status.trim() : undefined;
    steps.push({
      id: typeof obj.id === "string" && obj.id.trim() ? obj.id.trim() : `step-${index}`,
      label: rawLabel,
      ...(stepStatus ? { status: stepStatus } : {}),
    });
  }
  return steps;
}

export function ComputerUseRunCard(props: ComputerUseRunCardProps) {
  const t = useWebT();
  const locale = useWebLocale();
  const [stepsOpen, setStepsOpen] = useState(false);
  const wireItem = props.projectedItem.item;
  const wireOutput = wireItem.type === "dynamic_tool" ? wireItem.output : undefined;
  const screenRun = extractScreenRunRecord(wireOutput);
  const target =
    (wireItem.type === "dynamic_tool" ? computerUseObservedTarget(wireOutput) : null) ??
    props.run.target ??
    props.run.app?.name ??
    props.run.app?.bundleId ??
    screenRunTarget(screenRun) ??
    null;

  const baseStatus = normalizeStatus(props.status) ?? normalizeStatus(wireItem.status);
  const { status, note } = computerUseItemResult(props.run, baseStatus, wireOutput, undefined);
  const durationMs = parseDurationMs(wireItem);
  const steps = extractActionSteps(props.run, wireItem);
  const rawSummary = props.run.summary.trim();
  const summaryText = isGenericScreenSummary(rawSummary)
    ? (screenRunSummary(screenRun) ?? computerUseSummaryLabel(props.run, locale))
    : computerUseSummaryLabel(props.run, locale);

  if (status === null && target === null && !summaryText && steps.length === 0) {
    return null;
  }

  return (
    <div
      className="ms-7 mt-1 mb-1.5 flex min-w-0 flex-col gap-2 rounded-lg border border-border/70 bg-card/50 px-3 py-2 text-foreground"
      data-computer-use-run={props.run.tool}
      onClick={(event) => event.stopPropagation()}
    >
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <ComputerUseIcon aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
          {status !== null ? (
            <Badge size="sm" variant={STATUS_VARIANT[status]} data-computer-use-status={status}>
              {t(STATUS_LABEL_KEY[status])}
            </Badge>
          ) : null}
          {summaryText ? (
            <span className="min-w-0 truncate font-medium text-foreground">{summaryText}</span>
          ) : null}
          {target !== null ? (
            <span data-computer-use-target="" className="min-w-0 truncate text-muted-foreground">
              {computerUseTargetLabel(target, locale)}
            </span>
          ) : null}
        </div>
        {durationMs !== null ? (
          <span
            data-computer-use-duration=""
            className="inline-flex shrink-0 items-center gap-1 text-2xs text-muted-foreground tabular-nums"
          >
            <ClockIcon aria-hidden="true" className="size-3" />
            {localizeDurationText(formatDuration(durationMs), locale)}
          </span>
        ) : null}
      </div>

      {note !== null ? (
        <p data-computer-use-note="" className="text-xs text-muted-foreground">
          {computerUseNoteLabel(note, locale)}
        </p>
      ) : null}

      {steps.length > 0 ? (
        <div className="border-t border-border/50 pt-1.5">
          <button
            type="button"
            aria-expanded={stepsOpen}
            data-computer-use-steps-toggle=""
            className="flex w-full items-center justify-between gap-2 rounded-md py-0.5 text-left text-2xs font-medium text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
            onClick={() => setStepsOpen((open) => !open)}
          >
            <span>
              {steps.length === 1
                ? t("computerUse.actionStepOne", { count: steps.length })
                : t("computerUse.actionStepOther", { count: steps.length })}
            </span>
            <ChevronDownIcon
              aria-hidden="true"
              className={cn("size-3.5 shrink-0 transition-transform", stepsOpen && "rotate-180")}
            />
          </button>
          {stepsOpen ? (
            <ol data-computer-use-steps="" className="mt-1.5 space-y-1 pl-4 text-xs text-muted-foreground list-decimal">
              {steps.map((step) => (
                <li key={step.id} className="leading-snug">
                  <span className="text-foreground/90">{step.label}</span>
                  {step.status ? (
                    <span className="ml-1.5 text-2xs text-muted-foreground">({screenOutcomeLabel(step.status, locale)})</span>
                  ) : null}
                </li>
              ))}
            </ol>
          ) : null}
        </div>
      ) : null}

      <ComputerUseHistorySection
        key={`${props.environmentId}:${props.projectedItem.sourceThreadId}`}
        environmentId={props.environmentId}
        threadId={props.projectedItem.sourceThreadId}
        hideWithoutPermission
      />
    </div>
  );
}
