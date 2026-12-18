import { utf8ByteLength } from "@goat2/client";
import { OrchestrationV2ThreadProjectionJson } from "@goat2/contracts";
import {
  omitLocalVisibleTurnItems,
  restoreLocalVisibleTurnItems,
} from "@goat2/shared/orchestrationV2BoundedSnapshot";
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

import { StoredOrchestrationThreadSnapshot } from "./orchestrationCache.ts";

// Keep the full format for web/desktop; older clients discard compact records.
export const COMPACT_THREAD_CACHE_SCHEMA_VERSION = 6 as const;

/**
 * UTF-8 bytes of one stored thread record. A larger thread is not cached (its old row is removed):
 * on a phone one 30 MB thread row costs more to write, read and decode than a fresh server read.
 */
export const THREAD_CACHE_MAX_PAYLOAD_BYTES = 4 * 1024 * 1024;
/** JS time a cache encoder runs before it gives the host a turn. */
export const CACHE_ENCODE_SLICE_MS = 2;
/** A scroll event this recent keeps cache encoders waiting. */
export const CACHE_WRITE_SCROLL_IDLE_MS = 250;
/**
 * Longest one cache write waits for scrolling to stop, over all its slices together, so a long
 * scroll never starves a write.
 */
export const CACHE_WRITE_MAX_SCROLL_WAIT_MS = 2_000;

const StoredCompactThreadSnapshot = StoredOrchestrationThreadSnapshot.mapFields((fields) => ({
  ...fields,
  schemaVersion: Schema.Literal(COMPACT_THREAD_CACHE_SCHEMA_VERSION),
  snapshot: fields.snapshot.mapFields((snapshotFields) => ({
    ...snapshotFields,
    // Required metadata prevents partial compact records from masquerading as full ones.
    turnItemsOmitLocalVisible: Schema.Boolean,
    turnItemCount: Schema.Int,
    visibleTurnItemCount: Schema.Int,
  })),
}));

class InvalidThreadCache extends Data.TaggedError("InvalidThreadCache") {}

/** The encoded record is past THREAD_CACHE_MAX_PAYLOAD_BYTES (bytes is a lower bound once over). */
export class ThreadCacheTooLarge extends Data.TaggedError("ThreadCacheTooLarge")<{
  readonly bytes: number;
}> {}

/** A newer write of the same record started, so this one stopped (latest write wins). */
export class CacheWriteSuperseded extends Data.TaggedError("CacheWriteSuperseded") {}

const encodeSkeleton = Schema.encodeEffect(StoredCompactThreadSnapshot);
const decodeCompatible = Schema.decodeUnknownEffect(
  Schema.fromJsonString(
    Schema.Union([StoredCompactThreadSnapshot, StoredOrchestrationThreadSnapshot]),
  ),
);

let lastScrollActivityMs = Number.NEGATIVE_INFINITY;

/** Lists call this from their scroll handlers; cache encoders wait while scrolling goes on. */
export function noteCacheWriteScrollActivity(nowMs: number = Date.now()): void {
  lastScrollActivityMs = nowMs;
}

export function isCacheWriteScrollActive(nowMs: number = Date.now()): boolean {
  return nowMs - lastScrollActivityMs < CACHE_WRITE_SCROLL_IDLE_MS;
}

// A host timer, not Effect's own yield: React Native's setImmediate is a microtask shim, so only a
// timer lets the host handle touches and paint before the encoder resumes.
const hostTimer = (ms: number) =>
  Effect.callback<void>((resume) => {
    // @effect-diagnostics-next-line globalTimersInEffect:off - A host timer, not Effect.sleep, is the point.
    const timer = setTimeout(() => resume(Effect.void), ms);
    return Effect.sync(() => clearTimeout(timer));
  });

const monotonicNow = (): number =>
  typeof performance === "object" && typeof performance.now === "function"
    ? performance.now()
    : Date.now();

export interface CacheWriteSliceOptions {
  /** JS time between host turns (default CACHE_ENCODE_SLICE_MS). */
  readonly sliceMs?: number;
  /** Monotonic milliseconds. */
  readonly now?: () => number;
  /** Gives the host a turn of at least `ms` (default: a host timer). */
  readonly waitHost?: (ms: number) => Effect.Effect<void>;
  /** Defaults to the scroll activity lists report through noteCacheWriteScrollActivity. */
  readonly isScrolling?: () => boolean;
  /** True once a newer write of the same record has started. */
  readonly isSuperseded?: () => boolean;
}

/**
 * Cooperative time slicing for cache encoders: `start` waits for scrolling to stop, and
 * `checkpoint` hands the host a turn once a slice is used up, waits again while the user scrolls
 * (bounded by CACHE_WRITE_MAX_SCROLL_WAIT_MS) and stops a superseded write.
 */
export function makeCacheWriteSlicer(options: CacheWriteSliceOptions = {}) {
  const now = options.now ?? monotonicNow;
  const sliceMs = options.sliceMs ?? CACHE_ENCODE_SLICE_MS;
  const waitHost = options.waitHost ?? hostTimer;
  const isScrolling = options.isScrolling ?? (() => isCacheWriteScrollActive());
  const isSuperseded = options.isSuperseded ?? (() => false);
  let sliceStart = now();
  // Shared by every slice of this write.
  let scrollWaited = 0;

  const waitForScrollIdle = Effect.gen(function* () {
    while (isScrolling() && scrollWaited < CACHE_WRITE_MAX_SCROLL_WAIT_MS) {
      scrollWaited += CACHE_WRITE_SCROLL_IDLE_MS;
      yield* waitHost(CACHE_WRITE_SCROLL_IDLE_MS);
    }
  });
  const resume = Effect.gen(function* () {
    yield* waitForScrollIdle;
    if (isSuperseded()) return yield* new CacheWriteSuperseded();
    sliceStart = now();
  });

  return {
    start: resume,
    checkpoint: Effect.suspend(() =>
      now() - sliceStart < sliceMs ? Effect.void : waitHost(0).pipe(Effect.andThen(resume)),
    ),
  };
}

type CacheWriteSlicer = ReturnType<typeof makeCacheWriteSlicer>;

type ArrayEncoder = (
  rows: ReadonlyArray<unknown>,
) => Effect.Effect<ReadonlyArray<unknown>, Schema.SchemaError>;

/**
 * Encodes arrays of immutable rows to JSON text one row at a time, remembering each row's JSON by
 * object identity: a reducer that keeps unchanged rows by reference makes a re-encode cost only the
 * rows that changed. `onChars` sees the running length so a caller can stop early.
 */
export function makeCachedRowArrayEncoder(arraySchema: Schema.Top) {
  const encodeRows = Schema.encodeEffect(arraySchema as never) as unknown as ArrayEncoder;
  const encoded = new WeakMap<object, string>();
  return Effect.fnUntraced(function* (
    rows: ReadonlyArray<unknown>,
    slicer: CacheWriteSlicer,
    onChars: (chars: number) => Effect.Effect<void, ThreadCacheTooLarge>,
  ) {
    const parts: Array<string> = new Array(rows.length);
    let chars = 2;
    for (let index = 0; index < rows.length; index += 1) {
      const row = rows[index];
      const cacheable = typeof row === "object" && row !== null;
      let json = cacheable ? encoded.get(row) : undefined;
      if (json === undefined) {
        yield* slicer.checkpoint;
        const [value] = yield* encodeRows([row]);
        json = JSON.stringify(value) ?? "null";
        if (cacheable) encoded.set(row, json);
      }
      parts[index] = json;
      chars += json.length + 1;
      yield* onChars(chars);
    }
    return "[" + parts.join(",") + "]";
  });
}

/** `objectJson` with raw JSON members appended (keys must not already be in it). */
export function appendRawJsonMembers(
  objectJson: string,
  members: ReadonlyArray<readonly [key: string, rawJson: string]>,
): string {
  if (members.length === 0) return objectJson;
  const body = members.map(([key, raw]) => JSON.stringify(key) + ":" + raw).join(",");
  return objectJson === "{}" ? "{" + body + "}" : objectJson.slice(0, -1) + "," + body + "}";
}

const PROJECTION_ROW_FIELDS = ["messages", "runs", "turnItems", "visibleTurnItems"] as const;
type ProjectionRowField = (typeof PROJECTION_ROW_FIELDS)[number];

const rowEncoders: Record<ProjectionRowField, ReturnType<typeof makeCachedRowArrayEncoder>> = {
  messages: makeCachedRowArrayEncoder(OrchestrationV2ThreadProjectionJson.fields.messages),
  runs: makeCachedRowArrayEncoder(OrchestrationV2ThreadProjectionJson.fields.runs),
  turnItems: makeCachedRowArrayEncoder(OrchestrationV2ThreadProjectionJson.fields.turnItems),
  visibleTurnItems: makeCachedRowArrayEncoder(
    OrchestrationV2ThreadProjectionJson.fields.visibleTurnItems,
  ),
};

function withoutKeys(
  value: Record<string, unknown>,
  keys: ReadonlyArray<string>,
): Record<string, unknown> {
  const result: Record<string, unknown> = {};
  for (const key of Object.keys(value)) if (!keys.includes(key)) result[key] = value[key];
  return result;
}

export interface EncodeStoredThreadSnapshotOptions extends CacheWriteSliceOptions {
  /** Default THREAD_CACHE_MAX_PAYLOAD_BYTES. */
  readonly maxBytes?: number;
}

/**
 * Encodes the compact thread record. Messages, runs and turn items are encoded per row and reused
 * by identity, so a streaming delta re-encodes only the rows it replaced; the work is time-sliced,
 * waits while the user scrolls, and stops with CacheWriteSuperseded or ThreadCacheTooLarge.
 */
export const encodeStoredThreadSnapshot = Effect.fn("ThreadCache.encode")(function* (
  stored: Pick<
    typeof StoredOrchestrationThreadSnapshot.Type,
    "environmentId" | "threadId" | "snapshot"
  >,
  options: EncodeStoredThreadSnapshotOptions = {},
) {
  const maxBytes = options.maxBytes ?? THREAD_CACHE_MAX_PAYLOAD_BYTES;
  const slicer = makeCacheWriteSlicer(options);
  yield* slicer.start;
  const { snapshot } = stored;
  const compact = omitLocalVisibleTurnItems(snapshot.projection);
  const projection = compact ?? snapshot.projection;
  const encoded = yield* encodeSkeleton({
    ...stored,
    schemaVersion: COMPACT_THREAD_CACHE_SCHEMA_VERSION,
    snapshot: {
      ...snapshot,
      projection: { ...projection, messages: [], runs: [], turnItems: [], visibleTurnItems: [] },
      turnItemsOmitLocalVisible: compact !== null,
      turnItemCount: snapshot.projection.turnItems.length,
      visibleTurnItemCount: snapshot.projection.visibleTurnItems.length,
    },
  });
  const { snapshot: encodedSnapshot, ...outer } = encoded as unknown as Record<string, unknown> & {
    readonly snapshot: Record<string, unknown> & { readonly projection: Record<string, unknown> };
  };
  const { projection: encodedProjection, ...snapshotRest } = encodedSnapshot;
  const outerJson = JSON.stringify(outer);
  const snapshotJson = JSON.stringify(snapshotRest);
  const projectionJson = JSON.stringify(withoutKeys(encodedProjection, PROJECTION_ROW_FIELDS));
  const baseChars = outerJson.length + snapshotJson.length + projectionJson.length;
  // UTF-8 never takes fewer bytes than UTF-16 units, so the running length is a lower bound.
  let doneChars = baseChars;
  const tooLarge = (chars: number) =>
    chars > maxBytes ? Effect.fail(new ThreadCacheTooLarge({ bytes: chars })) : Effect.void;
  yield* tooLarge(doneChars);
  const members: Array<readonly [string, string]> = [];
  for (const field of PROJECTION_ROW_FIELDS) {
    const before = doneChars;
    const json = yield* rowEncoders[field](projection[field], slicer, (chars) =>
      tooLarge(before + chars),
    );
    doneChars += json.length;
    members.push([field, json]);
  }
  const payload = appendRawJsonMembers(outerJson, [
    ["snapshot", appendRawJsonMembers(snapshotJson, [
      ["projection", appendRawJsonMembers(projectionJson, members)],
    ])],
  ]);
  if (payload.length * 3 > maxBytes) {
    const bytes = utf8ByteLength(payload, maxBytes);
    if (bytes > maxBytes) return yield* new ThreadCacheTooLarge({ bytes });
  }
  return payload;
});

export const decodeStoredThreadSnapshot = Effect.fn("ThreadCache.decode")(function* (raw: string) {
  const stored = yield* decodeCompatible(raw);
  if (stored.schemaVersion !== COMPACT_THREAD_CACHE_SCHEMA_VERSION) return stored;
  const { turnItemsOmitLocalVisible, turnItemCount, visibleTurnItemCount, ...snapshot } =
    stored.snapshot;
  const { projection } = snapshot;
  const threadId = projection.thread.id;
  let previousPosition = -1;
  const visibleIds = new Set<string>();
  const validRows = projection.visibleTurnItems.every((row) => {
    const identity = JSON.stringify([row.sourceThreadId, row.sourceItemId]);
    const valid =
      row.sourceItemId === row.item.id &&
      (row.sourceThreadId === row.item.threadId ||
        (row.item.type === "fork" &&
          row.item.source.type === "run" &&
          row.sourceThreadId === row.item.source.threadId)) &&
      (row.visibility !== "local" || row.sourceThreadId === threadId) &&
      (row.visibility !== "inherited" || row.sourceThreadId !== threadId) &&
      row.position > previousPosition &&
      !visibleIds.has(identity);
    previousPosition = row.position;
    visibleIds.add(identity);
    return valid;
  });
  const restored = turnItemsOmitLocalVisible
    ? restoreLocalVisibleTurnItems(projection)
    : projection;
  const itemIds = new Set<string>();
  const validItems = restored.turnItems.every((item) => {
    const valid = item.threadId === threadId && !itemIds.has(item.id);
    itemIds.add(item.id);
    return valid;
  });
  if (
    stored.threadId !== threadId ||
    restored.turnItems.length !== turnItemCount ||
    projection.visibleTurnItems.length !== visibleTurnItemCount ||
    !validRows ||
    !validItems ||
    projection.visibleTurnItems.some(
      (row) => row.sourceThreadId === threadId && !itemIds.has(row.sourceItemId),
    )
  ) {
    return yield* new InvalidThreadCache();
  }
  return { ...stored, snapshot: { ...snapshot, projection: restored } };
});
