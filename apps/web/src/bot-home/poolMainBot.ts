// The Pool's main bot on another machine (host_status.poolMain, W2-Pool) as this desktop's main bot row. A desktop that
// lost the Pool's main claim has no main bot of its own, so its Bot home showed none (or an empty local GOAT) while the
// conversation went on on the main's machine. Here the host's poolMain names that machine and bot; list_bots with that
// machine (host_status.remoteBots) gives the bot's session thread, name and face; the remote cards feed gives its card.
// The row then opens through BotChat's existing path for a bot whose session runs on another machine (card.machine).
import { useSyncExternalStore } from "react";
import type { BotProfile, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { HostStatus, HostStatusEvent } from "../host/hostStatus.ts";
import { botStateOf, type BotRowData } from "../host/cardSelectors.ts";
import { threadKey } from "../host/threadIdentity.ts";

/** The Pool's main bot: its machine and its profile as that machine answered list_bots. */
export interface PoolMain {
  readonly machine: MachineRef;
  readonly profile: BotProfile;
}

type PoolClient = Pick<HostClient, "watchHostStatus" | "command">;

/** How long a read profile is kept before it is read again (a rename or new face on that machine). */
export const POOL_MAIN_REFRESH_MS = 60_000;
/** The first retry after a failed read (that machine offline or still starting); doubled per failure up to the refresh. */
export const POOL_MAIN_RETRY_MS = 2_000;

export interface PoolMainReader {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly get: () => PoolMain | null;
}

const sameMain = (a: PoolMain | null, b: PoolMain | null): boolean =>
  a === b || (a !== null && b !== null && JSON.stringify(a) === JSON.stringify(b));

/** Follows host_status.poolMain and reads that bot's profile from its machine (only while host_status.remoteBots). A
 * failed or empty read is tried again after POOL_MAIN_RETRY_MS, doubled per failure up to POOL_MAIN_REFRESH_MS; a read
 * profile is read again every POOL_MAIN_REFRESH_MS. A later main, or the last watcher leaving, stops the timer and drops
 * what an earlier read answers. */
export function createPoolMainReader(client: PoolClient): PoolMainReader {
  let value: PoolMain | null = null;
  let main: { readonly botId: string; readonly machine: MachineRef } | null = null;
  let key: string | null = null;
  let remoteBots = false;
  let seq = 0;
  let inFlight = false;
  let failures = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let stop: (() => void) | null = null;
  // Set before watching: the feed replays its latest status synchronously inside watchHostStatus.
  let active = false;
  const listeners = new Set<() => void>();
  const set = (next: PoolMain | null) => {
    if (sameMain(value, next)) return;
    value = next;
    for (const listener of listeners) listener();
  };
  const clearTimer = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };
  const later = (ms: number) => {
    clearTimer();
    timer = setTimeout(() => {
      timer = null;
      read();
    }, ms);
  };
  const failed = () => {
    failures += 1;
    later(Math.min(POOL_MAIN_RETRY_MS * 2 ** (failures - 1), POOL_MAIN_REFRESH_MS));
  };
  const read = () => {
    if (!main || !remoteBots || inFlight || !active) return;
    const { botId, machine } = main;
    const n = ++seq;
    inFlight = true;
    client.command({ type: "list_bots", machine }).then(
      (result) => {
        if (n !== seq) return;
        inFlight = false;
        if (!result.ok) {
          if (result.error?.code === "permission_denied" || result.error?.code === "unauthenticated" || result.error?.reason === "not_allowed") set(null);
          return failed();
        }
        const profile = (result.value?.bots ?? []).find((bot) => bot.botId === botId && !bot.archivedAt) ?? null;
        set(profile ? { machine, profile } : null);
        if (!profile) return failed();
        failures = 0;
        later(POOL_MAIN_REFRESH_MS);
      },
      () => {
        if (n !== seq) return;
        inFlight = false;
        failed();
      },
    );
  };
  const reset = () => {
    clearTimer();
    seq += 1;
    inFlight = false;
    failures = 0;
  };
  const onStatus = (status: HostStatus | null, event: HostStatusEvent) => {
    // Disconnected: keep what is known; the card shows the machine's state and the next status reads again.
    if (!status) {
      reset();
      remoteBots = false;
      if (event === "error") set(null);
      return;
    }
    const next = status.poolMain;
    const nextKey = next ? JSON.stringify([next.nodeId, next.botId]) : null;
    const wasSupported = remoteBots;
    remoteBots = status.remoteBots === true;
    if (nextKey !== key || !remoteBots) {
      key = nextKey;
      main = next ? { botId: next.botId, machine: { nodeId: next.nodeId, name: next.nodeId } } : null;
      reset();
      set(null);
    }
    if (!main || !remoteBots) return clearTimer();
    if (timer === null && !inFlight && (!wasSupported || value === null)) read();
  };
  return {
    subscribe: (onChange) => {
      listeners.add(onChange);
      if (!active) {
        active = true;
        stop = client.watchHostStatus(onStatus);
        // A status replayed from the cache, or a profile kept from an earlier watch: read now, which re-arms the timer.
        if (timer === null) read();
      }
      return () => {
        listeners.delete(onChange);
        if (listeners.size === 0 && active) {
          active = false;
          stop?.();
          stop = null;
          reset();
        }
      };
    },
    get: () => value,
  };
}

const readers = new WeakMap<object, PoolMainReader>();
const NO_READER: PoolMainReader = { subscribe: () => () => {}, get: () => null };

/** The one reader of this client (the workspace, the tray feed and notifications share it). A client without a status
 * feed or commands (a test double) reads null. */
export function poolMainReaderFor(client: Partial<PoolClient>): PoolMainReader {
  if (typeof client.watchHostStatus !== "function" || typeof client.command !== "function") return NO_READER;
  let reader = readers.get(client);
  if (!reader) {
    reader = createPoolMainReader(client as PoolClient);
    readers.set(client, reader);
  }
  return reader;
}

/** The Pool's main bot when it lives on another machine; null on the machine that holds it, with the Pool off, or before
 * its profile was read. */
export function usePoolMain(client: Partial<PoolClient>): PoolMain | null {
  const reader = poolMainReaderFor(client);
  return useSyncExternalStore(reader.subscribe, reader.get, () => null);
}

/** The Pool main's session card in this client's cards (the remote cards feed), or null until it arrives. */
export function poolMainCard(cards: Readonly<Record<string, ThreadCard | undefined>>, main: PoolMain | null): ThreadCard | null {
  if (!main) return null;
  const card = cards[threadKey(main.profile.sessionThreadId, main.machine)];
  return card?.machine?.nodeId === main.machine.nodeId ? card : null;
}

/** The store key of the Pool main's session thread (machine-scoped, as the remote cards feed keys it). */
export function poolMainThreadKey(main: PoolMain): string {
  return threadKey(main.profile.sessionThreadId, main.machine);
}

/** Whether the Pool main stands in as this desktop's main bot: its card is here and this machine has no live main bot of
 * its own (the rule withPoolMainRow applies). */
export function poolMainApplies(
  bots: Readonly<Record<string, BotProfile | undefined>>,
  main: PoolMain | null,
  card: ThreadCard | null,
): main is PoolMain {
  return main !== null && card !== null && !Object.values(bots).some((bot) => bot?.role === "main" && !bot.archivedAt);
}

let lastRows: { readonly args: readonly unknown[]; readonly rows: BotRowData[] } | null = null;

/** Bot rows with the Pool's main bot as the main row, once its card is here. This machine's rows of the same bot id
 * leave the list: every machine's main bot has the same id, and here that is an archived former main (still listed
 * under Settings > Bots) or another machine's card. Unchanged while this machine still has a live main bot of its own
 * (its join has not finished) or the Pool main's card has not arrived. The same inputs answer the same array. */
export function withPoolMainRow(
  rows: BotRowData[],
  bots: Readonly<Record<string, BotProfile | undefined>>,
  main: PoolMain | null,
  card: ThreadCard | null,
): BotRowData[] {
  const args = [rows, bots, main, card] as const;
  if (lastRows && lastRows.args.every((arg, i) => arg === args[i])) return lastRows.rows;
  const next = poolMainRows(rows, bots, main, card);
  lastRows = { args, rows: next };
  return next;
}

/** withPoolMainRow without its one-entry cache, for readers outside the workspace (the tray feed, notifications), so
 * they never evict the workspace's cached rows. */
export function poolMainRows(
  rows: BotRowData[],
  bots: Readonly<Record<string, BotProfile | undefined>>,
  main: PoolMain | null,
  card: ThreadCard | null,
): BotRowData[] {
  if (!poolMainApplies(bots, main, card) || !card) return rows;
  const { profile } = main;
  const row: BotRowData = {
    botId: profile.botId,
    threadId: profile.sessionThreadId,
    name: profile.name,
    purpose: profile.purpose,
    face: profile.face,
    role: "main",
    state: botStateOf(card),
    line: card.needsYou?.summary ?? card.latestAnswerExcerpt ?? "",
    updatedAt: card.updatedAt,
    card,
  };
  return [row, ...rows.filter((r) => r.botId !== profile.botId)];
}
