// Part 6A (Track 6A-3): which browser engine drew an agent's tab, from what the host recorded.
//
// Each finished goat_screen_run cell has a screen_cell item naming its engine and the host's choice
// (`ScreenCell.engine` / `engineChoice`, Browser 4.1 P3-11: machine, engine, reason and every attempt); the tool's
// host-authored result envelope may carry the same choice (`ScreenRunResult.engine`). Only that envelope is read, as
// `screenCellThumbnails.tsx` explicitCellId does; the cell's own value is user-controlled and never inspected. A
// malformed choice is dropped and the cell's engine alone is used.
import { isKnownTurnItem, type BrowserEngine, type EngineAttempt, type EngineChoice } from "@goat2/contracts-rs";

import { extractRuntimeTabId } from "../../../../host/agentCursor.ts";
import type { LogLine } from "../../../../host/wire.ts";
import { latestComputerUseItems, screenCellAssociations } from "../timeline/screenCellThumbnails.tsx";

const SCREEN_TOOL = /(?:^|__)goat_screen_run$/i;

type CompletedLine = Extract<LogLine, { type: "item.completed" }>;
type DynamicTool = Extract<CompletedLine["item"], { type: "dynamic_tool" }>;

/** The engine one screen_run call used, with the host's full choice when the log kept it. */
export interface BrowserEngineInfo {
  readonly engine: BrowserEngine;
  readonly choice: EngineChoice | null;
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

function nonEmpty(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

function engineAttempt(value: unknown): EngineAttempt | null {
  const raw = record(value);
  if (!raw || !nonEmpty(raw.engine) || typeof raw.ok !== "boolean") return null;
  return {
    engine: raw.engine,
    ok: raw.ok,
    ...(typeof raw.reason === "string" ? { reason: raw.reason } : {}),
  };
}

/** A shape-checked EngineChoice, or null. */
export function parseEngineChoice(value: unknown): EngineChoice | null {
  const raw = record(value);
  if (!raw || typeof raw.device !== "string" || !nonEmpty(raw.engine) || typeof raw.reason !== "string") return null;
  if (!Array.isArray(raw.attempts)) return null;
  const attempts: EngineAttempt[] = [];
  for (const entry of raw.attempts) {
    const attempt = engineAttempt(entry);
    if (!attempt) return null;
    attempts.push(attempt);
  }
  return { device: raw.device, engine: raw.engine, reason: raw.reason, attempts };
}

/** The EngineChoice in a goat_screen_run call's host-authored result envelope; null when absent or omitted. */
export function screenRunEngineChoice(item: DynamicTool): EngineChoice | null {
  if (item.outputOmitted) return null;
  const output = record(item.output);
  if (!output) return null;
  const outer = record(output.structuredContent) ?? record(output.result) ?? output;
  const envelope = outer.status === "ok" ? record(outer.value) : outer;
  return envelope ? parseEngineChoice(envelope.engine) : null;
}

const byCallCache = new WeakMap<ReadonlyArray<LogLine>, ReadonlyMap<string, BrowserEngineInfo>>();

/** goat_screen_run tool item id -> the engine it used (calls with no recorded engine are left out). */
export function browserEnginesByToolItem(lines: ReadonlyArray<LogLine>): ReadonlyMap<string, BrowserEngineInfo> {
  const cached = byCallCache.get(lines);
  if (cached) return cached;
  const cells = screenCellAssociations(lines);
  const out = new Map<string, BrowserEngineInfo>();
  for (const line of latestComputerUseItems(lines)) {
    const item = line.item;
    if (!isKnownTurnItem(item) || item.type !== "dynamic_tool" || !item.toolName || !SCREEN_TOOL.test(item.toolName)) continue;
    const cell = cells.get(item.id);
    const choice = screenRunEngineChoice(item) ?? parseEngineChoice(cell?.engineChoice);
    const engine = choice?.engine ?? cell?.engine;
    if (nonEmpty(engine)) out.set(item.id, { engine, choice });
  }
  byCallCache.set(lines, out);
  return out;
}

/**
 * The engine of the latest screen_run call that used this tab (any tab when `tabId` is null); null when none recorded
 * one. Tab ids compare by their runtime id, as the right panel and the preview cards name tabs.
 */
export function latestBrowserEngineForTab(lines: ReadonlyArray<LogLine>, tabId: string | null): BrowserEngineInfo | null {
  const engines = browserEnginesByToolItem(lines);
  if (engines.size === 0) return null;
  const wanted = tabId === null ? null : (extractRuntimeTabId(tabId) ?? tabId);
  let latest: BrowserEngineInfo | null = null;
  for (const line of latestComputerUseItems(lines)) {
    const item = line.item;
    if (!isKnownTurnItem(item) || item.type !== "dynamic_tool") continue;
    const info = engines.get(item.id);
    if (!info) continue;
    const tabs = (item.outputMeta?.screenRun?.targets ?? []).filter((target) => target.kind === "tab");
    if (tabs.length === 0) continue;
    if (wanted === null || tabs.some((target) => target.tabId && (extractRuntimeTabId(target.tabId) ?? target.tabId) === wanted)) {
      latest = info;
    }
  }
  return latest;
}

