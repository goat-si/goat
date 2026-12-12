/**
 * Reference implementation of the row batch contract. The Swift and Kotlin `FeedModel`s implement the
 * same rules and run the same fixture (`tests/fixtures/row-batches.json`).
 */
import {
  APPROVAL_DECISIONS,
  FEED_ROW_KINDS,
  STATUS_TONES,
  TEXT_LANES_BY_KIND,
  WORK_STATUSES,
  type FeedRow,
  type FeedRowKind,
  type RowBatch,
  type RowBatchDiff,
  type RowBatchRejection,
  type RowBatchResult,
  type TextLane,
  type TextLaneName,
} from "./contract.ts";

export interface FeedState {
  readonly revision: number;
  readonly rows: ReadonlyArray<FeedRow>;
}

export function emptyFeedState(): FeedState {
  return { revision: 0, rows: [] };
}

type FieldType =
  | "string"
  | "boolean"
  | "count"
  | "height"
  | "status"
  | "tone"
  | "url"
  | "strings"
  | "decisions"
  | "planItems"
  | "mediaItems"
  | "actions";

interface KindSchema {
  readonly required: Readonly<Record<string, FieldType>>;
  readonly optional: Readonly<Record<string, FieldType>>;
}

/** Required and optional fields per kind; unknown extra fields are ignored (newer senders). */
export const ROW_SCHEMA: Readonly<Record<FeedRowKind, KindSchema>> = {
  user: { required: {}, optional: { pending: "boolean", timestamp: "string", meta: "string", actions: "actions" } },
  assistant: {
    required: {},
    optional: { streaming: "boolean", model: "string", meta: "string", actions: "actions" },
  },
  reasoning: { required: {}, optional: { collapsed: "boolean", label: "string" } },
  tool: {
    required: { title: "string", status: "status" },
    optional: { summary: "string", collapsed: "boolean", finished: "boolean" },
  },
  diff: { required: { path: "string", additions: "count", deletions: "count" }, optional: { turnId: "string" } },
  plan: { required: { title: "string", items: "planItems" }, optional: {} },
  approval: {
    required: { requestId: "string", title: "string", decisions: "decisions", labels: "strings" },
    optional: { detail: "string", command: "string", resolved: "boolean" },
  },
  subagent: {
    required: { threadId: "string", title: "string", status: "status" },
    optional: { detail: "string", canSteer: "boolean", steerLabel: "string" },
  },
  artifact: {
    required: { artifactId: "string", title: "string" },
    optional: { subtitle: "string", templateId: "string", templateLabel: "string" },
  },
  media: { required: { items: "mediaItems" }, optional: {} },
  status: { required: { tone: "tone" }, optional: {} },
  separator: { required: { label: "string" }, optional: {} },
  botActivity: {
    required: { threadId: "string", title: "string", status: "status" },
    optional: { machine: "string", detail: "string" },
  },
  htmlRender: {
    required: { uri: "url", title: "string", height: "height" },
    optional: { preloadScript: "string", themeScript: "string", restoreLabel: "string" },
  },
  mcpApp: {
    required: { title: "string", appUri: "url", document: "string", frameDomains: "strings", height: "height" },
    optional: { restoreLabel: "string" },
  },
};

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const isCount = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

/**
 * An http(s) URL with a host and no user info, control characters or whitespace. Kept to plain string
 * rules so the three implementations agree exactly.
 */
export function isHttpUrl(value: string): boolean {
  const lower = value.toLowerCase();
  const rest = lower.startsWith("https://")
    ? value.slice(8)
    : lower.startsWith("http://")
      ? value.slice(7)
      : null;
  if (rest === null) return false;
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x20 || code === 0x7f) return false;
  }
  let end = rest.length;
  for (const stop of ["/", "?", "#"]) {
    const at = rest.indexOf(stop);
    if (at !== -1 && at < end) end = at;
  }
  const authority = rest.slice(0, end);
  return authority.length > 0 && !authority.includes("@");
}

function fieldIsValid(type: FieldType, value: unknown): boolean {
  switch (type) {
    case "string":
      return typeof value === "string";
    case "boolean":
      return typeof value === "boolean";
    case "count":
      return isCount(value);
    case "height":
      return typeof value === "number" && Number.isFinite(value) && value > 0;
    case "status":
      return typeof value === "string" && (WORK_STATUSES as ReadonlyArray<string>).includes(value);
    case "tone":
      return typeof value === "string" && (STATUS_TONES as ReadonlyArray<string>).includes(value);
    case "url":
      return typeof value === "string" && isHttpUrl(value);
    case "strings":
      return Array.isArray(value) && value.every((item) => typeof item === "string");
    case "decisions":
      return (
        Array.isArray(value) &&
        value.length > 0 &&
        new Set(value).size === value.length &&
        value.every((item) => (APPROVAL_DECISIONS as ReadonlyArray<unknown>).includes(item))
      );
    case "planItems":
      return (
        Array.isArray(value) &&
        value.every(
          (item) =>
            isObject(item) &&
            typeof item.text === "string" &&
            (item.state === "pending" || item.state === "active" || item.state === "done"),
        )
      );
    case "mediaItems":
      return (
        Array.isArray(value) &&
        value.every(
          (item) =>
            isObject(item) &&
            typeof item.id === "string" &&
            typeof item.label === "string" &&
            (item.kind === "image" || item.kind === "video" || item.kind === "file"),
        )
      );
    case "actions":
      return (
        Array.isArray(value) &&
        value.every(
          (item) =>
            isObject(item) &&
            typeof item.id === "string" &&
            item.id.length > 0 &&
            typeof item.label === "string" &&
            (item.symbol === undefined || typeof item.symbol === "string"),
        )
      );
  }
}

function laneIsValid(value: unknown): value is TextLane {
  return isObject(value) && isCount(value.base) && typeof value.value === "string";
}

/** The row if it satisfies its kind's schema, else null. */
export function validateRow(value: unknown): FeedRow | null {
  if (!isObject(value) || typeof value.id !== "string" || value.id.length === 0) return null;
  const kind = value.kind;
  if (typeof kind !== "string" || !(FEED_ROW_KINDS as ReadonlyArray<string>).includes(kind)) return null;
  const rowKind = kind as FeedRowKind;
  for (const lane of ["text", "output"] as const) {
    if (value[lane] === undefined) continue;
    if (!TEXT_LANES_BY_KIND[rowKind].includes(lane) || !laneIsValid(value[lane])) return null;
  }
  const schema = ROW_SCHEMA[rowKind];
  for (const [field, type] of Object.entries(schema.required)) {
    if (!fieldIsValid(type, value[field])) return null;
  }
  for (const [field, type] of Object.entries(schema.optional)) {
    if (value[field] !== undefined && !fieldIsValid(type, value[field])) return null;
  }
  // Every approval button has a localized title.
  if (rowKind === "approval" && (value.labels as unknown[]).length !== (value.decisions as unknown[]).length) return null;
  return value as unknown as FeedRow;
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
