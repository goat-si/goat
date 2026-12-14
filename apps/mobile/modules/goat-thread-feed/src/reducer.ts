/**
 * Test-harness reference implementation of the row batch contract (`contract.test.ts` and RN
 * unit-test harnesses). Production feed reduction runs exclusively in the Rust SSOT
 * (`crates/goat2-client-core/src/projection/reducer.rs` via `goat2-client-ffi`).
 */
import {
  TEXT_LANES_BY_KIND,
  type FeedRow,
  type RowBatch,
  type RowBatchDiff,
  type RowBatchRejection,
  type RowBatchResult,
  type TextLane,
  type TextLaneName,
} from "./contract.ts";
import { isCount, isHttpUrl, isObject, ROW_SCHEMA, validateRow } from "./validate.ts";

export { isHttpUrl, ROW_SCHEMA, validateRow };

export interface FeedState {
  readonly revision: number;
  readonly rows: ReadonlyArray<FeedRow>;
}

export function emptyFeedState(): FeedState {
  return { revision: 0, rows: [] };
}

const isHighSurrogate = (code: number) => code >= 0xd800 && code <= 0xdbff;
const isLowSurrogate = (code: number) => code >= 0xdc00 && code <= 0xdfff;

class Rejected extends Error {
  constructor(readonly reason: RowBatchRejection) {
    super(reason);
  }
}

const reject = (reason: RowBatchRejection): never => {
  throw new Rejected(reason);
};

function laneOf(row: FeedRow, lane: TextLaneName): TextLane {
  return row[lane] ?? { base: 0, value: "" };
}

function withLane(row: FeedRow, lane: TextLaneName, next: TextLane): FeedRow {
  return { ...row, [lane]: next } as FeedRow;
}

export function applyRowBatch(
  state: FeedState,
  batch: RowBatch,
): { readonly state: FeedState; readonly result: RowBatchResult } {
  const refuse = (reason: RowBatchRejection, opIndex: number) => ({
    state,
    result: { accepted: false as const, revision: state.revision, reason, opIndex },
  });
  if (!isObject(batch) || !isCount(batch.fromRevision) || !isCount(batch.revision) || !Array.isArray(batch.ops)) {
    return refuse("invalid", -1);
  }
  if (batch.fromRevision !== state.revision) return refuse("revision_gap", -1);
  if (batch.revision <= batch.fromRevision) return refuse("invalid", -1);

  let rows: FeedRow[] = [...state.rows];
  const byId = new Map(rows.map((row) => [row.id, row]));
  const removedDuringBatch = new Set<string>();
  const updatedIds = new Set<string>();
  const textKeys = new Set<string>();
  let reset = false;

  const opIndex = { value: 0 };
  try {
    batch.ops.forEach((op: unknown, index) => {
      opIndex.value = index;
      if (!isObject(op)) reject("invalid");
      const o = op as Record<string, unknown>;
      switch (o.op) {
        case "insert": {
          if (!(o.afterId === null || typeof o.afterId === "string") || !Array.isArray(o.rows)) reject("invalid");
          const incoming = (o.rows as unknown[]).map((raw) => validateRow(raw) ?? reject("invalid"));
          const seen = new Set<string>();
          for (const row of incoming) {
            if (seen.has(row.id) || byId.has(row.id)) reject("duplicate_id");
            seen.add(row.id);
          }
          let at = 0;
          if (o.afterId !== null) {
            const position = rows.findIndex((row) => row.id === o.afterId);
            if (position === -1) reject("unknown_id");
            at = position + 1;
          }
          rows = [...rows.slice(0, at), ...incoming, ...rows.slice(at)];
          for (const row of incoming) byId.set(row.id, row);
          break;
        }
        case "appendText": {
          if (
            typeof o.id !== "string" ||
            (o.lane !== "text" && o.lane !== "output") ||
            !isCount(o.offset) ||
            !isCount(o.base) ||
            typeof o.text !== "string"
          ) {
            reject("invalid");
          }
          const lane = o.lane as TextLaneName;
          const row = byId.get(o.id as string) ?? reject("unknown_id");
          if (!TEXT_LANES_BY_KIND[row.kind].includes(lane)) reject("invalid");
          const held = laneOf(row, lane);
          if ((o.offset as number) !== held.base + held.value.length) reject("offset_mismatch");
          const base = o.base as number;
          if (base < held.base) reject("invalid");
          const joined = held.value + (o.text as string);
          const drop = base - held.base;
          if (drop > joined.length) reject("invalid");
          if (
            drop > 0 &&
            drop < joined.length &&
            isHighSurrogate(joined.charCodeAt(drop - 1)) &&
            isLowSurrogate(joined.charCodeAt(drop))
          ) {
            reject("invalid");
          }
          const next = withLane(row, lane, { base, value: joined.slice(drop) });
          rows[rows.indexOf(row)] = next;
          byId.set(next.id, next);
          textKeys.add(next.id + ":" + lane);
          break;
        }
        case "replaceText": {
          if (
            typeof o.id !== "string" ||
            (o.lane !== "text" && o.lane !== "output") ||
            !isCount(o.base) ||
            typeof o.text !== "string"
          ) {
            reject("invalid");
          }
          const lane = o.lane as TextLaneName;
          const row = byId.get(o.id as string) ?? reject("unknown_id");
          if (!TEXT_LANES_BY_KIND[row.kind].includes(lane)) reject("invalid");
          const next = withLane(row, lane, { base: o.base as number, value: o.text as string });
          rows[rows.indexOf(row)] = next;
          byId.set(next.id, next);
          textKeys.add(next.id + ":" + lane);
          break;
        }
        case "updateItem": {
          const incoming = validateRow(o.row) ?? reject("invalid");
          const row = byId.get(incoming.id) ?? reject("unknown_id");
          if (row.kind !== incoming.kind) reject("invalid");
          let next = incoming;
          for (const lane of ["text", "output"] as const) {
            if (incoming[lane] === undefined && row[lane] !== undefined) next = withLane(next, lane, row[lane]!);
          }
          rows[rows.indexOf(row)] = next;
          byId.set(next.id, next);
          updatedIds.add(next.id);
          break;
        }
        case "remove": {
          if (!Array.isArray(o.ids) || !o.ids.every((id) => typeof id === "string")) reject("invalid");
          const ids = o.ids as string[];
          if (new Set(ids).size !== ids.length) reject("invalid");
          for (const id of ids) if (!byId.has(id)) reject("unknown_id");
          const gone = new Set(ids);
          rows = rows.filter((row) => !gone.has(row.id));
          for (const id of ids) {
            byId.delete(id);
            removedDuringBatch.add(id);
          }
          break;
        }
        case "resetWindow": {
          if (!Array.isArray(o.rows)) reject("invalid");
          const incoming = (o.rows as unknown[]).map((raw) => validateRow(raw) ?? reject("invalid"));
          if (new Set(incoming.map((row) => row.id)).size !== incoming.length) reject("duplicate_id");
          rows = incoming;
          byId.clear();
          for (const row of rows) byId.set(row.id, row);
          reset = true;
          break;
        }
        default:
          reject("invalid");
      }
    });
  } catch (error) {
    if (error instanceof Rejected) return refuse(error.reason, opIndex.value);
    throw error;
  }

  const next: FeedState = { revision: batch.revision, rows };
  return { state: next, result: { accepted: true, revision: batch.revision, diff: diffOf() } };

  function diffOf(): RowBatchDiff {
    if (reset) return { reset: true, inserted: [], removed: [], reloaded: [], updated: [], text: [] };
    const oldIds = new Set(state.rows.map((row) => row.id));
    const newIds = new Set(rows.map((row) => row.id));
    const inserted: string[] = [];
    const reloaded: string[] = [];
    const updated: string[] = [];
    const text: string[] = [];
    for (const row of rows) {
      if (!oldIds.has(row.id)) inserted.push(row.id);
      else if (removedDuringBatch.has(row.id)) reloaded.push(row.id);
      else if (updatedIds.has(row.id)) updated.push(row.id);
      else {
        for (const lane of ["text", "output"] as const) {
          if (textKeys.has(row.id + ":" + lane)) text.push(row.id + ":" + lane);
        }
      }
    }
    const removed = state.rows.filter((row) => !newIds.has(row.id)).map((row) => row.id);
    return { reset: false, inserted, removed, reloaded, updated, text };
  }
}

/** Compact view used by the shared fixture: id, kind and held lanes as [base, value]. */
export function summarizeRows(state: FeedState): ReadonlyArray<Record<string, unknown>> {
  return state.rows.map((row) => ({
    id: row.id,
    kind: row.kind,
    ...(row.text ? { text: [row.text.base, row.text.value] } : {}),
    ...(row.output ? { output: [row.output.base, row.output.value] } : {}),
  }));
}
