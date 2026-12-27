// One authority per client for Bot Home, the tray and notification navigation.
import { useEffect, useState, useSyncExternalStore } from "react";
import type { BotProfile, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { readyPoolOwner, type HostStatus, type PoolFence, type PoolOwner } from "../host/hostStatus.ts";
import { cardRevision } from "../host/cardRevisions.ts";
import { botActivityAt, botPreviewLine, botSessionCard, botStateOf, type BotRowData } from "../host/cardSelectors.ts";
import type { OutboxTarget } from "../host/outbox.ts";

export interface PoolMain {
  readonly machine: MachineRef;
  readonly profile: BotProfile;
  readonly members?: readonly BotProfile[];
  readonly local?: boolean;
  readonly logicalIds?: ReadonlyMap<string, string>;
  readonly fence?: PoolFence;
  readonly key?: string;
}

/** null is standalone. While waiting, even a live local main is ineligible. */
export type PoolSnapshot = PoolMain | "waiting" | null;
type PoolClient = Pick<HostClient, "watchHostStatus" | "command"> & Partial<Pick<HostClient, "getSnapshot" | "subscribe">>;
type Route = {
  machine: MachineRef;
  local: boolean;
  mainId: string | undefined;
  owner: PoolOwner | null;
};

export const POOL_MAIN_REFRESH_MS = 60_000;
export const POOL_MAIN_RETRY_MS = 2_000;

export interface PoolMainReader {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly get: () => PoolMain | null;
  readonly snapshot: () => PoolSnapshot;
  /** Reads the roster again now (a change made on the Hub from here); a read in flight reads once more after it. */
  readonly refresh: () => void;
  /** True while a verified Hub roster read is in flight. */
  readonly refreshing: () => boolean;
  /** The last host status named a Hub (a route, ready or not): "waiting" then means its roster is not verified yet. */
  readonly pooled: () => boolean;
}

function routeFor(status: HostStatus): Route | "waiting" | null {
  const owner = readyPoolOwner(status);
  if (owner === "waiting") return owner;
  const main = status.poolMain;
  if (!owner && !main) return null;
  const nodeId = owner?.nodeId ?? main?.nodeId;
  if (!nodeId || (main && main.nodeId !== nodeId)) return "waiting";
  // poolMain is a remote route only. A ready owner with no route is the connected host.
  const local = owner !== null && main === undefined;
  if (!local && status.remoteBots !== true) return "waiting";
  return { machine: { nodeId, name: nodeId }, local, mainId: main?.botId, owner };
}

function rosterFor(route: Route, profiles: readonly BotProfile[], key: string): PoolMain | null {
  const { owner, machine, mainId, local } = route;
  const logicalIds = new Map<string, string>();
  const roster: Readonly<Record<string, string>> = owner?.roster ?? {};
  for (const [logical, physical] of Object.entries(roster)) logicalIds.set(physical, logical);
  const active = profiles.filter((p) => !p.archivedAt && p.sessionThreadId && (!owner || logicalIds.has(p.botId)));
  const mains = active.filter((p) => p.role === "main");
  const profile = mains[0];
  if (!profile || mains.length !== 1 || (mainId && profile.botId !== mainId) ||
      new Set(active.map((p) => p.botId)).size !== active.length ||
      new Set(active.map((p) => p.sessionThreadId)).size !== active.length) return null;
  const members = active.filter((p) => p.role === "member");
  const fence = owner && { clusterId: owner.clusterId, generation: owner.generation, rosterRevision: owner.rosterRevision, nodeId: owner.nodeId };
  return { machine, profile, members, local, key, ...(fence ? { logicalIds, fence } : {}) };
}

/** Invalidate synchronously on every change, including a return to the same machine. Delayed
 * list_bots replies and already-mounted composers can otherwise outlive a cutover. */
export function createPoolMainReader(client: PoolClient): PoolMainReader {
  let value: PoolSnapshot = "waiting";
  let route: Route | null = null;
  let key = "";
  let epoch = 0;
  let remoteRevision: number | undefined;
  let pooled = false;
  let inFlight = false;
  let changedDuringRead = false;
  let failures = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let stop: (() => void) | null = null;
  const listeners = new Set<() => void>();
  const publish = (next: PoolSnapshot) => {
    if (value === next || JSON.stringify(value) === JSON.stringify(next)) return;
    value = next;
    for (const listener of listeners) listener();
  };
  const reset = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    epoch++;
    route = null;
    inFlight = false;
    changedDuringRead = false;
    failures = 0;
  };
  const read = () => {
    if (!route || inFlight || !listeners.size) return;
    if (timer !== null) clearTimeout(timer);
    timer = null;
    const current = route;
    const request = epoch;
    inFlight = true;
    const settle = (next: PoolMain | null) => {
      if (epoch !== request) return;
      inFlight = false;
      if (changedDuringRead) {
        changedDuringRead = false;
        if (next) return read();
      }
      if (!next) epoch++;
      failures = next ? 0 : failures + 1;
      const delay = next ? POOL_MAIN_REFRESH_MS : Math.min(POOL_MAIN_RETRY_MS * 2 ** (failures - 1), POOL_MAIN_REFRESH_MS);
      timer = setTimeout(read, delay);
      publish(next ?? "waiting");
    };
    client.command({ type: "list_bots", ...(current.local ? {} : { machine: current.machine }) }).then(
      (result) => {
        if (epoch !== request) return;
        const bots = result.ok ? result.value?.bots : undefined;
        settle(bots ? rosterFor(current, bots, String(epoch)) : null);
      },
      () => settle(null),
    );
  };
  const onStatus = (status: HostStatus | null) => {
    // Standalone has offline roster previews. A disconnected secondary must never show
    // those previews as its Hub, even briefly, while waiting for a fresh status.
    const offline = !status && client.getSnapshot?.().connection !== "open";
    const next = status ? routeFor(status) : !pooled && offline ? null : "waiting";
    if (status) pooled = next !== null;
    const nextKey = JSON.stringify(next);
    const changed = remoteRevision !== status?.remoteBotRevision;
    remoteRevision = status?.remoteBotRevision;
    if (key === nextKey) {
      // A profile change keeps the same route, mounted conversation and draft.
      if (changed && route && !route.local) {
        if (inFlight) changedDuringRead = true;
        else read();
      }
      return;
    }
    key = nextKey;
    reset();
    if (next === null || next === "waiting") return publish(next);
    route = next;
    publish("waiting");
    read();
  };
  return {
    subscribe: (onChange) => {
      listeners.add(onChange);
      if (listeners.size === 1) {
        const stopStatus = client.watchHostStatus(onStatus);
        let bots = client.getSnapshot?.().state.bots;
        // A local change invalidates the Hub read. Only a fresh owner-filtered list
        // can replace it, never a same-id bot from the secondary's cards stream.
        const stopBots = client.subscribe?.(() => {
          const next = client.getSnapshot?.().state.bots;
          if (next === bots) return;
          bots = next;
          if (!route?.local) return;
          if (inFlight) changedDuringRead = true;
          else read();
        });
        stop = () => { stopBots?.(); stopStatus(); };
      }
      return () => {
        listeners.delete(onChange);
        if (listeners.size === 0) {
          stop?.();
          stop = null;
          reset();
          value = "waiting";
          key = "";
        }
      };
    },
    get: () => value === "waiting" ? null : value,
    snapshot: () => value,
    refresh: () => {
      if (!route || !listeners.size) return;
      if (inFlight) changedDuringRead = true;
      else read();
    },
    refreshing: () => inFlight,
    pooled: () => pooled,
  };
}

const readers = new WeakMap<object, PoolMainReader>();
const NO_READER: PoolMainReader = { subscribe: () => () => {}, get: () => null, snapshot: () => null, refresh: () => {}, refreshing: () => false, pooled: () => false };

export function poolMainReaderFor(client: Partial<PoolClient>): PoolMainReader {
  if (typeof client.watchHostStatus !== "function" || typeof client.command !== "function") return NO_READER;
  let reader = readers.get(client);
  if (!reader) {
    reader = createPoolMainReader(client as PoolClient);
    readers.set(client, reader);
  }
  return reader;
}

export function usePoolMain(client: Partial<PoolClient>): PoolSnapshot {
  const reader = poolMainReaderFor(client);
  return useSyncExternalStore(reader.subscribe, reader.snapshot, () => "waiting" as const);
}

type Cards = Readonly<Record<string, ThreadCard>>;
const cachedRows = new WeakMap<PoolMain, { token: object; rows: BotRowData[] }>();
const WAITING_ROWS: BotRowData[] = [];

export function poolMainRows(cards: Cards, pool: Exclude<PoolSnapshot, null>): BotRowData[] {
  if (pool === "waiting") return WAITING_ROWS;
  const token = cardRevision(cards).token;
  const cached = cachedRows.get(pool);
  if (cached?.token === token) return cached.rows;
  const rows = [pool.profile, ...(pool.members ?? [])].map((profile) => {
    // The store reuses identical cards across A → B → A. Bind the exact session to
    // the freshly verified roster's key and fence on the row, never on the card.
    const machine = pool.local ? undefined : pool.machine;
    const card = botSessionCard(cards, profile, machine);
    const logicalId = pool.logicalIds?.get(profile.botId);
    return {
      botId: profile.botId, name: profile.name, role: profile.role, purpose: profile.purpose, face: profile.face,
      threadId: card?.id ?? null, card, state: botStateOf(card),
      updatedAt: botActivityAt(cards, card, profile, machine), line: botPreviewLine(card),
      poolProfile: profile,
      ...(!pool.local ? { avatarMachineId: pool.machine.nodeId } : {}),
      ...(logicalId ? { logicalId } : {}),
      ...(pool.key ? { poolKey: pool.key } : {}),
      ...(pool.fence ? { expectedPoolOwner: pool.fence } : {}),
    };
  });
  cachedRows.set(pool, { token, rows });
  return rows;
}

export function botSendTarget(bot: BotRowData): OutboxTarget {
  return { botId: bot.botId, ...(bot.threadId ? { threadId: bot.threadId } : {}),
    ...(bot.card?.machine ? { machine: bot.card.machine } : {}),
    ...(bot.expectedPoolOwner ? { expectedPoolOwner: bot.expectedPoolOwner } : {}) };
}

/** #6208: where a message typed in a thread view (Threads, a popout, the Changes panel) goes. A Hub's bot conversation
 * (a main or member bot's session or one of its chat tabs, as the host's BotProfile::owns_chat counts them) carries the
 * fence Bot Home sends with, read from the current verified roster. Null while that roster does not hold the
 * conversation on that machine (the Hub moved, its roster changed, or this is another machine's copy), or while a
 * known Hub's roster is still unverified: every machine under a Hub refuses an unfenced bot send (send_owner.rs), so
 * the text stays here instead. Before any host status is known the bot id rides along and the client's Hub gate
 * (HostStatusFeed.checkPoolTarget) decides. */
export function threadSendTarget(client: Partial<PoolClient>, card: Pick<ThreadCard, "id" | "kind" | "botId" | "machine">): OutboxTarget | null {
  const target: OutboxTarget = { threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) };
  if (card.kind !== "bot" || !card.botId) return target;
  const reader = poolMainReaderFor(client);
  const pool = reader.snapshot();
  if (pool === null) return target;
  if (pool === "waiting") return reader.pooled() ? null : { ...target, botId: card.botId };
  // A Pool route without an owner (an older Hub) has no fence to carry.
  if (!pool.fence) return target;
  const onHub = card.machine?.nodeId === (pool.local ? undefined : pool.machine.nodeId);
  const profile = onHub ? [pool.profile, ...(pool.members ?? [])].find((p) => p.botId === card.botId) : undefined;
  const owns = profile !== undefined && (profile.sessionThreadId === card.id ||
    (profile.chatTabs ?? []).some((tab) => tab.threadId === card.id));
  return owns ? { ...target, botId: card.botId, expectedPoolOwner: pool.fence } : null;
}

/** The same destination under the same Hub tuple: a send pinned before an await goes out only if nothing moved. */
export function sameSendTarget(a: OutboxTarget, b: OutboxTarget): boolean {
  const x = a.expectedPoolOwner;
  const y = b.expectedPoolOwner;
  return a.threadId === b.threadId && a.botId === b.botId && a.machine?.nodeId === b.machine?.nodeId &&
    x?.clusterId === y?.clusterId && x?.nodeId === y?.nodeId && x?.generation === y?.generation && x?.rosterRevision === y?.rosterRevision;
}

export function botCanSend(client: HostClient, bot: BotRowData): boolean {
  const snapshot = readers.get(client)?.snapshot();
  if (!bot.poolKey) return snapshot == null && (!bot.poolProfile || Boolean(bot.card && bot.threadId));
  if (!snapshot || snapshot === "waiting" || snapshot.key !== bot.poolKey || !bot.poolProfile) return false;
  const profile = [snapshot.profile, ...(snapshot.members ?? [])].find((p) => p.botId === bot.botId);
  if (!profile || !bot.threadId || !bot.card) return false;
  if (bot.tabThreadId && !profile.chatTabs?.some((t) => t.threadId === bot.tabThreadId && !t.closedAt)) return false;
  if ((bot.tabThreadId ?? profile.sessionThreadId) !== bot.threadId) return false;
  const cards = client.getSnapshot().state.cards;
  const card = bot.tabThreadId
    ? botSessionCard(cards, { ...profile, sessionThreadId: bot.threadId }, snapshot.local ? undefined : snapshot.machine)
    : poolMainRows(cards, snapshot).find((row) => row.botId === bot.botId)?.card;
  return Boolean(card && !card.fenced && card.machine?.nodeId === bot.card?.machine?.nodeId);
}

export function poolDraftKey(bot: BotRowData): string | null {
  if (!bot.poolProfile) return null;
  const fence = bot.expectedPoolOwner;
  return "bot:pool:" + JSON.stringify([fence?.clusterId, fence?.nodeId ?? bot.card?.machine?.nodeId,
    bot.logicalId ?? bot.botId, bot.threadId, fence?.generation, fence?.rosterRevision]);
}

export function outboxBelongsToBot(target: OutboxTarget, bot: BotRowData): boolean {
  if (target.machine?.nodeId !== bot.card?.machine?.nodeId) return false;
  const owner = target.expectedPoolOwner;
  const fence = bot.expectedPoolOwner;
  if (owner?.clusterId !== fence?.clusterId || owner?.generation !== fence?.generation ||
      owner?.nodeId !== fence?.nodeId || owner?.rosterRevision !== fence?.rosterRevision) return false;
  return target.threadId ? target.threadId === bot.threadId : !bot.tabThreadId && target.botId === bot.botId;
}


export function usePoolSelection(
  rows: readonly BotRowData[],
  botId: string | null | undefined,
  poolMain: PoolSnapshot,
  setUi: (patch: { botId: string }) => void,
  /** The rows are a complete roster (a verified Hub roster, or the local roster after cards_caught_up). */
  settled = true,
) {
  const main = rows.find((r) => r.role === "main") ?? null;
  // Keep the selected origin across a cutover, even when its physical id now belongs to another bot.
  const [selection, setSelection] = useState<{ id: string; logical: string; cluster: string } | null>(null);
  const retained = selection && selection.id === botId && selection.cluster === main?.expectedPoolOwner?.clusterId ? selection : null;
  // A restarted host sends its bots one by one, main first: until the roster is complete, a selected bot that has not
  // arrived yet is waited for. Falling back to main would open (and mark read) main's chat for a moment.
  const selectedBot = rows.find((r) => retained ? r.logicalId === retained.logical : r.botId === botId) ?? (settled || !botId ? main : null);
  const selectedId = selectedBot?.botId;
  const selectedOrigin = selectedBot?.logicalId;
  const cluster = selectedBot?.expectedPoolOwner?.clusterId;
  // ratchet-allow react-effect-hooks -- Synchronize the stored selection only after a committed roster has resolved.
  useEffect(() => {
    if (poolMain === "waiting") return;
    if (!selectedId || !selectedOrigin || !cluster) { setSelection(null); return; }
    setSelection({ id: selectedId, logical: selectedOrigin, cluster });
    if (selectedId !== botId) setUi({ botId: selectedId });
  }, [poolMain, selectedId, selectedOrigin, cluster, botId, setUi]);
  return { main, selectedBot };
}
