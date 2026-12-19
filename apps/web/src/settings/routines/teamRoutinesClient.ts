import type {
  ScheduledTaskSchedule,
  TeamRoutineParseIssue,
  TeamRoutineStepFailurePolicy,
  TeamRoutineStepView,
  TeamRoutineView,
} from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { CommandResult } from "../../host/wire.ts";
import { MIN_ROUTINE_INTERVAL_MS, normalizeWeekdays, validateTimeOfDay, type RoutineSchedule } from "./types.ts";

export const TEAM_ROUTINE_INLINE_PREFIX = "goat-team-routine/v1\n";
export const TEAM_ROUTINE_REF_PREFIX = "team-routine:";

const SAFE_ID = /^[A-Za-z0-9_-]{1,64}$/;
const MAX_TEAM_ROUTINE_STEPS = 16;
const DEFAULT_TEAM_PARALLEL_STEPS = 2;

export type TeamRoutinesCatalogResult =
  | {
      readonly ok: true;
      readonly routines: readonly TeamRoutineView[];
      readonly issues: readonly TeamRoutineParseIssue[];
    }
  | {
      readonly ok: false;
      readonly kind: "unavailable" | "disconnected" | "error";
      readonly message?: string;
    };

export interface TeamRoutinesCatalogPort {
  listTeamRoutines(): Promise<TeamRoutinesCatalogResult>;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function isDisconnectedResult(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  return code === "not_connected" || code === "disconnected" || reason === "not_connected" || reason === "disconnected";
}

function isUnsupportedResult(result: CommandResult): boolean {
  const code = String(result.error?.code ?? "");
  const reason = result.error?.reason ?? "";
  const message = result.error?.message ?? "";
  return (
    code === "bad_frame" ||
    code === "unsupported" ||
    code === "unsupported_command" ||
    code === "not_available" ||
    code === "unimplemented" ||
    reason === "bad_frame" ||
    reason === "unsupported" ||
    reason === "unsupported_command" ||
    reason === "not_available" ||
    reason === "unimplemented" ||
    /not a valid [a-z0-9_]+ frame/i.test(message) ||
    /unsupported command/i.test(message) ||
    /unknown command/i.test(message) ||
    /unknown variant/i.test(message)
  );
}

function parseSchedule(raw: unknown): ScheduledTaskSchedule | null {
  if (!isRecord(raw)) return null;
  if (raw.type === "interval") {
    if (typeof raw.everyMs !== "number" || !Number.isFinite(raw.everyMs)) return null;
    const everyMs = Math.round(raw.everyMs);
    return everyMs >= MIN_ROUTINE_INTERVAL_MS ? { type: "interval", everyMs } : null;
  }
  if (raw.type === "fixed_time") {
    if (typeof raw.timeOfDay !== "string") return null;
    const timeOfDay = validateTimeOfDay(raw.timeOfDay);
    if (!timeOfDay) return null;
    if (raw.weekdays !== undefined && !Array.isArray(raw.weekdays)) return null;
    const rawDays = raw.weekdays as unknown[] | undefined;
    if (rawDays?.some((day) => typeof day !== "number" || !Number.isInteger(day) || day < 0 || day > 6)) return null;
    const weekdays = normalizeWeekdays(rawDays as number[] | undefined);
    return { type: "fixed_time", timeOfDay, ...(weekdays ? { weekdays } : {}) };
  }
  if (raw.type === "webhook") return raw as unknown as ScheduledTaskSchedule;
  return null;
}

function optionalTimeout(raw: unknown, minimum: number, maximum: number): number | null | undefined {
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== "number" || !Number.isFinite(raw)) return undefined;
  const value = Math.round(raw);
  return value >= minimum && value <= maximum ? value : undefined;
}

function optionalGateScript(raw: unknown): string | null | undefined {
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== "string") return undefined;
  const script = raw.trim();
  return script.length > 0 && script.length <= 4000 ? script : undefined;
}

function parseFailurePolicy(raw: unknown): TeamRoutineStepFailurePolicy | null {
  if (raw === undefined) return "abort";
  return raw === "abort" || raw === "skip_dependents" || raw === "continue" ? raw : null;
}

function parseStep(raw: unknown): TeamRoutineStepView | null {
  if (!isRecord(raw) || typeof raw.id !== "string" || !SAFE_ID.test(raw.id)) return null;
  if (typeof raw.prompt !== "string" || raw.prompt.trim().length === 0) return null;
  if (raw.botId !== undefined && raw.botId !== null && typeof raw.botId !== "string") return null;
  if (raw.dependsOn !== undefined && !Array.isArray(raw.dependsOn)) return null;
  const rawDependencies = (raw.dependsOn ?? []) as unknown[];
  if (rawDependencies.some((dependency) => typeof dependency !== "string")) return null;
  const onFailure = parseFailurePolicy(raw.onFailure);
  if (!onFailure) return null;
  const gateScript = optionalGateScript(raw.gateScript);
  const gateTimeoutMs = optionalTimeout(raw.gateTimeoutMs, 100, 120_000);
  const timeoutMs = optionalTimeout(raw.timeoutMs, 1_000, 600_000);
  if (gateScript === undefined || gateTimeoutMs === undefined || timeoutMs === undefined) return null;
  return {
    id: raw.id,
    ...(typeof raw.botId === "string" && raw.botId.length > 0 ? { botId: raw.botId } : {}),
    prompt: raw.prompt,
    ...((rawDependencies as string[]).length > 0 ? { dependsOn: [...(rawDependencies as string[])] } : {}),
    ...(gateScript ? { gateScript } : {}),
    ...(gateTimeoutMs !== null ? { gateTimeoutMs } : {}),
    onFailure,
    ...(timeoutMs !== null ? { timeoutMs } : {}),
  };
}

/** Layer independent steps into stable Kahn topological stages. Invalid or cyclic graphs set hasCycle. */
export function computeTeamRoutineStages(
  steps: readonly TeamRoutineStepView[],
): { readonly stages: readonly (readonly TeamRoutineStepView[])[]; readonly hasCycle: boolean } {
  const byId = new Map<string, TeamRoutineStepView>();
  for (const step of steps) {
    if (byId.has(step.id)) return { stages: [], hasCycle: true };
    byId.set(step.id, step);
  }

  const indegree = new Map<string, number>(steps.map((step) => [step.id, 0]));
  const dependents = new Map<string, string[]>();
  for (const step of steps) {
    const uniqueDependencies = new Set(step.dependsOn ?? []);
    for (const dependency of uniqueDependencies) {
      if (dependency === step.id || !byId.has(dependency)) return { stages: [], hasCycle: true };
      indegree.set(step.id, (indegree.get(step.id) ?? 0) + 1);
      const children = dependents.get(dependency) ?? [];
      children.push(step.id);
      dependents.set(dependency, children);
    }
  }

  let current = steps.filter((step) => indegree.get(step.id) === 0);
  const stages: TeamRoutineStepView[][] = [];
  let visited = 0;
  while (current.length > 0) {
    stages.push(current);
    visited += current.length;
    const next: TeamRoutineStepView[] = [];
    for (const step of current) {
      for (const childId of dependents.get(step.id) ?? []) {
        const degree = (indegree.get(childId) ?? 0) - 1;
        indegree.set(childId, degree);
        if (degree === 0) {
          const child = byId.get(childId);
          if (child) next.push(child);
        }
      }
    }
    current = next;
  }
  return { stages, hasCycle: visited !== steps.length };
}

function parseTeamRoutineValue(raw: unknown): TeamRoutineView | null {
  if (!isRecord(raw) || typeof raw.id !== "string" || !SAFE_ID.test(raw.id)) return null;
  if (typeof raw.name !== "string" || raw.name.trim().length === 0 || Array.from(raw.name).length > 160) return null;
  if (raw.enabled !== undefined && typeof raw.enabled !== "boolean") return null;
  if (!Array.isArray(raw.steps) || raw.steps.length === 0 || raw.steps.length > MAX_TEAM_ROUTINE_STEPS) return null;
  const maxParallelSteps = raw.maxParallelSteps ?? DEFAULT_TEAM_PARALLEL_STEPS;
  if (typeof maxParallelSteps !== "number" || !Number.isInteger(maxParallelSteps) || maxParallelSteps < 1 || maxParallelSteps > 4) {
    return null;
  }
  const schedule = parseSchedule(raw.schedule);
  if (!schedule) return null;
  const gateScript = optionalGateScript(raw.gateScript);
  const gateTimeoutMs = optionalTimeout(raw.gateTimeoutMs, 100, 120_000);
  if (gateScript === undefined || gateTimeoutMs === undefined) return null;
  const steps: TeamRoutineStepView[] = [];
  const ids = new Set<string>();
  for (const rawStep of raw.steps) {
    const step = parseStep(rawStep);
    if (!step || ids.has(step.id)) return null;
    ids.add(step.id);
    steps.push(step);
  }
  for (const step of steps) {
    if ((step.dependsOn ?? []).some((dependency) => dependency === step.id || !ids.has(dependency))) return null;
  }
  if (computeTeamRoutineStages(steps).hasCycle) return null;
  if (raw.sourceFile !== undefined && raw.sourceFile !== null && typeof raw.sourceFile !== "string") return null;
  return {
    id: raw.id,
    name: raw.name,
    enabled: raw.enabled !== false,
    schedule,
    ...(gateScript ? { gateScript } : {}),
    ...(gateTimeoutMs !== null ? { gateTimeoutMs } : {}),
    maxParallelSteps,
    steps,
    ...(typeof raw.sourceFile === "string" && raw.sourceFile.length > 0 ? { sourceFile: raw.sourceFile } : {}),
  };
}

/** Parse the exact inline scheduled-prompt directive understood by the Rust scheduler. */
export function parseInlineTeamRoutinePrompt(prompt: string): TeamRoutineView | null {
  const trimmed = prompt.trim();
  if (!trimmed.startsWith(TEAM_ROUTINE_INLINE_PREFIX)) return null;
  try {
    return parseTeamRoutineValue(JSON.parse(trimmed.slice(TEAM_ROUTINE_INLINE_PREFIX.length)));
  } catch {
    return null;
  }
}

/** Return a safe file-based routine id from team-routine:<id>, or null for other prompts. */
export function parseTeamRoutineRefPrompt(prompt: string): string | null {
  const trimmed = prompt.trim();
  if (!trimmed.startsWith(TEAM_ROUTINE_REF_PREFIX)) return null;
  const id = trimmed.slice(TEAM_ROUTINE_REF_PREFIX.length).trim();
  return SAFE_ID.test(id) ? id : null;
}

function toWireSchedule(schedule: RoutineSchedule): ScheduledTaskSchedule {
  if (schedule.type === "interval") {
    return { type: "interval", everyMs: Math.max(MIN_ROUTINE_INTERVAL_MS, Math.round(schedule.everyMs)) };
  }
  if (schedule.type === "fixed_time") {
    const weekdays = normalizeWeekdays(schedule.weekdays);
    return { type: "fixed_time", timeOfDay: schedule.timeOfDay, ...(weekdays ? { weekdays } : {}) };
  }
  // The host refuses an app event trigger on a team routine; it is passed through unchanged.
  if (schedule.type === "app_event") return schedule;
  return {
    type: "webhook",
    ...(schedule.signatureHeader
      ? { signature: { header: schedule.signatureHeader, secretSet: Boolean(schedule.signatureSet) } }
      : {}),
  };
}

/** Serialize the scheduler's camelCase TeamRoutineSpec JSON after its inline prompt marker. */
export function serializeInlineTeamRoutinePrompt(spec: {
  readonly id: string;
  readonly name: string;
  readonly enabled: boolean;
  readonly schedule: RoutineSchedule;
  readonly maxParallelSteps: number;
  readonly gateScript?: string | null;
  readonly gateTimeoutMs?: number | null;
  readonly steps: readonly TeamRoutineStepView[];
}): string {
  const gateScript = spec.gateScript?.trim() || null;
  const wire = {
    id: spec.id,
    name: spec.name,
    enabled: spec.enabled,
    schedule: toWireSchedule(spec.schedule),
    ...(gateScript ? { gateScript } : {}),
    ...(spec.gateTimeoutMs !== null && spec.gateTimeoutMs !== undefined
      ? { gateTimeoutMs: Math.round(spec.gateTimeoutMs) }
      : {}),
    maxParallelSteps: spec.maxParallelSteps,
    steps: spec.steps.map((step) => ({
      id: step.id,
      ...(step.botId ? { botId: step.botId } : {}),
      prompt: step.prompt,
      dependsOn: [...(step.dependsOn ?? [])],
      ...(step.gateScript?.trim() ? { gateScript: step.gateScript.trim() } : {}),
      ...(step.gateTimeoutMs !== undefined ? { gateTimeoutMs: step.gateTimeoutMs } : {}),
      onFailure: step.onFailure,
      ...(step.timeoutMs !== undefined ? { timeoutMs: step.timeoutMs } : {}),
    })),
  };
  return TEAM_ROUTINE_INLINE_PREFIX + JSON.stringify(wire);
}

/** Host-backed file-spec catalog. Inline scheduled prompts are merged by TeamRoutinesPanel. */
export function createHostTeamRoutinesCatalog(client: HostClient | null): TeamRoutinesCatalogPort {
  return {
    async listTeamRoutines(): Promise<TeamRoutinesCatalogResult> {
      if (!client || client.getSnapshot().connection !== "open") return { ok: false, kind: "disconnected" };
      try {
        const result = await client.command({ type: "list_team_routines" });
        if (!result.ok) {
          const kind = isDisconnectedResult(result)
            ? "disconnected"
            : isUnsupportedResult(result)
              ? "unavailable"
              : "error";
          return { ok: false, kind, ...(result.error?.message ? { message: result.error.message } : {}) };
        }
        const value: unknown = result.value;
        const raw = isRecord(value) ? value.teamRoutines : null;
        if (!isRecord(raw) || !Array.isArray(raw.routines) || !Array.isArray(raw.issues)) {
          return { ok: false, kind: "unavailable" };
        }
        const routines = raw.routines.map(parseTeamRoutineValue).filter((routine): routine is TeamRoutineView => routine !== null);
        const issues = raw.issues.filter(
          (issue): issue is TeamRoutineParseIssue =>
            isRecord(issue) && typeof issue.file === "string" && typeof issue.error === "string",
        );
        return { ok: true, routines, issues };
      } catch (error) {
        if (client.getSnapshot().connection !== "open") return { ok: false, kind: "disconnected" };
        return { ok: false, kind: "error", ...(error instanceof Error ? { message: error.message } : {}) };
      }
    },
  };
}

export type TeamRoutinesResourceSnapshot =
  | { readonly status: "loading" }
  | { readonly status: "ready"; readonly result: Extract<TeamRoutinesCatalogResult, { readonly ok: true }> }
  | { readonly status: "disconnected" | "unavailable" | "error"; readonly message?: string };

export interface TeamRoutinesResource {
  subscribe(listener: () => void): () => void;
  getSnapshot(): TeamRoutinesResourceSnapshot;
  reload(): void;
}

/** Subscribable external resource for `TeamRoutinesPanel` (`useSyncExternalStore`, zero React effect hooks). */
export function createTeamRoutinesResource(catalog: TeamRoutinesCatalogPort): TeamRoutinesResource {
  let snapshot: TeamRoutinesResourceSnapshot = { status: "loading" };
  let active = false;
  let generation = 0;
  const listeners = new Set<() => void>();

  const emit = (next: TeamRoutinesResourceSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };

  const fetchNow = () => {
    const token = ++generation;
    if (snapshot.status !== "loading") emit({ status: "loading" });
    void catalog
      .listTeamRoutines()
      .then((result) => {
        if (!active || token !== generation) return;
        if (result.ok) emit({ status: "ready", result });
        else emit({ status: result.kind, ...(result.message ? { message: result.message } : {}) });
      })
      .catch((error: unknown) => {
        if (!active || token !== generation) return;
        emit({ status: "error", ...(error instanceof Error ? { message: error.message } : {}) });
      });
  };

  return {
    subscribe(listener) {
      listeners.add(listener);
      if (!active) {
        active = true;
        if (snapshot.status === "loading") fetchNow();
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          active = false;
          generation += 1;
        }
      };
    },
    getSnapshot() {
      return snapshot;
    },
    reload() {
      if (active) fetchNow();
    },
  };
}
