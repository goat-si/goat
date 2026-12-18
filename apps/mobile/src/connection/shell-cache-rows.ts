import { makeShellCacheRecord, StoredOrchestrationShellSnapshot } from "@goat2/client-runtime/platform";
import {
  type EnvironmentId,
  type OrchestrationV2ShellSnapshot,
  OrchestrationV2ShellSnapshotJson,
  OrchestrationV2ThreadShellJson,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

import type { ShellCacheRow, ShellCacheRowsWrite } from "../persistence/mobile-database";

/**
 * Per-row shell cache (PERF-P1-06). A shell snapshot is stored as a small head row (record and
 * snapshot fields without lists), one projects row, one order row (thread keys in list order) and
 * one row per thread, so a live update writes only the rows that changed instead of re-encoding
 * and rewriting every thread (219 KB for 150 threads before).
 */
export const SHELL_HEAD_ROW = "head";
export const SHELL_PROJECTS_ROW = "projects";
export const SHELL_ORDER_ROW = "order";
const threadRowKey = (key: string) => `t:${key}`;
const archivedRowKey = (key: string) => `a:${key}`;

const ROWS_PER_CHUNK = 32;
/**
 * Rows one environment's shell cache may hold (one per thread and archived thread, plus three).
 * The cached shell is a resume base, so it is stored whole or not at all: a larger shell is not
 * cached and that machine starts with a full snapshot.
 */
export const SHELL_CACHE_MAX_ROWS_PER_ENVIRONMENT = 2048;

type ShellCacheOrigin = Parameters<typeof makeShellCacheRecord>[2];

/** What the cache holds for one row: the value it was encoded from (when known) and a content digest. */
export interface StoredShellRow {
  readonly source: unknown;
  readonly digest: string;
}
export type ShellRowsState = ReadonlyMap<string, StoredShellRow>;

interface ShellOrder {
  readonly threads: ReadonlyArray<string>;
  readonly archivedThreads: ReadonlyArray<string>;
}

const encodeRecord = Schema.encodeEffect(StoredOrchestrationShellSnapshot);
const encodeProjects = Schema.encodeEffect(OrchestrationV2ShellSnapshotJson.fields.projects);
const encodeThread = Schema.encodeEffect(OrchestrationV2ThreadShellJson);

// See shellCacheEncoding.ts: React Native's setImmediate is a microtask shim, so a timer is the
// only yield that lets the host paint between encoded chunks.
const yieldToHost = Effect.callback<void>((resume) => {
  // @effect-diagnostics-next-line globalTimersInEffect:off - A host timer, not Effect.sleep, is the point.
  const timer = setTimeout(() => resume(Effect.void), 0);
  return Effect.sync(() => clearTimeout(timer));
});

/** Two 32-bit FNV-1a variants plus the length: a changed row is missed only if all three collide. */
export function shellRowDigest(payload: string): string {
  let first = 0x811c9dc5;
  let second = 0x01000193;
  for (let index = 0; index < payload.length; index += 1) {
    const code = payload.charCodeAt(index);
    first = Math.imul(first ^ code, 0x01000193);
    second = Math.imul(second ^ code, 0x5bd1e995) ^ (second >>> 15);
  }
  return `${payload.length}:${(first >>> 0).toString(36)}:${(second >>> 0).toString(36)}`;
}

/** Stable keys for a thread list; a repeated id gets an occurrence suffix. */
function listKeys(threads: ReadonlyArray<{ readonly id: string }>): Array<string> {
  const seen = new Map<string, number>();
  return threads.map((thread) => {
    const count = (seen.get(thread.id) ?? 0) + 1;
    seen.set(thread.id, count);
    return count === 1 ? thread.id : `${thread.id}\u0000${count}`;
  });
}

export interface PlannedShellRowsWrite {
  readonly write: ShellCacheRowsWrite;
  readonly next: ShellRowsState;
  /** The shell has more rows than SHELL_CACHE_MAX_ROWS_PER_ENVIRONMENT: the write clears it. */
  readonly overCap?: true;
}

/**
 * Plans the rows one save must write. Without `previous` (first save of this process, or after a
 * failed write) it replaces every row of the environment.
 */
export const planShellRowsWrite = Effect.fnUntraced(function* (
  previous: ShellRowsState | undefined,
  environmentId: EnvironmentId,
  snapshot: OrchestrationV2ShellSnapshot,
  origin?: ShellCacheOrigin,
) {
  const next = new Map<string, StoredShellRow>();
  const upserts: Array<ShellCacheRow> = [];
  let encodedRows = 0;
  if (
    snapshot.threads.length + snapshot.archivedThreads.length + 3 >
    SHELL_CACHE_MAX_ROWS_PER_ENVIRONMENT
  ) {
    // Checked before anything is encoded: an oversized shell costs no JSON work at all.
    return {
      write: { environmentId, replaceAll: true, upserts: [], deletes: [] },
      next,
      overCap: true,
    } satisfies PlannedShellRowsWrite;
  }
  const keep = (rowKey: string, source: unknown, payload: string) => {
    const digest = shellRowDigest(payload);
    next.set(rowKey, { source, digest });
    if (previous?.get(rowKey)?.digest !== digest) upserts.push({ rowKey, payload });
  };
  const unchanged = (rowKey: string, source: unknown) => {
    const prior = previous?.get(rowKey);
    if (prior === undefined || prior.source === undefined || prior.source !== source) return false;
    next.set(rowKey, prior);
    return true;
  };

  const { threads, archivedThreads, projects, ...fields } = snapshot;
  const head = yield* encodeRecord(
    makeShellCacheRecord(
      environmentId,
      { ...fields, projects: [], threads: [], archivedThreads: [] },
      origin,
    ),
  );
  keep(SHELL_HEAD_ROW, undefined, JSON.stringify(head));
  if (!unchanged(SHELL_PROJECTS_ROW, projects)) {
    keep(SHELL_PROJECTS_ROW, projects, JSON.stringify(yield* encodeProjects(projects)));
  }

  const order: ShellOrder = { threads: listKeys(threads), archivedThreads: listKeys(archivedThreads) };
  keep(SHELL_ORDER_ROW, undefined, JSON.stringify(order));
  const lists = [
    [threads, order.threads, threadRowKey],
    [archivedThreads, order.archivedThreads, archivedRowKey],
  ] as const;
  for (const [rows, keys, rowKeyOf] of lists) {
    for (let index = 0; index < rows.length; index += 1) {
      const row = rows[index]!;
      const rowKey = rowKeyOf(keys[index]!);
      if (unchanged(rowKey, row)) continue;
      if (encodedRows > 0 && encodedRows % ROWS_PER_CHUNK === 0) yield* yieldToHost;
      encodedRows += 1;
      keep(rowKey, row, JSON.stringify(yield* encodeThread(row)));
    }
  }

  const deletes: Array<string> = [];
  if (previous !== undefined) {
    for (const rowKey of previous.keys()) if (!next.has(rowKey)) deletes.push(rowKey);
  }
  return {
    write: {
      environmentId,
      replaceAll: previous === undefined,
      // An incremental write is only valid on top of the rows it was planned against.
      ...(previous === undefined ? {} : { requireRow: SHELL_HEAD_ROW }),
      upserts,
      deletes,
    },
    next,
  } satisfies PlannedShellRowsWrite;
});

export type AssembledShellRows =
  | { readonly _tag: "Empty" }
  | { readonly _tag: "Corrupt"; readonly reason: string }
  | { readonly _tag: "Assembled"; readonly record: unknown; readonly state: ShellRowsState };

/**
 * Ties loaded rows to the decoded objects the shell now holds. The shell keeps unchanged rows by
 * reference, so the first save after a launch encodes only the rows that changed instead of every
 * row of every machine (8,432 rows on a 20-machine phone).
 */
export function bindShellRowSources(
  state: ShellRowsState,
  snapshot: {
    readonly projects: unknown;
    readonly threads: ReadonlyArray<{ readonly id: string }>;
    readonly archivedThreads: ReadonlyArray<{ readonly id: string }>;
  },
): ShellRowsState {
  const next = new Map(state);
  const bind = (rowKey: string, source: unknown) => {
    const stored = next.get(rowKey);
    // A row outside the order (left by an interrupted write) has no digest and is deleted.
    if (stored !== undefined && stored.digest !== "") next.set(rowKey, { source, digest: stored.digest });
  };
  bind(SHELL_PROJECTS_ROW, snapshot.projects);
  const lists = [
    [snapshot.threads, threadRowKey],
    [snapshot.archivedThreads, archivedRowKey],
  ] as const;
  for (const [rows, rowKeyOf] of lists) {
    const keys = listKeys(rows);
    for (let index = 0; index < rows.length; index += 1) bind(rowKeyOf(keys[index]!), rows[index]);
  }
  return next;
}

function isStringArray(value: unknown): value is ReadonlyArray<string> {
  return Array.isArray(value) && value.every((item) => typeof item === "string");
}

/**
 * Rebuilds the stored shell record (the shape `StoredOrchestrationShellSnapshot` decodes) from
 * per-row cache rows. Any missing or unreadable row makes the whole shell a miss.
 */
export function assembleShellRows(rows: ReadonlyArray<ShellCacheRow>): AssembledShellRows {
  if (rows.length === 0) return { _tag: "Empty" };
  const payloads = new Map(rows.map((row) => [row.rowKey, row.payload] as const));
  const parse = (rowKey: string): unknown => {
    const payload = payloads.get(rowKey);
    if (payload === undefined) throw new Error(`missing shell cache row ${rowKey}`);
    return JSON.parse(payload);
  };
  try {
    const head = parse(SHELL_HEAD_ROW) as { snapshot?: Record<string, unknown> };
    const order = parse(SHELL_ORDER_ROW) as Partial<ShellOrder>;
    if (typeof head !== "object" || head === null || typeof head.snapshot !== "object") {
      throw new Error("shell cache head has no snapshot");
    }
    if (!isStringArray(order.threads) || !isStringArray(order.archivedThreads)) {
      throw new Error("shell cache order is malformed");
    }
    const record = {
      ...head,
      snapshot: {
        ...head.snapshot,
        projects: parse(SHELL_PROJECTS_ROW),
        threads: order.threads.map((key) => parse(threadRowKey(key))),
        archivedThreads: order.archivedThreads.map((key) => parse(archivedRowKey(key))),
      },
    };
    const state = new Map<string, StoredShellRow>();
    const seed = (rowKey: string) =>
      state.set(rowKey, { source: undefined, digest: shellRowDigest(payloads.get(rowKey)!) });
    seed(SHELL_HEAD_ROW);
    seed(SHELL_ORDER_ROW);
    seed(SHELL_PROJECTS_ROW);
    for (const key of order.threads) seed(threadRowKey(key));
    for (const key of order.archivedThreads) seed(archivedRowKey(key));
    // Rows outside the order are left over from an interrupted write: the next save deletes them.
    for (const row of rows) if (!state.has(row.rowKey)) state.set(row.rowKey, { source: undefined, digest: "" });
    return { _tag: "Assembled", record, state };
  } catch (cause) {
    return { _tag: "Corrupt", reason: String(cause) };
  }
}

