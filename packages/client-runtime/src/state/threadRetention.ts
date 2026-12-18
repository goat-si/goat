import type { OrchestrationV2ThreadProjection, OrchestrationV2TurnItem } from "@goat2/contracts";
import * as Option from "effect/Option";
import { Atom } from "effect/reactivity";
import type { ThreadResumeCache, ThreadResumeSnapshot } from "./threadResumeCache.ts";

export const THREAD_SNAPSHOT_IDLE_TTL_MS = 5 * 60_000;
export const THREAD_SNAPSHOT_IDLE_LIMIT = 10;
export const THREAD_SNAPSHOT_DESKTOP_MAX_BYTES = 48 * 1024 * 1024;
export const THREAD_SNAPSHOT_MOBILE_MAX_BYTES = 16 * 1024 * 1024;

export interface ThreadRetentionOptions {
  readonly maxBytes?: number;
}

export interface ThreadRetentionStats {
  readonly count: number;
  readonly bytes: number;
  readonly limit: number;
  readonly maxBytes: number;
}

export interface ThreadIdleReclaimResult {
  readonly evictedCount: number;
  readonly reclaimedBytes: number;
}

export interface ThreadResumeRetentionOptions {
  readonly limit?: number;
  readonly maxBytes?: number;
  readonly idleTtlMs?: number;
}

interface InactiveEntry {
  readonly evict: () => void;
  readonly bytes: number;
}

function defaultThreadSnapshotMaxBytes(): number {
  const nav =
    typeof navigator !== "undefined"
      ? (navigator as { readonly product?: unknown })
      : undefined;
  return nav?.product === "ReactNative"
    ? THREAD_SNAPSHOT_MOBILE_MAX_BYTES
    : THREAD_SNAPSHOT_DESKTOP_MAX_BYTES;
}

function utf16Bytes(value: unknown): number {
  return typeof value === "string" ? value.length * 2 : 0;
}

function estimateUnknownBytes(value: unknown, depth = 0): number {
  if (value === null || value === undefined) return 8;
  switch (typeof value) {
    case "string":
      return value.length * 2 + 24;
    case "number":
    case "boolean":
      return 8;
    case "object": {
      if (depth >= 4) return 64;
      if (Array.isArray(value)) {
        let bytes = 32;
        const cap = Math.min(value.length, 64);
        for (let i = 0; i < cap; i += 1) {
          bytes += estimateUnknownBytes(value[i], depth + 1);
        }
        if (value.length > cap) bytes += (value.length - cap) * 64;
        return bytes;
      }
      let bytes = 64;
      let count = 0;
      const record = value as Record<string, unknown>;
      for (const k in record) {
        if (!Object.prototype.hasOwnProperty.call(record, k)) continue;
        count += 1;
        if (count > 64) {
          bytes += 64;
          break;
        }
        bytes += k.length * 2 + estimateUnknownBytes(record[k], depth + 1);
      }
      return bytes;
    }
    default:
      return 8;
  }
}

function estimateTurnItemBytes(item: OrchestrationV2TurnItem): number {
  let bytes = 256 + utf16Bytes(item.title);
  switch (item.type) {
    case "assistant_message":
    case "user_message":
      bytes += utf16Bytes(item.text);
      if (Array.isArray(item.attachments)) {
        bytes += item.attachments.length * 256;
      }
      break;
    case "reasoning":
      bytes += utf16Bytes(item.text);
      break;
    case "proposed_plan":
      bytes += utf16Bytes(item.markdown);
      break;
    case "command_execution":
      bytes += utf16Bytes(item.input) + utf16Bytes(item.output);
      break;
    case "file_change":
      bytes +=
        utf16Bytes(item.fileName) +
        utf16Bytes(item.diffStr) +
        utf16Bytes(item.oldStr) +
        utf16Bytes(item.newStr) +
        utf16Bytes(item.patch);
      if (Array.isArray(item.changes)) {
        for (const change of item.changes) {
          bytes += 96 + utf16Bytes(change.path) + utf16Bytes(change.oldPath);
        }
      }
      break;
    case "dynamic_tool":
      bytes += utf16Bytes(item.toolSummary);
      if (item.input !== undefined) bytes += estimateUnknownBytes(item.input, 1);
      if (item.output !== undefined) bytes += estimateUnknownBytes(item.output, 1);
      break;
    case "error":
      bytes += utf16Bytes(item.failure.message) + utf16Bytes(item.failure.log);
      break;
    case "system_notice":
    case "run_interrupt_result":
    case "run_interrupt_request":
      bytes += utf16Bytes(item.message);
      break;
    case "subagent":
      bytes += utf16Bytes(item.prompt) + utf16Bytes(item.progress) + utf16Bytes(item.result);
      break;
    case "checkpoint":
      bytes += item.files.length * 128;
      break;
    case "compaction":
    case "handoff":
      bytes += utf16Bytes(item.summary);
      break;
    case "web_search":
    case "file_search":
      if (Array.isArray(item.results)) bytes += item.results.length * 256;
      break;
    case "todo_list":
      bytes += item.steps.length * 160;
      break;
    case "user_input_request":
      bytes += item.questions.length * 256;
      break;
    case "approval_request":
      bytes += utf16Bytes(item.prompt) + utf16Bytes(item.reason);
      break;
    default:
      break;
  }
  return bytes;
}

/** Structural heap estimator (UTF-16 string bytes + record overhead) avoiding JSON serialization for a retained thread snapshot. */
export function estimateThreadSnapshotBytes(snapshot: ThreadResumeSnapshot | undefined): number {
  if (snapshot === undefined) return 0;
  const projection: OrchestrationV2ThreadProjection | null = Option.getOrNull(snapshot.state.data);
  if (projection === null) return 256;

  let bytes = 1024;
  for (const msg of projection.messages) {
    bytes += 256 + utf16Bytes(msg.text) + (Array.isArray(msg.attachments) ? msg.attachments.length * 256 : 0);
  }
  const seenItems = new Set<OrchestrationV2TurnItem>();
  for (const item of projection.turnItems) {
    seenItems.add(item);
    bytes += estimateTurnItemBytes(item);
  }
  for (const row of projection.visibleTurnItems) {
    bytes += 64;
    if (!seenItems.has(row.item)) {
      seenItems.add(row.item);
      bytes += estimateTurnItemBytes(row.item);
    }
  }
  for (const sub of projection.subagents) {
    bytes += 256 + utf16Bytes(sub.prompt) + utf16Bytes(sub.progress) + utf16Bytes(sub.result);
  }
  for (const cp of projection.checkpoints) {
    bytes += 128 + cp.files.length * 128;
  }
  bytes +=
    (projection.runs.length +
      projection.attempts.length +
      projection.nodes.length +
      projection.providerSessions.length +
      projection.providerThreads.length +
      projection.providerTurns.length +
      projection.runtimeRequests.length +
      projection.plans.length) *
    256;
  return bytes;
}

export function createThreadRetention<K>(limit: number, options?: ThreadRetentionOptions) {
  const maxBytes =
    options?.maxBytes !== undefined && Number.isFinite(options.maxBytes)
      ? Math.max(0, options.maxBytes)
      : Number.POSITIVE_INFINITY;
  const inactive = new Map<K, InactiveEntry>();
  const activeTokens = new Map<K, number>();
  let nextToken = 0;
  let totalBytes = 0;

  const removeInactive = (key: K): InactiveEntry | undefined => {
    const existing = inactive.get(key);
    if (existing !== undefined) {
      inactive.delete(key);
      totalBytes = Math.max(0, totalBytes - existing.bytes);
    }
    return existing;
  };

  const evictOldest = (): InactiveEntry | undefined => {
    const oldest = inactive.entries().next();
    if (oldest.done) return undefined;
    const [oldestKey, entry] = oldest.value;
    inactive.delete(oldestKey);
    totalBytes = Math.max(0, totalBytes - entry.bytes);
    entry.evict();
    return entry;
  };

  return {
    activate(key: K, evict: () => void, measureBytes?: () => number) {
      const token = (nextToken += 1);
      activeTokens.set(key, token);
      removeInactive(key);
      return () => {
        if (activeTokens.get(key) !== token) return;
        activeTokens.delete(key);
        removeInactive(key);
        const rawBytes = measureBytes !== undefined ? measureBytes() : 0;
        const bytes = Number.isFinite(rawBytes) && rawBytes > 0 ? Math.ceil(rawBytes) : 0;
        if (limit <= 0 || bytes > maxBytes) {
          evict();
          return;
        }
        inactive.set(key, { evict, bytes });
        totalBytes += bytes;
        while (inactive.size > limit || totalBytes > maxBytes) {
          if (evictOldest() === undefined) break;
        }
      };
    },
    forget(key: K) {
      activeTokens.delete(key);
      removeInactive(key);
    },
    idleReclaim(targetBytes = 0): ThreadIdleReclaimResult {
      const normalizedTarget = Number.isFinite(targetBytes) ? Math.max(0, targetBytes) : 0;
      let evictedCount = 0;
      let reclaimedBytes = 0;
      while (inactive.size > 0 && (normalizedTarget === 0 || totalBytes > normalizedTarget)) {
        const entry = evictOldest();
        if (entry === undefined) break;
        evictedCount += 1;
        reclaimedBytes += entry.bytes;
      }
      return { evictedCount, reclaimedBytes };
    },
    stats(): ThreadRetentionStats {
      return {
        count: inactive.size,
        bytes: totalBytes,
        limit,
        maxBytes,
      };
    },
  };
}

function createRegistryThreadRetention<K>(limit: number, options?: ThreadRetentionOptions) {
  const registries = new WeakMap<object, ReturnType<typeof createThreadRetention<K>>>();
  return (registry: object) => {
    let retention = registries.get(registry);
    if (!retention) {
      retention = createThreadRetention<K>(limit, options);
      registries.set(registry, retention);
    }
    return retention;
  };
}

export function createThreadResumeRetention(options?: ThreadResumeRetentionOptions) {
  const limit = options?.limit ?? THREAD_SNAPSHOT_IDLE_LIMIT;
  const maxBytes = options?.maxBytes ?? defaultThreadSnapshotMaxBytes();
  const idleTtlMs = options?.idleTtlMs ?? THREAD_SNAPSHOT_IDLE_TTL_MS;
  const retentionFor = createRegistryThreadRetention<ThreadResumeCache>(limit, { maxBytes });
  const family = Atom.family((key: string) =>
    Atom.make((get): ThreadResumeCache => {
      const resume: ThreadResumeCache = { snapshot: undefined, owner: undefined };
      get.addFinalizer(() => retentionFor(get.registry).forget(resume));
      return resume;
    }).pipe(
      Atom.setIdleTTL(idleTtlMs),
      Atom.withLabel(`environment-thread-resume:${key}`),
    ),
  );
  return {
    family,
    activate: (registry: object, resume: ThreadResumeCache) =>
      retentionFor(registry).activate(
        resume,
        () => {
          resume.snapshot = undefined;
        },
        () => estimateThreadSnapshotBytes(resume.snapshot),
      ),
    idleReclaim: (registry: object, targetBytes = 0): ThreadIdleReclaimResult =>
      retentionFor(registry).idleReclaim(targetBytes),
    stats: (registry: object): ThreadRetentionStats => retentionFor(registry).stats(),
  };
}
