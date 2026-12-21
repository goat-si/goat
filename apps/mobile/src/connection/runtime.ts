import {
  Connection,
  EnvironmentRegistry,
  EnvironmentSupervisor,
  flushGoat2PendingPersistence,
  notifyGoat2ShellIncludeRemotePolicyChanged,
  retireGoat2ShellCursor,
  setDefaultGoat2ShellCursorPersistence,
  retireGoat2ThreadCursor,
  setDefaultGoat2ThreadCursorPersistence,
  setGoat2BotRosterListWaitMs,
  setHydrationSchedulingEnabled,
  type Goat2ShellCursorPersistence,
  type Goat2ThreadCursorPersistence,
} from "@goat2/client-runtime/connection";
import { ShellSnapshotLoader } from "@goat2/client-runtime/state/shell";
import { PullRequestDiffLoader } from "@goat2/client-runtime/state/pull-requests";
import {
  BoundedThreadSnapshotLoader,
  ThreadHistoryController,
} from "@goat2/client-runtime/state/threads";
import type { EnvironmentId } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { Atom } from "effect/reactivity";
import { AppState } from "react-native";

import type { FoundationHotModule } from "../lib/foundation-fast-refresh";
import { hotSwappableAtomRuntime } from "../lib/hot-swappable-atom-runtime";
import * as Runtime from "../lib/runtime";
import {
  closeLegacyHotShellSqliteHandle,
  defaultHotShellKvStore,
  readStoredHubEnvironmentIdSync,
  registerRustHotShellBootstrap,
  utf8ByteLength,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";
import {
  MAX_SHELL_COLD_INDEX_BYTES,
  createShellColdIndexMemo,
  deleteShellColdIndex,
  shellColdIndexHeaderKey,
  readShellColdIndex,
  writeShellColdIndex,
} from "../persistence/shell-cold-index";
import { appAtomRegistry } from "../state/atom-registry";
import * as BackgroundActivity from "./background-activity";
import { createResumeDeferredRunner } from "./app-state-wakeups";
import {
  createConversationCacheThreadPersistence,
  resolveConversationCacheNative,
  selectThreadPersistence,
  setLaunchConversationCache,
  type ThreadBaselineCodec,
} from "./conversation-cache";
import {
  clearActiveRustShellEnvironment,
  createLazyLaunchRustShellPersistence,
  retryPendingLegacyHotShellMigration,
} from "./rust-shell-persistence";
import {
  defaultCoalescedCursorKvStore,
  registerAppBackgroundFlushHook,
  flushGoat2CursorPersistenceAsync,
  flushGoat2CursorPersistenceSync,
} from "./cursor-persistence";
import {
  MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  isMobileHybridSocketCapEnabled,
  mobileSocketGovernor,
  resolveMobileMaxConcurrentConnections,
  setMobileGovernorCommandSink,
} from "./governor-instance";
import {
  MAX_PERSISTED_THREAD_BASELINES,
  MAX_PERSISTED_THREAD_BASELINE_TOTAL_BYTES,
  isBotThreadBaseline,
  parseThreadBaselineIndex,
  serializeThreadBaselineIndex,
  touchThreadBaselineIndex,
  type ThreadBaselineIndexEntry,
} from "./thread-baseline-retention";
import {
  MAX_ACTIVE_MOBILE_SOCKETS,
  type GovernedMachineRef,
  type MobileMachineInterestLevel,
  type MobileSocketGovernor,
} from "./mobile-socket-governor";
import {
  handleMobileSocketEviction,
  releaseEvictedPeer,
  installMobileShellIncludeRemotePolicy,
  runMobileOneHopDemand,
  syncMobileRegistryDemandEffect,
  type MobileDemandState,
  type MobileDemandSyncInput,
  type MobileSocketEvictionInfo,
} from "./one-hop-demand-loop";
import { MOBILE_ONE_HOP_DEMAND_ENABLED, isMobileOneHopDemandEnabled } from "./one-hop-demand";
import { entryHostFirstTargetStoreLayer } from "./one-hop-boot-order";
import { mobileOneHopDemand } from "./one-hop-demand-instance";
import * as ConnectionPlatform from "./platform";
import { forkLayerInScope, withBootConnectivityCoalescing } from "./runtime-boot";

export const MOBILE_PING_INTERVAL = "45 seconds" as const;
/**
 * One bot roster read's budget. A cold card catch-up through a Pen relay on cellular can take several
 * seconds; the runtime's three-second default failed the Bots tab's first reads while that catch-up
 * was still arriving. Five times the default, inside one connection setup attempt (15 to 45 s).
 */
export const MOBILE_BOT_ROSTER_WAIT_MS = 15_000;
export {
  MAX_ACTIVE_MOBILE_SOCKETS,
  MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  MOBILE_ONE_HOP_DEMAND_ENABLED,
  flushGoat2CursorPersistenceAsync,
  flushGoat2CursorPersistenceSync,
  handleMobileSocketEviction,
  isMobileHybridSocketCapEnabled,
  isMobileOneHopDemandEnabled,
  mobileSocketGovernor,
  resolveMobileMaxConcurrentConnections,
  syncMobileRegistryDemandEffect,
  type MobileDemandState,
  type MobileDemandSyncInput,
  type MobileSocketEvictionInfo,
};

const GOAT2_OPEN_MACHINE_METHOD = "goat2.openMachine";
const GOAT2_SET_MACHINE_INTEREST_METHOD = "goat2.setMachineInterest";
const SHELL_CURSOR_KEY_PREFIX = "goat2:shell-cursor:";
const SHELL_BASELINE_KEY_PREFIX = "goat2:shell-baseline:";
const THREAD_CURSOR_KEY_PREFIX = "goat2:thread-cursor:";
const THREAD_BASELINE_KEY_PREFIX = "goat2:thread-baseline:";
const THREAD_BASELINE_INDEX_KEY = "goat2:thread-baseline-index";

/** Cap of the compact shell index (header plus chunks); the legacy single-string baseline was capped at 512 KiB. */
export const MAX_SHELL_BASELINE_BYTES = MAX_SHELL_COLD_INDEX_BYTES;
export const LEGACY_MAX_SHELL_BASELINE_BYTES = 512 * 1024;
export const MAX_THREAD_BASELINE_BYTES = 256 * 1024;
export { MAX_PERSISTED_THREAD_BASELINES, MAX_PERSISTED_THREAD_BASELINE_TOTAL_BYTES };

const RETAINED_META_DATE_FIELDS = [
  "createdAt",
  "updatedAt",
  "archivedAt",
  "settledAt",
  "unsettledAt",
  "snoozedUntil",
  "snoozedAt",
  "lastSnoozeWakeAt",
  "pinnedAt",
  "autoSettleDisabledAt",
] as const;

declare const module: { readonly hot?: FoundationHotModule } | undefined;

// The phone tracks the machine a person is looking at: its cached shell decodes and resumes
// first, the other paired machines one at a time after it.
setHydrationSchedulingEnabled(true);

type PersistedCardCursor = NonNullable<Parameters<Goat2ShellCursorPersistence["saveCursor"]>[1]>;
type PersistedShellBaseline = NonNullable<
  Parameters<NonNullable<Goat2ShellCursorPersistence["saveBaseline"]>>[1]
>;
type PersistedThreadCursor = NonNullable<Parameters<Goat2ThreadCursorPersistence["saveCursor"]>[2]>;
type PersistedThreadBaseline = NonNullable<
  Parameters<NonNullable<Goat2ThreadCursorPersistence["saveBaseline"]>>[2]
>;

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function validatePersistedCardCursor(value: unknown): PersistedCardCursor | null {
  if (!isPlainObject(value)) return null;
  if (
    typeof value.epoch !== "string" ||
    typeof value.cardSeq !== "number" ||
    !Number.isFinite(value.cardSeq)
  ) {
    return null;
  }
  if (value.remotes !== undefined) {
    if (!Array.isArray(value.remotes)) return null;
    const remotes: NonNullable<PersistedCardCursor["remotes"]> = [];
    for (const item of value.remotes) {
      if (
        !isPlainObject(item) ||
        typeof item.nodeId !== "string" ||
        typeof item.epoch !== "string" ||
        typeof item.cardSeq !== "number" ||
        !Number.isFinite(item.cardSeq)
      ) {
        return null;
      }
      remotes.push({ nodeId: item.nodeId, epoch: item.epoch, cardSeq: item.cardSeq });
    }
    return { epoch: value.epoch, cardSeq: value.cardSeq, remotes };
  }
  return { epoch: value.epoch, cardSeq: value.cardSeq };
}

function parsePersistedCardCursor(raw: string | null): PersistedCardCursor | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    return validatePersistedCardCursor(JSON.parse(raw));
  } catch {
    return null;
  }
}

function validatePersistedThreadCursor(value: unknown): PersistedThreadCursor | null {
  if (!isPlainObject(value)) return null;
  if (
    typeof value.epoch !== "string" ||
    typeof value.seq !== "number" ||
    !Number.isFinite(value.seq)
  ) {
    return null;
  }
  return { epoch: value.epoch, seq: value.seq };
}

function parsePersistedThreadCursor(raw: string | null): PersistedThreadCursor | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    return validatePersistedThreadCursor(JSON.parse(raw));
  } catch {
    return null;
  }
}

function parsePersistedShellBaseline(raw: string | null): PersistedShellBaseline | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isPlainObject(parsed)) return null;
    const cursor = validatePersistedCardCursor(parsed.cursor);
    if (cursor === null) return null;
    if (!Array.isArray(parsed.cards)) return null;
    for (const card of parsed.cards) {
      if (
        !isPlainObject(card) ||
        typeof card.id !== "string" ||
        typeof card.cardSeq !== "number" ||
        !Number.isFinite(card.cardSeq) ||
        !isPlainObject(card.engine)
      ) {
        return null;
      }
    }
    if (parsed.inbox !== undefined) {
      if (!Array.isArray(parsed.inbox) || !parsed.inbox.every(isPlainObject)) {
        return null;
      }
    }
    return {
      cursor,
      cards: parsed.cards as unknown as PersistedShellBaseline["cards"],
      ...(parsed.inbox !== undefined
        ? { inbox: parsed.inbox as unknown as NonNullable<PersistedShellBaseline["inbox"]> }
        : {}),
    };
  } catch {
    return null;
  }
}

function serializeThreadBaseline(baseline: PersistedThreadBaseline): unknown {
  const { retainedMeta, ...restState } = baseline.state;
  if (retainedMeta === undefined) {
    return { cursor: baseline.cursor, state: restState };
  }
  const serializedMeta: Record<string, unknown> = { ...retainedMeta };
  for (const field of RETAINED_META_DATE_FIELDS) {
    const value = retainedMeta[field];
    serializedMeta[field] =
      value !== null && DateTime.isDateTime(value) ? DateTime.formatIso(value) : null;
  }
  return {
    cursor: baseline.cursor,
    state: {
      ...restState,
      retainedMeta: serializedMeta,
    },
  };
}

function parsePersistedThreadBaseline(
  raw: string | null,
  expectedThreadId: string,
): PersistedThreadBaseline | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isPlainObject(parsed)) return null;
    const cursor = validatePersistedThreadCursor(parsed.cursor);
    if (cursor === null) return null;
    const state = parsed.state;
    if (!isPlainObject(state)) return null;
    if (
      typeof state.threadId !== "string" ||
      state.threadId !== expectedThreadId ||
      typeof state.caughtUp !== "boolean" ||
      !Array.isArray(state.lines) ||
      (state.oldestSeq !== null &&
        (typeof state.oldestSeq !== "number" || !Number.isFinite(state.oldestSeq))) ||
      typeof state.hasOlder !== "boolean" ||
      (state.checkpointCard !== null && !isPlainObject(state.checkpointCard)) ||
      (state.checkpointFold !== null && !isPlainObject(state.checkpointFold)) ||
      !isPlainObject(state.streaming) ||
      !isPlainObject(state.streamKinds) ||
      !isPlainObject(state.running) ||
      !isPlainObject(state.toolOutput) ||
      (state.usage !== null && !isPlainObject(state.usage)) ||
      typeof state.resetCount !== "number" ||
      !Number.isFinite(state.resetCount)
    ) {
      return null;
    }
    const stateCursor =
      state.cursor === null ? null : validatePersistedThreadCursor(state.cursor);
    if (state.cursor !== null && stateCursor === null) return null;
    for (const line of state.lines) {
      if (
        !isPlainObject(line) ||
        typeof line.seq !== "number" ||
        !Number.isFinite(line.seq) ||
        typeof line.type !== "string"
      ) {
        return null;
      }
    }
    let revivedRetainedMeta: Record<string, unknown> | undefined = undefined;
    if (state.retainedMeta !== undefined) {
      if (!isPlainObject(state.retainedMeta)) return null;
      revivedRetainedMeta = { ...state.retainedMeta };
      for (const field of RETAINED_META_DATE_FIELDS) {
        const rawDate = state.retainedMeta[field];
        if (rawDate === null) {
          revivedRetainedMeta[field] = null;
        } else if (typeof rawDate === "string") {
          const parsedDate = DateTime.make(rawDate);
          if (Option.isNone(parsedDate)) return null;
          revivedRetainedMeta[field] = parsedDate.value;
        } else {
          return null;
        }
      }
    }
    return {
      cursor,
      state: {
        ...state,
        cursor: stateCursor,
        ...(revivedRetainedMeta !== undefined ? { retainedMeta: revivedRetainedMeta } : {}),
      } as unknown as PersistedThreadBaseline["state"],
    };
  } catch {
    return null;
  }
}

function readThreadBaselineLruIndex(kv: HotShellKvStore): Array<ThreadBaselineIndexEntry> {
  try {
    return parseThreadBaselineIndex(
      kv.getStringSync(THREAD_BASELINE_INDEX_KEY),
      MAX_THREAD_BASELINE_BYTES,
    );
  } catch {
    return [];
  }
}

function writeThreadBaselineLruIndex(
  kv: HotShellKvStore,
  index: ReadonlyArray<ThreadBaselineIndexEntry>,
): void {
  if (index.length === 0) {
    kv.deleteKeySync(THREAD_BASELINE_INDEX_KEY);
  } else {
    kv.setStringSync(THREAD_BASELINE_INDEX_KEY, serializeThreadBaselineIndex(index));
  }
}

export interface MobileGoat2ShellCursorPersistence extends Goat2ShellCursorPersistence {
  readonly loadCursor: (environmentId: string) => PersistedCardCursor | null;
  readonly saveCursor: (environmentId: string, cursor: PersistedCardCursor | null) => void;
  readonly loadBaseline: (environmentId: string) => PersistedShellBaseline | null;
  readonly saveBaseline: (environmentId: string, baseline: PersistedShellBaseline | null) => void;
}

export interface MobileGoat2ThreadCursorPersistence extends Goat2ThreadCursorPersistence {
  readonly loadCursor: (environmentId: string, threadId: string) => PersistedThreadCursor | null;
  readonly saveCursor: (
    environmentId: string,
    threadId: string,
    cursor: PersistedThreadCursor | null,
  ) => void;
  readonly loadBaseline: (
    environmentId: string,
    threadId: string,
  ) => PersistedThreadBaseline | null;
  readonly saveBaseline: (
    environmentId: string,
    threadId: string,
    baseline: PersistedThreadBaseline | null,
  ) => void;
}

// Conservative lower bound on JSON-serialized UTF-8 bytes so oversized long threads skip
// synchronous JSON.stringify + UTF-8 byte scans altogether (every UTF-16 code unit encodes to
// >= 1 UTF-8 byte and every LogLine object serializes to >= 30 bytes of JSON framing).
function threadBaselineExceedsLimit(baseline: PersistedThreadBaseline): boolean {
  let minBytes = 64;
  for (const line of baseline.state.lines) {
    minBytes += 30;
    if (line.type === "input.accepted" && typeof line.text === "string") {
      minBytes += line.text.length;
    } else if (line.type === "item.completed" && isPlainObject(line.item)) {
      const item = line.item as Record<string, unknown>;
      if (typeof item.text === "string") minBytes += item.text.length;
      if (typeof item.output === "string") minBytes += item.output.length;
      if (typeof item.diffStr === "string") minBytes += item.diffStr.length;
      if (typeof item.markdown === "string") minBytes += item.markdown.length;
      if (typeof item.input === "string") minBytes += item.input.length;
    }
    if (minBytes > MAX_THREAD_BASELINE_BYTES) return true;
  }
  for (const text of Object.values(baseline.state.streaming)) {
    minBytes += text.length;
    if (minBytes > MAX_THREAD_BASELINE_BYTES) return true;
  }
  for (const entry of Object.values(baseline.state.toolOutput)) {
    minBytes += entry.text.length;
    if (minBytes > MAX_THREAD_BASELINE_BYTES) return true;
  }
  return false;
}

export function createMobileGoat2CursorPersistence(kv: HotShellKvStore = defaultHotShellKvStore): {
  readonly shell: MobileGoat2ShellCursorPersistence;
  readonly thread: MobileGoat2ThreadCursorPersistence;
} {
  const removeThreadFromIndex = (threadKey: string): void => {
    const current = readThreadBaselineLruIndex(kv);
    const next = current.filter((item) => item.key !== threadKey);
    if (next.length !== current.length) {
      writeThreadBaselineLruIndex(kv, next);
    }
  };

  // Bot conversations stay; ordinary threads are an LRU; all of them fit one byte budget.
  const touchThreadInIndex = (threadKey: string, threadId: string, bytes?: number): void => {
    const current = readThreadBaselineLruIndex(kv);
    const known = current.find((item) => item.key === threadKey);
    // An open of a thread with no stored baseline records nothing.
    if (bytes === undefined && known === undefined) return;
    if (bytes === undefined && current[current.length - 1]?.key === threadKey) return;
    const { index: next, evicted } = touchThreadBaselineIndex(current, {
      key: threadKey,
      bytes: bytes ?? known!.bytes,
      bot: isBotThreadBaseline(threadId),
    });
    for (const evictedKey of evicted) {
      kv.deleteKeySync(`${THREAD_BASELINE_KEY_PREFIX}${evictedKey}`);
      kv.deleteKeySync(`${THREAD_CURSOR_KEY_PREFIX}${evictedKey}`);
    }
    writeThreadBaselineLruIndex(kv, next);
  };

  // Last written or read compact shell chunks per environment (checked against the stored header before reuse).
  const coldIndexMemo = createShellColdIndexMemo();
  const legacyCleared = new Set<string>();
  const overCapRetryCooldownMs = 5 * 60_000;
  const overCapByEnv = new Map<string, { readonly cardCount: number; readonly latchedAtMs: number }>();

  const shell: MobileGoat2ShellCursorPersistence = {
    loadCursor: (environmentId) =>
      parsePersistedCardCursor(kv.getStringSync(`${SHELL_CURSOR_KEY_PREFIX}${environmentId}`)),
    saveCursor: (environmentId, cursor) => {
      const key = `${SHELL_CURSOR_KEY_PREFIX}${environmentId}`;
      if (cursor === null || overCapByEnv.has(environmentId)) {
        kv.deleteKeySync(key);
      } else {
        kv.setStringSync(key, JSON.stringify(cursor));
      }
    },
    // Compact index first; a missing or invalid one falls back to the legacy single-string baseline (older app
    // versions, or one left behind), which the shell still checks against the stored cursor.
    loadBaseline: (environmentId) => {
      const compact = readShellColdIndex(kv, environmentId, coldIndexMemo);
      if (compact.status === "ok") {
        const cursor = validatePersistedCardCursor(compact.baseline.cursor);
        if (cursor !== null) {
          return {
            cursor,
            cards: compact.baseline.cards as unknown as PersistedShellBaseline["cards"],
            ...(compact.baseline.inbox !== undefined
              ? {
                  inbox: compact.baseline.inbox as unknown as NonNullable<
                    PersistedShellBaseline["inbox"]
                  >,
                }
              : {}),
          };
        }
      }
      return parsePersistedShellBaseline(
        kv.getStringSync(`${SHELL_BASELINE_KEY_PREFIX}${environmentId}`),
      );
    },
    saveBaseline: (environmentId, baseline) => {
      const legacyKey = `${SHELL_BASELINE_KEY_PREFIX}${environmentId}`;
      const cursorKey = `${SHELL_CURSOR_KEY_PREFIX}${environmentId}`;
      if (baseline === null) {
        overCapByEnv.delete(environmentId);
        deleteShellColdIndex(kv, environmentId, coldIndexMemo);
        kv.deleteKeySync(legacyKey);
        legacyCleared.add(environmentId);
        return;
      }
      const cards = Array.isArray(baseline.cards)
        ? baseline.cards
        : [...(baseline.cards as ReadonlyMap<string, unknown>).values()];
      const latchedOverCap = overCapByEnv.get(environmentId);
      const nowMs = Date.now();
      if (
        latchedOverCap !== undefined &&
        cards.length >= latchedOverCap.cardCount &&
        nowMs - latchedOverCap.latchedAtMs < overCapRetryCooldownMs
      ) {
        return;
      }
      // Once compact, keep using the index even if the fleet shrinks; loadBaseline reads it at any size.
      // Multi-machine fleets (> 100 cards) go straight to the index without serializing a disposable legacy string.
      if (!coldIndexMemo.entries.has(environmentId) && cards.length <= 100) {
        const encoded = JSON.stringify({
          cursor: baseline.cursor,
          cards,
          ...(baseline.inbox !== undefined ? { inbox: [...baseline.inbox] } : {}),
        });
        const fitsLegacy =
          encoded.length * 3 <= LEGACY_MAX_SHELL_BASELINE_BYTES ||
          (encoded.length <= LEGACY_MAX_SHELL_BASELINE_BYTES &&
            utf8ByteLength(encoded) <= LEGACY_MAX_SHELL_BASELINE_BYTES);
        if (fitsLegacy) {
          overCapByEnv.delete(environmentId);
          kv.setStringSync(legacyKey, encoded);
          legacyCleared.delete(environmentId);
          if (kv.getStringSync(shellColdIndexHeaderKey(environmentId)) !== null) {
            deleteShellColdIndex(kv, environmentId, coldIndexMemo);
          }
          return;
        }
      }
      const written = writeShellColdIndex(
        kv,
        environmentId,
        {
          cursor: baseline.cursor,
          cards,
          ...(baseline.inbox !== undefined ? { inbox: baseline.inbox } : {}),
        },
        coldIndexMemo,
      );
      if (written.status === "over-cap") {
        // Baseline and cursor go together, so a cold start subscribes without a cursor instead of losing cards.
        // Latch the card count with a retry cooldown so subsequent ticks do not re-encode and discard megabytes in a loop.
        overCapByEnv.set(environmentId, { cardCount: cards.length, latchedAtMs: nowMs });
        deleteShellColdIndex(kv, environmentId, coldIndexMemo);
        kv.deleteKeySync(legacyKey);
        kv.deleteKeySync(cursorKey);
        legacyCleared.add(environmentId);
        return;
      }
      overCapByEnv.delete(environmentId);
      // The compact index supersedes the legacy string: remove it once per switch.
      if (!legacyCleared.has(environmentId)) {
        kv.deleteKeySync(legacyKey);
        legacyCleared.add(environmentId);
      }
    },
  };

  const oversizedThreadsCleared = new Set<string>();

  const thread: MobileGoat2ThreadCursorPersistence = {
    loadCursor: (environmentId, threadId) =>
      parsePersistedThreadCursor(
        kv.getStringSync(`${THREAD_CURSOR_KEY_PREFIX}${environmentId}:${threadId}`),
      ),
    saveCursor: (environmentId, threadId, cursor) => {
      const key = `${THREAD_CURSOR_KEY_PREFIX}${environmentId}:${threadId}`;
      if (cursor === null) {
        kv.deleteKeySync(key);
      } else {
        kv.setStringSync(key, JSON.stringify(cursor));
      }
    },
    loadBaseline: (environmentId, threadId) => {
      const threadKey = `${environmentId}:${threadId}`;
      const baseline = parsePersistedThreadBaseline(
        kv.getStringSync(`${THREAD_BASELINE_KEY_PREFIX}${threadKey}`),
        threadId,
      );
      // Opening a thread counts as use for the LRU.
      if (baseline !== null) touchThreadInIndex(threadKey, threadId);
      return baseline;
    },
    saveBaseline: (environmentId, threadId, baseline) => {
      const threadKey = `${environmentId}:${threadId}`;
      const baselineKey = `${THREAD_BASELINE_KEY_PREFIX}${threadKey}`;
      const cursorKey = `${THREAD_CURSOR_KEY_PREFIX}${threadKey}`;
      if (baseline === null) {
        oversizedThreadsCleared.delete(threadKey);
        kv.deleteKeySync(baselineKey);
        removeThreadFromIndex(threadKey);
        return;
      }
      if (threadBaselineExceedsLimit(baseline)) {
        kv.deleteKeySync(cursorKey);
        if (!oversizedThreadsCleared.has(threadKey)) {
          kv.deleteKeySync(baselineKey);
          removeThreadFromIndex(threadKey);
          oversizedThreadsCleared.add(threadKey);
        }
        return;
      }
      const encoded = JSON.stringify(serializeThreadBaseline(baseline));
      // Exact bytes for the total budget; past the per-thread cap the length is enough.
      const bytes =
        encoded.length > MAX_THREAD_BASELINE_BYTES ? encoded.length : utf8ByteLength(encoded);
      if (bytes > MAX_THREAD_BASELINE_BYTES) {
        kv.deleteKeySync(cursorKey);
        if (!oversizedThreadsCleared.has(threadKey)) {
          kv.deleteKeySync(baselineKey);
          removeThreadFromIndex(threadKey);
          oversizedThreadsCleared.add(threadKey);
        }
        return;
      }
      oversizedThreadsCleared.delete(threadKey);
      kv.setStringSync(baselineKey, encoded);
      touchThreadInIndex(threadKey, threadId, bytes);
    },
  };

  return { shell, thread };
}

export const {
  shell: mobileGoat2ShellCursorPersistence,
  thread: mobileGoat2ThreadCursorPersistence,
} = createMobileGoat2CursorPersistence(defaultCoalescedCursorKvStore);

/** The cursor and its baseline form a unit. A colon in a machine or thread id is not a delimiter. */
export function clearMobileResumeData(environmentId: string) {
  retireGoat2ThreadCursor(environmentId);
  retireGoat2ShellCursor(environmentId);
  mobileGoat2ShellCursorPersistence.saveCursor(environmentId, null);
  mobileGoat2ShellCursorPersistence.saveBaseline(environmentId, null);
  const kv = defaultCoalescedCursorKvStore;
  const prefix = environmentId + ":";
  const previous = readThreadBaselineLruIndex(kv);
  const kept = previous.filter(({ key }) => {
    if (!key.startsWith(prefix)) return true;
    const threadId = key.slice(prefix.length);
    // Disambiguate legacy concatenated keys with the thread id stored in the value itself.
    const baselineKey = THREAD_BASELINE_KEY_PREFIX + key;
    if ((threadId.includes(":") || environmentId.includes(":")) && !parsePersistedThreadBaseline(kv.getStringSync(baselineKey), threadId))
      return true;
    kv.deleteKeySync(baselineKey);
    kv.deleteKeySync(THREAD_CURSOR_KEY_PREFIX + key);
    return false;
  });
  if (kept.length !== previous.length) writeThreadBaselineLruIndex(kv, kept);
  flushGoat2CursorPersistenceSync();
  void clearActiveRustShellEnvironment(environmentId).catch(() => undefined);
}

registerAppBackgroundFlushHook(flushGoat2PendingPersistence);

const lazyLaunchRustShellPersistence = createLazyLaunchRustShellPersistence({
  fallback: mobileGoat2ShellCursorPersistence,
  kv: defaultCoalescedCursorKvStore,
  validateCursor: validatePersistedCardCursor,
  appState: () => AppState.currentState ?? "unknown",
  onSelected: (store) => {
    const resumeFlush = createResumeDeferredRunner(() => {
      void retryPendingLegacyHotShellMigration().catch(() => undefined);
      void store.cardSync.flushPending().catch(() => undefined);
      void store.kvAdapter.flushPending().catch(() => undefined);
    });
    AppState.addEventListener("change", resumeFlush.onAppStateChange);
    registerAppBackgroundFlushHook(() => {
      closeLegacyHotShellSqliteHandle();
      void store.cardSync.flushPending().catch(() => undefined);
      void store.kvAdapter.flushPending().catch(() => undefined);
    });
  },
  onError: (op, cause) => console.warn(`Rust shell store: ${op} failed`, cause),
});
setDefaultGoat2ShellCursorPersistence(lazyLaunchRustShellPersistence);
registerRustHotShellBootstrap(lazyLaunchRustShellPersistence.ensureRustHotShellReady);
setGoat2BotRosterListWaitMs(MOBILE_BOT_ROSTER_WAIT_MS);
/** The KV path's encoding and per-thread cap, shared with the conversation cache. */
const mobileThreadBaselineCodec: ThreadBaselineCodec<PersistedThreadBaseline> = {
  encode: (baseline) => {
    if (threadBaselineExceedsLimit(baseline)) return null;
    const text = JSON.stringify(serializeThreadBaseline(baseline));
    const bytes = text.length > MAX_THREAD_BASELINE_BYTES ? text.length : utf8ByteLength(text);
    return bytes > MAX_THREAD_BASELINE_BYTES ? null : { text, bytes };
  },
  decode: (text, threadId) => parsePersistedThreadBaseline(text, threadId),
};

let launchThreadPersistence:
  | Goat2ThreadCursorPersistence
  | Promise<Goat2ThreadCursorPersistence>
  | null = null;

/** Share the first native lookup across concurrent callers, then use the resolved persistence directly. */
function threadPersistenceForLaunch(): Goat2ThreadCursorPersistence | Promise<Goat2ThreadCursorPersistence> {
  if (launchThreadPersistence !== null) return launchThreadPersistence;
  const selected = selectThreadPersistence<Goat2ThreadCursorPersistence>({
    resolveNative: resolveConversationCacheNative,
    kv: mobileGoat2ThreadCursorPersistence,
    onError: (cause) => console.warn("Conversation cache: the native module could not be loaded", cause),
    create: (native) => {
      const cache = createConversationCacheThreadPersistence<PersistedThreadBaseline>({
        native,
        codec: mobileThreadBaselineCodec,
        kv: defaultCoalescedCursorKvStore,
        // Unknown (before React Native reports a state) counts as not active: such a write is essential.
        appState: () => AppState.currentState ?? "unknown",
        isBot: isBotThreadBaseline,
        unknownBytes: MAX_THREAD_BASELINE_BYTES,
        onError: (operation, cause) => console.warn(`Conversation cache: ${operation} failed`, cause),
      });
      // Baselines a lifecycle refusal held back: written shortly after the return to active (deferred and coalesced,
      // so the resume's first frames, cached reads and dials go first) and on the background flush.
      const resumeFlush = createResumeDeferredRunner(() => {
        void cache.flushPending();
      });
      AppState.addEventListener("change", resumeFlush.onAppStateChange);
      registerAppBackgroundFlushHook(() => {
        void cache.flushPending();
      });
      setLaunchConversationCache(cache);
      return cache;
    },
  });
  launchThreadPersistence = selected;
  void selected.then((persistence) => {
    launchThreadPersistence = persistence;
  });
  return selected;
}

function withThreadPersistence<R>(
  use: (persistence: Goat2ThreadCursorPersistence) => R | Promise<R>,
): R | Promise<R> {
  const persistence = threadPersistenceForLaunch();
  return persistence instanceof Promise ? persistence.then(use) : use(persistence);
}

setDefaultGoat2ThreadCursorPersistence({
  loadCursor: (environmentId, threadId) =>
    withThreadPersistence((persistence) => persistence.loadCursor(environmentId, threadId)),
  saveCursor: (environmentId, threadId, cursor) =>
    withThreadPersistence((persistence) => persistence.saveCursor(environmentId, threadId, cursor)),
  loadBaseline: (environmentId, threadId) =>
    withThreadPersistence((persistence) => persistence.loadBaseline?.(environmentId, threadId)),
  saveBaseline: (environmentId, threadId, baseline) =>
    withThreadPersistence((persistence) => persistence.saveBaseline?.(environmentId, threadId, baseline)),
});

function dispatchGoat2MachineCommand(
  environmentId: EnvironmentId,
  method: string,
  payload: unknown,
): Effect.Effect<void, never, EnvironmentRegistry.EnvironmentRegistry> {
  return Effect.gen(function* () {
    const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
    yield* registry
      .run(
        environmentId,
        Effect.gen(function* () {
          const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
          const sessionOption = yield* SubscriptionRef.get(supervisor.session);
          if (Option.isNone(sessionOption)) return;
          const client = sessionOption.value.client as unknown as Record<
            string,
            ((input: unknown) => Effect.Effect<unknown, unknown>) | undefined
          >;
          const fn = client[method];
          if (typeof fn !== "function") return;
          yield* fn(payload).pipe(Effect.ignoreCause);
        }),
      )
      .pipe(Effect.ignoreCause);
  });
}

const demandState: MobileDemandState = {
  homeEnvironmentId: readStoredHubEnvironmentIdSync(),
  focusedEnvironmentId: null,
  focusedNodeId: null,
};
installMobileShellIncludeRemotePolicy(demandState);

const layerProvidedConnectionPlatform = ConnectionPlatform.layer.pipe(Layer.provide(Runtime.layer));

const layerSnapshotLoader = Layer.mergeAll(
  PullRequestDiffLoader.layer,
  BoundedThreadSnapshotLoader.layer,
  ShellSnapshotLoader.layer,
  ThreadHistoryController.layer,
);

type ConnectionLayerSource =
  | typeof Connection.layer
  | typeof layerSnapshotLoader
  | typeof Runtime.layer
  | typeof ConnectionPlatform.layer
  | typeof BackgroundActivity.layerObserver
  | typeof BackgroundActivity.layerReporter;

const layerProvidedClientConnection = layerSnapshotLoader.pipe(
  Layer.provideMerge(
    withBootConnectivityCoalescing(
      Connection.layerWithOptions({
        drainIo: Effect.callback<void>((resume) => {
          let timer: ReturnType<typeof setTimeout> | undefined;
          const immediate = setImmediate(() => {
            timer = setTimeout(() => resume(Effect.void), 0);
          });
          return Effect.sync(() => {
            clearImmediate(immediate);
            if (timer !== undefined) clearTimeout(timer);
          });
        }),
        usageLimitSources: true,
        usageLimitsCommand: true,
        providerCatalogsOnDemand: true,
        providerCatalogDigests: true,
        // Keep cellular RRC radio idle: 1 keepalive @ 45s on Socket #1 (<= 2 frames/min).
        pingInterval: MOBILE_PING_INTERVAL,
        // Use Full Jitter reconnect backoff (300ms..30s, reset after >=30s healthy uptime or network change).
        useFullJitterReconnectBackoff: true,
        // Demand-gated registry (1-hop, D6): boot dials only the entry host; peers join on demand
        // (<= 1 entry + 1 peer). EXPO_PUBLIC_GOAT_MOBILE_ONE_HOP=0 restores dial-everything boot.
        maxConcurrentConnections: resolveMobileMaxConcurrentConnections(),
      }).pipe(Layer.provide(entryHostFirstTargetStoreLayer())),
    ),
  ),
  Layer.provideMerge(
    Layer.mergeAll(
      Runtime.layer,
      layerProvidedConnectionPlatform,
      BackgroundActivity.layerObserver,
    ),
  ),
);

// Lives as long as the connection runtime: applies the 1-hop policy to registry demand.
const layerOneHopDemand = Layer.effectDiscard(
  runMobileOneHopDemand(mobileOneHopDemand, {
    governor: mobileSocketGovernor,
    state: demandState,
    subscribeBackground: (listener) => {
      const subscription = AppState.addEventListener("change", (nextState) => {
        if (nextState === "background" || nextState === "active") listener(nextState);
      });
      return () => subscription.remove();
    },
    subscribeForeground: (listener) => {
      const subscription = AppState.addEventListener("change", (nextState) => {
        if (nextState === "active") listener();
      });
      return () => subscription.remove();
    },
    // The governor's background close needs the same marks; it ignores them unless it holds an overdue close.
    subscribeBackgroundQuiesce: (listener) =>
      ConnectionPlatform.subscribePenBackgroundQuiesce(() => {
        listener();
        mobileSocketGovernor.onBackgroundQuiesce();
      }),
  }).pipe(Effect.forkScoped),
);

const layerConnection = Layer.mergeAll(
  forkLayerInScope(
    BackgroundActivity.layerReporter,
    "Mobile background activity reporter failed during startup.",
  ),
  layerOneHopDemand,
).pipe(
  Layer.provideMerge(layerProvidedClientConnection),
);

export const connectionAtomRuntime: Atom.AtomRuntime<
  Layer.Success<ConnectionLayerSource>,
  Layer.Error<ConnectionLayerSource>
> = hotSwappableAtomRuntime({
  id: "goat.mobile.connection-runtime",
  hotModule: typeof module === "undefined" ? undefined : module.hot,
  registry: appAtomRegistry,
  layer: layerConnection,
});

const dispatchMachineCommandFn = connectionAtomRuntime.fn<{
  readonly environmentId: EnvironmentId;
  readonly method: string;
  readonly payload: unknown;
}>()(
  (args) => dispatchGoat2MachineCommand(args.environmentId, args.method, args.payload),
  { concurrent: true },
);

function dispatchOnHomeSocket(method: string, payload: unknown): void {
  const targetEnvId = demandState.homeEnvironmentId;
  if (targetEnvId === null) return;
  appAtomRegistry.set(dispatchMachineCommandFn, {
    environmentId: targetEnvId,
    method,
    payload,
  });
}

setMobileGovernorCommandSink({
  onOpenMachine: (machine) => {
    dispatchOnHomeSocket(GOAT2_OPEN_MACHINE_METHOD, { machine });
  },
  onMachineInterest: (machine, level) => {
    dispatchOnHomeSocket(GOAT2_SET_MACHINE_INTEREST_METHOD, { machine, level });
  },
  onSocketEvicted: (info) => {
    releaseEvictedPeer(info, demandState, mobileOneHopDemand);
  },
});

/**
 * The shell's resolved Home (stored hub, else its first enabled machine). The 1-hop loop picks
 * the entry host from it, the last active entry and failover, and moves the governor's home.
 */
export function setMobileHomeEnvironment(
  environmentId: EnvironmentId | null,
  _nodeId?: string | null,
): void {
  const prevHome = demandState.homeEnvironmentId;
  if (prevHome === null && environmentId !== null) demandState.homeEnvironmentId = environmentId;
  mobileOneHopDemand.setHome(environmentId);
  if (prevHome !== demandState.homeEnvironmentId) notifyGoat2ShellIncludeRemotePolicyChanged();
}

/** An explicit pick of a machine (thread opened, machine chosen): dial it on demand now. */
export function focusMobileMachine(
  machine: GovernedMachineRef | null,
  environmentId?: EnvironmentId | null,
): void {
  mobileSocketGovernor.focusMachine(machine);
  mobileOneHopDemand.requestPeer(
    machine === null
      ? null
      : environmentId !== undefined && environmentId !== null
        ? { environmentId, nodeId: null }
        : { environmentId: null, nodeId: machine.nodeId },
  );
}

export function setVisibleMobileMachines(machines: ReadonlyArray<GovernedMachineRef>): void {
  mobileSocketGovernor.setVisibleMachines(machines);
}

export function sendMobileMachineInterest(
  environmentId: EnvironmentId,
  machine: GovernedMachineRef,
  level: MobileMachineInterestLevel,
): Effect.Effect<void, never, EnvironmentRegistry.EnvironmentRegistry> {
  return dispatchGoat2MachineCommand(environmentId, GOAT2_SET_MACHINE_INTEREST_METHOD, {
    machine,
    level,
  });
}

export function sendMobileOpenMachine(
  environmentId: EnvironmentId,
  machine: GovernedMachineRef,
): Effect.Effect<void, never, EnvironmentRegistry.EnvironmentRegistry> {
  return dispatchGoat2MachineCommand(environmentId, GOAT2_OPEN_MACHINE_METHOD, { machine });
}
