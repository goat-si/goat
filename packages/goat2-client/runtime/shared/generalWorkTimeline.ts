import { goatCallTarget } from "@goat2/contracts/agentSurface/callArguments";
import { commandDisplayText } from "@goat2/client/work-log";
import { resolveGoatMcpItemCall, resolveGoatMcpShippedToolId } from "@goat2/client/runtime/shared/goatMcpToolPresentation";
import type { generalWorkCopy } from "./generalWorkCopy.ts";

export { generalWorkCopy } from "./generalWorkCopy.ts";

export type GeneralState = "working" | "waiting" | "completed" | "failed" | "stopped" | "unknown";
type Phase = "research" | "document" | "checking" | "working";
type StepKey = Phase | GeneralState | "started" | "preparing" | "plan" | "report";
type Time = number | string | { readonly epochMilliseconds: number } | null;
type Plan = { readonly id: string; readonly text: string; readonly status: string; readonly durationMs?: number | undefined };

/** Common fields of a host item and a phone's visible turn item. Never use the bot conversation here. */
export interface GeneralActivity {
  readonly id: string;
  readonly runId: string | null;
  readonly type: string;
  readonly status?: string;
  readonly startedAt?: Time;
  readonly completedAt?: Time;
  readonly steps?: readonly Plan[];
  readonly attachments?: readonly { readonly name: string }[];
  readonly text?: string;
  readonly markdown?: string;
  readonly streaming?: boolean;
  readonly input?: unknown;
  readonly output?: unknown;
  readonly outputMeta?: unknown;
  readonly toolName?: string | null;
  readonly fileName?: string;
  readonly pattern?: string;
  readonly patterns?: readonly string[];
  readonly exitCode?: number;
}

export interface GeneralStep {
  id: string;
  key: StepKey;
  label?: string;
  state: "active" | "done" | "upcoming" | "paused";
  details: string[];
  count: number;
  elapsedMs: number | null;
}

const finished = { research: "researched", checking: "checked", document: "created", working: "worked" } as const;

export function generalStepName(step: GeneralStep, copy: ReturnType<typeof generalWorkCopy>): string {
  if (step.label) return step.label;
  const key = step.key;
  if (key === "report" || key === "plan") return copy.details;
  if (step.state === "done" && (key === "research" || key === "document" || key === "checking" || key === "working")) return copy[finished[key]];
  return copy[key];
}

export function generalTime(value: Time | undefined): number | null {
  if (value == null) return null;
  const ms = typeof value === "string" ? Date.parse(value) : typeof value === "number" ? value : value.epochMilliseconds;
  return Number.isFinite(ms) ? ms : null;
}

export function generalElapsed(ms: number | null): string {
  if (ms === null || ms < 0) return "";
  const seconds = Math.floor(ms / 1000);
  return String(Math.floor(seconds / 60)) + ":" + String(seconds % 60).padStart(2, "0");
}

function phaseOf(command: string): Phase {
  const program = commandDisplayText(command).trim().replace(/^(?:cd\s+[^;&]+(?:&&|;)\s*)+/u, "");
  if (/^(?:pdfinfo|qpdf|pdftotext|check|test|verify)\b/iu.test(program)) return "checking";
  if (/^(?:rg|ag|grep|ls|find|tree|head|tail|cat|bat|curl|wget|sed|aside\s+exec)\b/iu.test(program)) return "research";
  if (/^(?:pandoc|libreoffice|soffice|wkhtmltopdf|weasyprint)\b|\.(?:pdf|docx?|pptx?|xlsx)\b/iu.test(program)) return "document";
  return "working";
}

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

// The web log retains outputMeta. Mobile projects that same compact metadata as output.
function writtenArtifact(item: GeneralActivity) {
  if (item.type !== "dynamic_tool" || item.status !== "completed") return null;
  const path = resolveGoatMcpShippedToolId(item.toolName) === "goat_call"
    ? goatCallTarget(item.input).path : item.toolName;
  if (typeof path !== "string" || !/(?:^artifact\.|(?:^|[._:-])goat_artifact_)(?:create|update|promote)$/u.test(path)) return null;
  const output = item.outputMeta ?? item.output;
  if (!record(output) || output.isError === true) return null;
  const payload = output.status === "ok" && record(output.value) ? output.value : output;
  const ref = payload.artifact;
  return record(ref) && typeof ref.artifactId === "string" && typeof ref.title === "string" && ref.title.trim()
    ? { id: ref.artifactId, title: ref.title.trim() } : null;
}

function activity(item: GeneralActivity): { phase: Phase; detail: string; report?: string } | null {
  switch (item.type) {
    case "command_execution": {
      const command = typeof item.input === "string" ? commandDisplayText(item.input) : "";
      return { phase: phaseOf(command), detail: command };
    }
    case "web_search":
    case "file_search":
      return { phase: "research", detail: item.pattern ?? item.patterns?.join(", ") ?? item.type };
    case "file_change":
      return { phase: "document", detail: item.fileName ?? item.type };
    case "dynamic_tool": {
      const call = resolveGoatMcpItemCall({ toolName: item.toolName, input: item.input });
      const name = resolveGoatMcpShippedToolId(call.toolName) ?? call.toolName ?? "";
      const args = call.input;
      if ((name === "goat_origin_report" || name === "origin.report") && args && typeof args === "object" &&
          "summary" in args && typeof args.summary === "string" && args.summary.trim() && item.status !== "failed") {
        return { phase: "working", detail: args.summary, report: args.summary.trim().split("\n")[0]?.slice(0, 120) ?? "" };
      }
      const action = call.definition?.summaryAction ?? name;
      const phase = /check|verify|validate/iu.test(action) ? "checking"
        : /read|search|list|lookup|inspect|browse|fetch|status|capabilities/iu.test(action) ? "research"
        : /document|pdf|write_file|edit_file|artifact|slides|sheet/iu.test(action) ? "document" : "working";
      return { phase, detail: name };
    }
    default:
      return null;
  }
}

function planOf(item: GeneralActivity): readonly Plan[] | undefined {
  if (item.type === "todo_list" || item.type === "plan") return item.steps;
  if (item.type !== "proposed_plan" || item.streaming) return undefined;
  return item.markdown?.split("\n").flatMap((line, index) => {
    const match = /^\s*(?:[-*]|\d+[.)])\s+(?:\[([ xX])\]\s+)?(.+)$/u.exec(line);
    return match?.[2] ? [{ id: String(index), text: match[2], status: match[1]?.trim() ? "completed" : "pending" }] : [];
  });
}

function node(key: StepKey, state: GeneralStep["state"], id: string = key): GeneralStep {
  return { key, state, id, details: [], count: 0, elapsedMs: null };
}

/** The run is authoritative. Reports, partial replies and an earlier attempt never settle a task. */
export function projectGeneralWork(input: {
  readonly kind: string | undefined;
  readonly state: GeneralState;
  readonly runId: string | null;
  readonly items: readonly GeneralActivity[];
  readonly now: number;
}) {
  if (input.kind !== "general" && input.kind !== "chore") return null;
  const { state, now } = input;
  const live = state === "working";
  const steps = [node("started", "done")];
  const plans = new Map<string, GeneralStep>();
  const starts = new Map<string, number>();
  let plan: GeneralStep[] = [];
  let phase: GeneralStep | undefined;
  let answer = "";
  let report = "";
  const files = new Set<string>();
  const artifacts = new Map<string, string>();
  for (const item of input.items) {
    if (!input.runId || item.runId !== input.runId) continue;
    if (item.type === "assistant_message" && !item.streaming) {
      if (item.text?.trim()) answer = item.text.trim();
      for (const file of item.attachments ?? []) files.add(file.name);
      phase = undefined;
      continue;
    }
    const snapshot = planOf(item);
    if (snapshot?.length) {
      plan = snapshot.filter(s => s.text.trim()).map(s => {
        const step = plans.get(s.id) ?? node("plan", "upcoming", "plan:" + s.id);
        step.label = s.text.trim();
        step.state = s.status === "completed" ? "done" : s.status === "running" ? (live ? "active" : "paused") : "upcoming";
        step.elapsedMs = s.durationMs ?? step.elapsedMs;
        plans.set(s.id, step);
        return step;
      });
      phase = undefined;
      continue;
    }
    const artifact = writtenArtifact(item);
    if (artifact) artifacts.set(artifact.id, artifact.title);
    const action = artifact ? { phase: "document" as const, detail: artifact.title, report: undefined } : activity(item);
    if (!action) continue;
    if (action.report) {
      report = action.detail;
      const milestone = node("report", "done", "report:" + item.id);
      milestone.label = action.report;
      milestone.details.push(report);
      steps.push(milestone);
      phase = undefined;
      continue;
    }
    const current = plan.find(s => s.state === "active" || s.state === "paused");
    if (!current && phase?.key !== action.phase) {
      phase = node(action.phase, "done", "phase:" + item.id);
      steps.push(phase);
    }
    const step = current ?? phase;
    if (!step) continue;
    step.count++;
    if (action.detail) step.details.push(action.detail);
    const start = generalTime(item.startedAt);
    if (start !== null && !starts.has(step.id)) starts.set(step.id, start);
    const first = starts.get(step.id);
    const end = generalTime(item.completedAt) ?? (live ? now : null);
    if (first != null && end != null) step.elapsedMs = Math.max(0, end - first);
    if (item.status === "failed" || (item.exitCode ?? 0) !== 0) step.state = "paused";
  }
  // A proposed checklist is not evidence that any planned step ran. Keep the
  // independent phases unless a real step can own their disclosure.
  const visiblePlan = live || state === "waiting" ? plan : plan.filter(s => s.state !== "upcoming");
  const owner = visiblePlan.find(s => s.state === "active" || s.state === "paused")
    ?? visiblePlan.find(s => s.state === "done");
  if (owner) {
    const unassigned = steps.filter(s => s.count > 0);
    owner.count += unassigned.reduce((total, s) => total + s.count, 0);
    owner.details = [...unassigned.flatMap(s => s.details), ...owner.details];
    steps.splice(1, steps.length - 1, ...steps.slice(1).filter(s => s.key === "report"));
  }
  steps.push(...visiblePlan);
  if (live && !steps.some(s => s.state === "active")) {
    if (phase && !owner && phase.state === "done") {
      phase.state = "active";
      const start = starts.get(phase.id);
      if (start != null) phase.elapsedMs = Math.max(0, now - start);
    } else {
      const next = steps.findIndex(s => s.state === "upcoming");
      steps.splice(next < 0 ? steps.length : next, 0, node(steps.length === 1 ? "preparing" : "working", "active"));
    }
  }
  if (!live) steps.push(node(state, state === "completed" ? "done" : "paused"));
  for (const title of artifacts.values()) files.add(title);
  const text = answer || report;
  const result = state === "completed" && (text || files.size) ? { text, files: [...files] } : null;
  return { steps, result };
}
