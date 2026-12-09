// GOAT 2 seam: extracts Universal Code Mode (`goat_run`) decomposed inner calls and
// safe `goat_screen_run` metadata from completed log lines and live running items, keyed with
// the same ItemIdOwners rules as projectThread.ts so reused item ids across runs never collide.
import { createContext } from "react";
import {
  isKnownTurnItem,
  type CodeRunInnerCall,
  type ScreenRunMeta,
  type ScreenCallMeta,
  type ScreenTargetLabel,
  type TurnItem,
} from "@goat2/contracts-rs";
import type { LogLine } from "../../../../host/wire.ts";
import {
  resolveGoatMcpItemCall,
  resolveGoatMcpShippedToolId,
} from "../../packages/shared/src/goatMcpToolPresentation.ts";
import { ItemIdOwners } from "./itemKeys.ts";

export interface ToolRowDecoration {
  readonly innerCalls?: ReadonlyArray<CodeRunInnerCall>;
  readonly innerCallsTotal?: number;
  /** The JavaScript of a Code Mode (`goat_run`) cell, from the row's own input; shown on request. */
  readonly cellSource?: string;
  readonly screenRun?: ScreenRunMeta;
}

const NONE: ReadonlyMap<string, ToolRowDecoration> = new Map();

export const ToolRowDecorationsContext =
  createContext<ReadonlyMap<string, ToolRowDecoration>>(NONE);

const SCREEN_RUN_TOOL_RE =
  /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ]|\s*·\s*)|goat-\S+_)?goat_screen_run$/iu;
const GOAT_CALL_TOOL_RE =
  /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ]|\s*·\s*)|goat-\S+_)?goat_call$/iu;

const GENERIC_SCREEN_TITLES = new Set(["screen tool", "goat_screen_run"]);

function isRecord(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function nonEmptyString(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

function nonNegativeFiniteNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : undefined;
}

function nonNegativeInteger(value: unknown): number | undefined {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : undefined;
}

function isMeaningfulScreenTitle(value: unknown): value is string {
  const text = nonEmptyString(value);
  return text !== undefined && !GENERIC_SCREEN_TITLES.has(text.toLowerCase());
}

function isScreenRunDynamicTool(
  toolName: string | null | undefined,
  input: unknown,
): boolean {
  if (typeof toolName !== "string") return false;
  const trimmed = toolName.trim();
  if (SCREEN_RUN_TOOL_RE.test(trimmed)) return true;
  if (!GOAT_CALL_TOOL_RE.test(trimmed) || !isRecord(input)) return false;
  const path = nonEmptyString(input.path) ?? nonEmptyString(input.name) ?? nonEmptyString(input.tool);
  if (path === undefined) return false;
  const lower = path.toLowerCase();
  return lower === "screen.run" || lower === "goat_screen_run" || lower === "surface.screen_run";
}

/** The cell's code when the row is a Code Mode run, called directly or through `goat_call` `code.run`. */
function codeRunCellSource(item: Extract<TurnItem, { readonly type: "dynamic_tool" }>): string | undefined {
  const call = resolveGoatMcpItemCall({ toolName: item.toolName, input: item.input });
  if (resolveGoatMcpShippedToolId(call.toolName) !== "goat_run" || !isRecord(call.input)) return undefined;
  const code = call.input.code;
  return typeof code === "string" && code.trim().length > 0 ? code : undefined;
}

function parseInnerCalls(raw: unknown): ReadonlyArray<CodeRunInnerCall> | undefined {
  if (!Array.isArray(raw) || raw.length === 0) return undefined;
  const parsed: CodeRunInnerCall[] = [];
  for (const entry of raw) {
    if (!isRecord(entry)) continue;
    const path = nonEmptyString(entry.path);
    const status = nonEmptyString(entry.status);
    if (path === undefined || status === undefined) continue;
    const argsSummary = nonEmptyString(entry.argsSummary);
    const durationMs = nonNegativeFiniteNumber(entry.durationMs);
    const summary = nonEmptyString(entry.summary);
    const errorCode = nonEmptyString(entry.errorCode);
    const parallel = typeof entry.parallel === "boolean" ? entry.parallel : undefined;
    parsed.push({
      path,
      status,
      ...(argsSummary !== undefined ? { argsSummary } : {}),
      ...(durationMs !== undefined ? { durationMs } : {}),
      ...(summary !== undefined ? { summary } : {}),
      ...(errorCode !== undefined ? { errorCode } : {}),
      ...(parallel !== undefined ? { parallel } : {}),
    });
  }
  return parsed.length > 0 ? parsed : undefined;
}

function parseScreenTargets(raw: unknown): Array<ScreenTargetLabel> | undefined {
  if (!Array.isArray(raw) || raw.length === 0) return undefined;
  const targets: ScreenTargetLabel[] = [];
  for (const entry of raw) {
    if (!isRecord(entry)) continue;
    const kind = nonEmptyString(entry.kind);
    const label = nonEmptyString(entry.label);
    if (kind === undefined || label === undefined) continue;
    const bundleId = nonEmptyString(entry.bundleId);
    targets.push({
      kind,
      label,
      ...(bundleId !== undefined ? { bundleId } : {}),
    });
  }
  return targets.length > 0 ? targets : undefined;
}

function parseScreenRun(raw: unknown): ScreenRunMeta | undefined {
  if (!isRecord(raw)) return undefined;
  const cellId = nonEmptyString(raw.cellId);
  const title = nonEmptyString(raw.title);
  const status = nonEmptyString(raw.status);
  const action = nonEmptyString(raw.action);
  const actionCount = nonNegativeInteger(raw.actionCount);
  const durationMs = nonNegativeFiniteNumber(raw.durationMs);
  const steps = Array.isArray(raw.steps)
    ? raw.steps
        .map((step) => nonEmptyString(step))
        .filter((step): step is string => step !== undefined)
    : undefined;
  const targets = parseScreenTargets(raw.targets);
  const errorCode = nonEmptyString(raw.errorCode);
  const calls: ScreenCallMeta[] = [];
  if (Array.isArray(raw.calls)) for (const entry of raw.calls.slice(0, 32)) {
    if (!isRecord(entry)) continue;
    const method = nonEmptyString(entry.method);
    const verb = nonEmptyString(entry.verb);
    const outcome = nonEmptyString(entry.outcome);
    const elapsed = nonNegativeInteger(entry.durationMs);
    if (method === undefined || verb === undefined || outcome === undefined || elapsed === undefined) continue;
    const subject = parseScreenTargets([entry.subject])?.[0];
    const shortcut = nonEmptyString(entry.shortcut);
    const errorCode = nonEmptyString(entry.errorCode);
    calls.push({ method, verb, outcome, durationMs: elapsed, ...(subject ? { subject } : {}), ...(shortcut ? { shortcut } : {}), ...(errorCode ? { errorCode } : {}) });
  }
  if (
    calls.length === 0 &&
    cellId === undefined &&
    title === undefined &&
    status === undefined &&
    action === undefined &&
    actionCount === undefined &&
    durationMs === undefined &&
    (steps === undefined || steps.length === 0) &&
    targets === undefined &&
    errorCode === undefined
  ) {
    return undefined;
  }
  return {
    ...(calls.length ? { calls } : {}),
    ...(cellId !== undefined ? { cellId } : {}),
    ...(title !== undefined ? { title } : {}),
    ...(status !== undefined ? { status } : {}),
    ...(action !== undefined ? { action } : {}),
    ...(actionCount !== undefined ? { actionCount } : {}),
    ...(durationMs !== undefined ? { durationMs } : {}),
    ...(steps !== undefined && steps.length > 0 ? { steps } : {}),
    ...(targets !== undefined ? { targets } : {}),
    ...(errorCode !== undefined ? { errorCode } : {}),
  };
}

function extractToolRowDecoration(
  item: Extract<TurnItem, { readonly type: "dynamic_tool" }>,
): ToolRowDecoration | null {
  const meta = isRecord(item.outputMeta) ? item.outputMeta : undefined;
  const output = isRecord(item.output) ? item.output : undefined;

  const innerCalls = parseInnerCalls(meta?.innerCalls) ?? parseInnerCalls(output?.innerCalls);
  const innerCallsTotal =
    nonNegativeInteger(meta?.innerCallsTotal) ?? nonNegativeInteger(output?.innerCallsTotal);
  let screenRun = parseScreenRun(meta?.screenRun) ?? parseScreenRun(output?.screenRun);

  if (isScreenRunDynamicTool(item.toolName, item.input) && isMeaningfulScreenTitle(item.title)) {
    if (screenRun === undefined) {
      screenRun = { title: item.title.trim() };
    } else if (!isMeaningfulScreenTitle(screenRun.title)) {
      screenRun = { ...screenRun, title: item.title.trim() };
    }
  }

  if (innerCalls === undefined && screenRun === undefined) return null;
  const cellSource = innerCalls !== undefined ? codeRunCellSource(item) : undefined;
  return {
    ...(innerCalls !== undefined ? { innerCalls } : {}),
    ...(innerCalls !== undefined && innerCallsTotal !== undefined ? { innerCallsTotal } : {}),
    ...(cellSource !== undefined ? { cellSource } : {}),
    ...(screenRun !== undefined ? { screenRun } : {}),
  };
}

function mergeScreenRun(previous: ScreenRunMeta | undefined, next: ScreenRunMeta): ScreenRunMeta {
  if (previous === undefined) return next;
  const defined = Object.fromEntries(Object.entries(next).filter(([, value]) => value !== undefined));
  return { ...previous, ...defined };
}

/**
 * Extracts per-row decorations (`innerCalls`, `innerCallsTotal`, `screenRun`) from completed
 * thread log lines and live running items. Completed lines claim ownership in log order via
 * `ItemIdOwners` and win once finished; active running items supply live updates (including
 * qualified keys when a later run reuses an earlier item id).
 */
export function toolRowDecorationsByItem(
  lines: ReadonlyArray<LogLine>,
  runningItems?: Readonly<Record<string, TurnItem>> | ReadonlyArray<TurnItem>,
): ReadonlyMap<string, ToolRowDecoration> {
  const owners = new ItemIdOwners();
  const completedKeys = new Set<string>();
  const out = new Map<string, ToolRowDecoration>();

  for (const line of lines) {
    if (line.type !== "item.completed") continue;
    const item = line.item;
    if (!isKnownTurnItem(item) || item.type === "screen_cell") continue;
    const key = owners.claim(item.id, line.runId);
    completedKeys.add(key);
    if (item.type === "dynamic_tool") {
      const decoration = extractToolRowDecoration(item);
      if (decoration !== null) {
        const previous = out.get(key);
        const innerCalls = decoration.innerCalls ?? previous?.innerCalls;
        const innerCallsTotal = decoration.innerCallsTotal ?? previous?.innerCallsTotal;
        const cellSource = decoration.cellSource ?? previous?.cellSource;
        const screenRun = decoration.screenRun !== undefined
          ? mergeScreenRun(previous?.screenRun, decoration.screenRun)
          : previous?.screenRun;
        out.set(key, {
          ...(innerCalls !== undefined ? { innerCalls } : {}),
          ...(innerCallsTotal !== undefined ? { innerCallsTotal } : {}),
          ...(cellSource !== undefined ? { cellSource } : {}),
          ...(screenRun !== undefined ? { screenRun } : {}),
        });
      }
    }
  }

  const runningList =
    runningItems === undefined
      ? []
      : Array.isArray(runningItems)
        ? runningItems
        : Object.values(runningItems);

  for (const item of runningList) {
    if (!isKnownTurnItem(item) || item.type !== "dynamic_tool") continue;
    const key = owners.key(item.id, item.runId);
    if (completedKeys.has(key)) continue;
    const decoration = extractToolRowDecoration(item);
    if (decoration !== null) out.set(key, decoration);
  }

  return out;
}

const staticDecorationsCache = new WeakMap<
  ReadonlyArray<LogLine>,
  ReadonlyMap<string, ToolRowDecoration>
>();

const runningDecorationsCache = new WeakMap<
  ReadonlyArray<LogLine>,
  WeakMap<Readonly<Record<string, TurnItem>>, ReadonlyMap<string, ToolRowDecoration>>
>();

/** WeakMap-cached wrapper for V1ThreadTimeline so repeated renders avoid rescanning lines. */
export function cachedToolRowDecorations(
  lines: ReadonlyArray<LogLine>,
  running?: Readonly<Record<string, TurnItem>>,
): ReadonlyMap<string, ToolRowDecoration> {
  if (running === undefined || Object.keys(running).length === 0) {
    const cached = staticDecorationsCache.get(lines);
    if (cached !== undefined) return cached;
    const computed = toolRowDecorationsByItem(lines);
    staticDecorationsCache.set(lines, computed);
    return computed;
  }
  let byRunning = runningDecorationsCache.get(lines);
  if (byRunning === undefined) {
    byRunning = new WeakMap();
    runningDecorationsCache.set(lines, byRunning);
  }
  const cached = byRunning.get(running);
  if (cached !== undefined) return cached;
  const computed = toolRowDecorationsByItem(lines, running);
  byRunning.set(running, computed);
  return computed;
}
