import { sanitizeBotAvatarPath } from "@goat2/bot-face/shapes";
import {
  BotId,
  BotProfile,
  ChannelOpenAsk,
  EnvironmentId,
  IsoDateTime,
  NonNegativeInt,
  type ChannelListBotsResult,
  type ChannelListOpenAsksResult,
} from "@goat2/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

export const KEPT_KINDS = ["bots", "asks"] as const;
export type KeptKind = (typeof KEPT_KINDS)[number];
/**
 * `home` is a pooled Home's last verified roster, kept under the Home computer the phone selected.
 * It is display data only and never a per-computer read, so it stays out of KEPT_KINDS.
 */
export type StoredKind = KeptKind | "home";
export const KEPT_SUMMARY_TTL = 7 * 24 * 60 * 60 * 1000;

const RosterRow = Schema.Struct({
  botId: BotId,
  role: BotProfile.fields.role,
  name: BotProfile.fields.name,
  avatar: BotProfile.fields.avatar,
  avatarImageUrl: Schema.optionalKey(Schema.NullOr(Schema.String.check(
    Schema.makeFilter((path) => sanitizeBotAvatarPath(path) === path),
  ))),
  avatarCrop: BotProfile.fields.avatarCrop,
  color: BotProfile.fields.color,
});
const AskRow = Schema.Struct({
  botId: BotId,
  kind: ChannelOpenAsk.fields.kind,
  taskId: ChannelOpenAsk.fields.taskId,
  askedAt: IsoDateTime,
});
const Bots = Schema.Array(RosterRow);
const Asks = Schema.Struct({
  asks: Schema.Array(AskRow),
  total: NonNegativeInt,
  truncated: Schema.Boolean,
});
// Both pairing proofs and the fleet travel with the rows, so a restore can check them again.
const Home = Schema.Struct({
  destination: EnvironmentId,
  destinationScope: Schema.String,
  clusterId: Schema.String,
  bots: Bots,
});
const scopeAndTime = { scope: Schema.String, readAt: NonNegativeInt };
const decodeBots = Schema.decodeUnknownOption(
  Schema.fromJsonString(
    Schema.Struct({ ...scopeAndTime, kind: Schema.Literal("bots"), data: Bots }),
  ),
);
const decodeAsks = Schema.decodeUnknownOption(
  Schema.fromJsonString(
    Schema.Struct({ ...scopeAndTime, kind: Schema.Literal("asks"), data: Asks }),
  ),
);
const decodeHome = Schema.decodeUnknownOption(
  Schema.fromJsonString(
    Schema.Struct({ ...scopeAndTime, kind: Schema.Literal("home"), data: Home }),
  ),
);

interface Contents {
  bots: typeof Bots.Type;
  asks: typeof Asks.Type;
  home: typeof Home.Type;
}
export interface PoolHomeAnswer {
  readonly destination: EnvironmentId;
  readonly destinationScope: string;
  readonly clusterId: string;
  readonly bots: ReadonlyArray<BotProfile>;
}
interface Answers {
  bots: ChannelListBotsResult;
  asks: ChannelListOpenAsksResult;
  home: PoolHomeAnswer;
}
export interface KeptSummary<K extends StoredKind> {
  readonly kind: K;
  readonly scope: string;
  readonly readAt: number;
  readonly data: Contents[K];
}

interface Storage {
  capture?: (id: EnvironmentId) => () => boolean;
  retireRosters?: (id: EnvironmentId | null) => Promise<void>;
  pruneRosters?: () => Promise<void>;
  read: (id: EnvironmentId, kind: StoredKind, scope: string, admitted?: Promise<boolean>) => Promise<string | null>;
  write: (id: EnvironmentId, kind: StoredKind, value: string, scope: string,
    readAt: number, current: () => boolean) => Promise<void>;
  remove: (id: EnvironmentId, kind: StoredKind, scope: string) => Promise<void>;
  markPurge: (id: EnvironmentId | null) => Promise<void>;
  deleteSummaries: (id: EnvironmentId | null) => Promise<void>;
  sweep: (expiredBefore?: number) => Promise<void>;
}

interface InvalidationStore {
  mark: (id: EnvironmentId | null) => Promise<void>;
  has: (id: EnvironmentId | null) => Promise<boolean>;
  clear: (id: EnvironmentId | null) => Promise<void>;
}

interface ReadLease {
  readonly id: EnvironmentId;
  readonly valid: (() => boolean) | undefined;
  readonly writtenAt: Record<StoredKind, Map<string, number>>;
}

const decoders: { [K in StoredKind]: (raw: unknown) => Option.Option<KeptSummary<K>> } = {
  bots: decodeBots,
  asks: decodeAsks,
  home: decodeHome,
};

/** Display fields of the shown bots only: no purpose, instructions, threads or tabs. */
function rosterRows(bots: ReadonlyArray<BotProfile>): Contents["bots"] {
  return bots
    .filter((bot) => bot.hidden !== true && bot.state !== "deleted")
    .map(({ botId, role, name, avatar, color, avatarImageUrl, avatarCrop }) => {
      const path = sanitizeBotAvatarPath(avatarImageUrl);
      return {
        botId, role, name, avatar,
        ...(color === undefined ? {} : { color }),
        ...(path ? { avatarImageUrl: path } : {}),
        ...(path && avatarCrop ? { avatarCrop } : {}),
      };
    });
}

export const summarize: { [K in StoredKind]: (answer: Answers[K]) => Contents[K] } = {
  bots: ({ bots }: Answers["bots"]) => rosterRows(bots),
  asks: ({ asks, total, truncated }: Answers["asks"]) => ({
    asks: asks.map(({ botId, kind, taskId, askedAt }) => ({ botId, kind, taskId, askedAt })),
    total,
    truncated,
  }),
  home: ({ destination, destinationScope, clusterId, bots }: Answers["home"]) => ({
    destination, destinationScope, clusterId, bots: rosterRows(bots),
  }),
};

export function createKeptSummaryStore(storage: Storage, invalidation?: InvalidationStore) {
  const leases = new Map<EnvironmentId, ReadLease>();
  let tail = Promise.resolve();
  const serialized = <A>(action: () => Promise<A>): Promise<A> => {
    const work = tail.then(action);
    tail = work.then(
      () => undefined,
      () => undefined,
    );
    return work;
  };
  const isCurrent = (lease: ReadLease) => leases.get(lease.id) === lease && (lease.valid?.() ?? true);
  const pending = new Map<EnvironmentId | null, () => Promise<void>>();
  let initialized = false;

  async function reconcile(now?: number): Promise<void> {
    if (initialized && pending.size === 0 && now === undefined) return;
    const marks = [...pending];
    // SQL, keychain and the Rust cache can fail independently. Never strand
    // a recoverable native row because a different deletion failed first.
    await allSettledValues(marks.flatMap(([id, writeMark]) => [
      writeMark(), storage.retireRosters?.(id) ?? Promise.resolve(),
    ]));
    await storage.sweep(now === undefined ? undefined : now - KEPT_SUMMARY_TTL);
    for (const [id, writeMark] of marks) {
      if (pending.get(id) !== writeMark) continue;
      await invalidation?.clear(id);
      if (pending.get(id) === writeMark) pending.delete(id);
    }
    initialized = true;
  }

  async function recoverInvalidation(id: EnvironmentId | null) {
    if (!invalidation || !(await invalidation.has(id))) return;
    await storage.retireRosters?.(id);
    await storage.deleteSummaries(id);
    // A purge started during deletion can have written a newer marker.
    if (!pending.has(id)) await invalidation.clear(id);
  }

  async function allSettledValues<const T extends readonly Promise<unknown>[]>(
    promises: T,
  ): Promise<{ -readonly [K in keyof T]: Awaited<T[K]> }> {
    const settled = await Promise.allSettled(promises);
    for (const result of settled) {
      if (result.status === "rejected") throw result.reason;
    }
    return settled.map((result) => (result as PromiseFulfilledResult<unknown>).value) as {
      -readonly [K in keyof T]: Awaited<T[K]>;
    };
  }

  async function recoverInvalidations(id: EnvironmentId) {
    if (!invalidation) return true;
    const [globalMarked, envMarked] = await allSettledValues([
      invalidation.has(null),
      invalidation.has(id),
    ]);
    if (globalMarked) {
      await storage.retireRosters?.(null);
      await storage.deleteSummaries(null);
      if (!pending.has(null)) await invalidation.clear(null);
    }
    if (envMarked) {
      await storage.retireRosters?.(id);
      await storage.deleteSummaries(id);
      if (!pending.has(id)) await invalidation.clear(id);
    }
    return !globalMarked && !envMarked;
  }

  async function readKind<K extends StoredKind>(
    lease: ReadLease,
    kind: K,
    scopes: ReadonlyArray<string>,
    now: number,
    admitted?: Promise<boolean>,
  ): Promise<KeptSummary<K> | null> {
    const [allowed, raws] = await allSettledValues([
      admitted ?? Promise.resolve(true),
      allSettledValues(scopes.map((scope) => storage.read(lease.id, kind, scope, admitted))),
    ]);
    if (!allowed || !isCurrent(lease)) return null;
    let newest: KeptSummary<K> | null = null;
    const staleScopes: Array<string> = [];
    for (let index = 0; index < scopes.length; index += 1) {
      const scope = scopes[index]!;
      const raw = raws[index] ?? null;
      if (raw === null) continue;
      const entry = Option.getOrNull(decoders[kind](raw));
      if (entry === null || entry.scope !== scope || now >= entry.readAt + KEPT_SUMMARY_TTL) {
        staleScopes.push(scope);
      } else if (newest === null || entry.readAt > newest.readAt) {
        newest = entry;
      }
    }
    if (staleScopes.length > 0) {
      await allSettledValues(
        staleScopes.map((scope) => storage.remove(lease.id, kind, scope)),
      );
    }
    return isCurrent(lease) ? newest : null;
  }

  function markPurge(id: EnvironmentId | null) {
    if (id === null) leases.clear();
    else leases.delete(id);
    // Write the tombstone immediately. Physical deletion waits for any native write in progress.
    const marked = storage.markPurge(id).then(
      () => true,
      () => false,
    );
    const markIndependent = () =>
      invalidation?.mark(id).then(
        () => true,
        () => false,
      );
    let independentlyMarked = markIndependent();
    pending.set(id, async () => {
      const sqliteMarked = await marked;
      if (!sqliteMarked && (await independentlyMarked) === false)
        independentlyMarked = markIndependent();
      await independentlyMarked;
      if (sqliteMarked) return;
      try {
        await storage.markPurge(id);
      } catch {
        await storage.deleteSummaries(id);
      }
    });
  }

  function purge(id: EnvironmentId | null) {
    markPurge(id);
    return serialized(() => reconcile());
  }

  return {
    lease(id: EnvironmentId) {
      const previous = leases.get(id);
      if (previous !== undefined && isCurrent(previous)) return previous;
      const lease: ReadLease = {
        id, valid: storage.capture?.(id), writtenAt: { bots: new Map(), asks: new Map(), home: new Map() },
      };
      leases.set(id, lease);
      return lease;
    },
    isCurrent,
    restore<K extends StoredKind>(
      lease: ReadLease,
      kind: K,
      scopes: ReadonlyArray<string>,
      now: number,
    ): Promise<KeptSummary<K> | null> {
      return serialized(async () => {
        if (!isCurrent(lease)) return null;
        await reconcile();
        await recoverInvalidations(lease.id);
        if (!isCurrent(lease)) return null;
        return readKind(lease, kind, scopes, now);
      });
    },
    restorePair(
      lease: ReadLease,
      scopes: ReadonlyArray<string>,
      now: number,
      options?: { readonly onBots?: (bots: KeptSummary<"bots">) => void },
    ): Promise<{
      readonly bots: KeptSummary<"bots"> | null;
      readonly asks: KeptSummary<"asks"> | null;
    }> {
      return serialized(async () => {
        if (!isCurrent(lease)) return { bots: null, asks: null };
        await reconcile();
        if (!isCurrent(lease)) return { bots: null, asks: null };
        // Overlap the exact-key ciphertext and receipt reads with both marker
        // probes. A recovered marker disqualifies every speculative byte.
        const admitted = recoverInvalidations(lease.id).then(ok => ok && isCurrent(lease));
        const botsPromise = readKind(lease, "bots", scopes, now, admitted).then((bots) => {
          // Multiple credentials may disagree on the newest scope. Resolve that conflict first.
          if (bots !== null && scopes.length === 1 && isCurrent(lease)) options?.onBots?.(bots);
          return bots;
        });
        const asksPromise = admitted.then(ok => ok ? readKind(lease, "asks", scopes, now) : null);
        let [bots, asks] = await allSettledValues([botsPromise, asksPromise]);
        if (!isCurrent(lease)) return { bots: null, asks: null };
        if (bots !== null && asks !== null && bots.scope !== asks.scope) {
          if (bots.readAt >= asks.readAt) asks = await readKind(lease, "asks", [bots.scope], now);
          else bots = await readKind(lease, "bots", [asks.scope], now);
        }
        return isCurrent(lease) ? { bots, asks } : { bots: null, asks: null };
      });
    },
    keep<K extends StoredKind>(
      lease: ReadLease,
      kind: K,
      scope: string,
      readAt: number,
      answer: Answers[K],
    ) {
      const payload = JSON.stringify({ kind, scope, readAt, data: summarize[kind](answer) });
      return serialized(async () => {
        if (!isCurrent(lease)) return;
        const times = lease.writtenAt[kind];
        if (readAt < (times.get(scope) ?? 0)) return;
        try {
          await reconcile();
          await recoverInvalidations(lease.id);
          if (!isCurrent(lease)) return;
          await storage.write(lease.id, kind, payload, scope, readAt, () => isCurrent(lease));
        } catch (error) {
          // A failed replacement (even before sealing) must not revive a removed
          // member or photo. Already on the serial tail, so reconcile in place.
          if (kind === "bots" && storage.retireRosters && isCurrent(lease)) {
            markPurge(lease.id);
            await reconcile();
          }
          throw error;
        }
        times.set(scope, readAt);
      });
    },
    maintain: (now: number) =>
      serialized(async () => {
        await reconcile(now);
        await recoverInvalidation(null);
      }),
    /** Remove one kept record if `matches` accepts it, after any write already queued. */
    forget: <K extends StoredKind>(
      id: EnvironmentId,
      kind: K,
      scope: string,
      matches: (entry: KeptSummary<K>) => boolean,
    ) =>
      serialized(async () => {
        const raw = await storage.read(id, kind, scope);
        const entry = raw === null ? null : Option.getOrNull(decoders[kind](raw));
        if (entry !== null && matches(entry)) await storage.remove(id, kind, scope);
      }),
    pruneRosters: () => serialized(async () => { await storage.pruneRosters?.(); }),
    purge,
    purgeAll: () => purge(null),
  };
}
