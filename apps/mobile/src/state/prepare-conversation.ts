import type { BotProfile, ChannelBotRef, EnvironmentId, ThreadId } from "@goat2/contracts";

import { mobileBotOpenChats } from "../features/goat-bot/mobileBotChatTabs";

/**
 * Conversations being opened, held loaded until their screen subscribes. Selecting a thread or a
 * GOAT Bot chat prepares its conversation before navigation commits; the screen's own
 * subscription keeps it afterwards. Pure: the app wires `open` to its atom registry.
 */
export type ConversationDestination = "thread" | "bot";

export interface PrepareConversationInput {
  readonly destination: ConversationDestination;
  readonly environmentId: EnvironmentId;
  /** The thread a thread destination shows. */
  readonly threadId?: ThreadId;
  readonly botId?: string;
  /** The conversation a bot destination shows: the main bot's or the member's own thread. */
  readonly chatThreadId?: ThreadId;
  readonly taskId?: string;
  /**
   * Newer taps win: an older generation is stale and prepares nothing. Omitted: the next one.
   * Selection resolves its target synchronously today, so only a target that resolves later
   * (from `nextConversationGeneration`) passes one.
   */
  readonly generation?: number;
}

export interface ConversationTarget {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
}

export interface ConversationLease {
  readonly key: string;
  readonly target: ConversationTarget;
  readonly generation: number;
  /** False once released by expiry, eviction or cancel. */
  readonly held: boolean;
  /** Releases the conversation now; calling it again does nothing. */
  cancel(): void;
}

export interface ConversationLeasesOptions {
  /** Loads the conversation and returns its release, or null when it must not load yet. */
  readonly open: (target: ConversationTarget) => (() => void) | null;
  /** How long an unclaimed conversation stays loaded. */
  readonly holdMs: number;
  readonly maxLeases?: number;
  readonly setTimer?: (run: () => void, ms: number) => unknown;
  readonly clearTimer?: (timer: unknown) => void;
}

export const MAX_PREPARED_CONVERSATIONS = 2;

/** The thread a destination shows; a bot without a resolved conversation has none to borrow. */
export function conversationThreadOf(input: PrepareConversationInput): ThreadId | null {
  return (input.destination === "thread" ? input.threadId : input.chatThreadId) ?? null;
}

export function createConversationLeases(options: ConversationLeasesOptions) {
  const maxLeases = options.maxLeases ?? MAX_PREPARED_CONVERSATIONS;
  const setTimer = options.setTimer ?? ((run, ms) => setTimeout(run, ms));
  const clearTimer =
    options.clearTimer ?? ((timer) => clearTimeout(timer as ReturnType<typeof setTimeout>));
  let newest = 0;
  const leases = new Map<string, Held>();

  interface Held {
    readonly lease: ConversationLease;
    generation: number;
    timer: unknown;
    readonly release: () => void;
  }

  const drop = (key: string, held: Held) => {
    if (leases.get(key) !== held) return;
    leases.delete(key);
    clearTimer(held.timer);
    held.release();
  };
  const arm = (key: string, held: Held) => {
    clearTimer(held.timer);
    held.timer = setTimer(() => drop(key, held), options.holdMs);
  };

  return {
    /** A generation for a prepare that resolves later; any newer prepare makes it stale. */
    nextGeneration: () => ++newest,
    isStale: (generation: number | undefined) => generation !== undefined && generation < newest,
    prepare(input: PrepareConversationInput): ConversationLease | null {
      const generation = input.generation ?? newest + 1;
      if (generation < newest) return null;
      newest = generation;
      const threadId = conversationThreadOf(input);
      if (threadId === null) return null;
      const key = `${input.environmentId}\u0000${threadId}`;
      const existing = leases.get(key);
      if (existing !== undefined) {
        existing.generation = generation;
        arm(key, existing);
        return existing.lease;
      }
      const target = { environmentId: input.environmentId, threadId };
      const release = options.open(target);
      if (release === null) return null;
      const held: Held = {
        generation,
        timer: undefined,
        release,
        lease: {
          key,
          target,
          get generation() {
            return held.generation;
          },
          get held() {
            return leases.get(key) === held;
          },
          cancel: () => drop(key, held),
        },
      };
      leases.set(key, held);
      arm(key, held);
      while (leases.size > maxLeases) {
        let oldest: [string, Held] | null = null;
        for (const entry of leases) {
          if (oldest === null || entry[1].generation < oldest[1].generation) oldest = entry;
        }
        if (oldest === null) break;
        drop(oldest[0], oldest[1]);
      }
      return held.lease;
    },
    /** The conversations held now, oldest first. */
    held(): ReadonlyArray<ConversationLease> {
      return [...leases.values()]
        .sort((left, right) => left.generation - right.generation)
        .map((held) => held.lease);
    },
    cancelAll() {
      for (const [key, held] of [...leases]) drop(key, held);
    },
  };
}

export type ConversationLeases = ReturnType<typeof createConversationLeases>;

/** Minimal shape of a live Pool route needed for bot conversation preparation. */
export interface PreparedPoolRoute {
  readonly environmentId: EnvironmentId;
}

/** What GOAT Bot selection reads to find the conversation its screen will show. */
export interface GoatBotConversationReads<Route extends PreparedPoolRoute = PreparedPoolRoute> {
  /** The main bot's saved conversation; undefined while preferences load, null with none saved. */
  readonly mainBotRef: () => ChannelBotRef | null | undefined;
  /** The computer whose roster names the members, as the roster and Home pick it. */
  readonly homeEnvironmentId: () => EnvironmentId | null;
  readonly membersSupported: (environmentId: EnvironmentId) => boolean;
  /** The roster may show a paired member before server capabilities arrive. Navigation only. */
  readonly pendingMemberSource?: (source: string) => boolean;
  /** The roster this phone last read from that computer, while it may still be shown. */
  readonly keptBots: (environmentId: EnvironmentId) => ReadonlyArray<BotProfile> | null;
  /**
   * Active Pool route when pooled: `undefined` for standalone hosts, `null` when pooled but
   * waiting/refused/unagreed (must fail closed with no legacy fallback), or a live route.
   */
  readonly poolRoute?: () => Route | null | undefined;
  /** Passively peeked, already-settled live pooled profiles (zero speculative RPCs). */
  readonly livePoolBots?: (route: Route) => ReadonlyArray<BotProfile> | null;
  /** Fail-closed positive permission/session/liveness gate for pooled preparation. */
  readonly canOperateBot?: (environmentId: EnvironmentId) => boolean;
  /** Fail-closed read/refusal/denial gate for standalone hosts (roster host and destination host). */
  readonly canReadStandalone?: (environmentId: EnvironmentId) => boolean;
}

// The chat a bot screen shows can be a chat tab the person picked earlier in this app run, kept
// where selection cannot read it; with other tabs open the shown conversation is unknown.
const showsOneChat = (bot: BotProfile) => mobileBotOpenChats(bot).length === 1;

/**
 * Passively resolved destination identity of a GOAT Bot route, derived independently of lease
 * eligibility so delayed-navigation guards cover multi-chat bots, task routes, B->C remaps,
 * sessionThreadId remaps, deleted bots, and refusal/owner drift against the current roster.
 */
export type ResolvedGoatBotTarget =
  | {
      readonly kind: "resolved";
      readonly environmentId: EnvironmentId;
      readonly threadId: ThreadId | null;
    }
  | { readonly kind: "unresolved" }
  | { readonly kind: "blocked" };

export function resolveGoatBotTarget<Route extends PreparedPoolRoute = PreparedPoolRoute>(
  params: { readonly taskId?: string; readonly botId?: string; readonly rosterEnvironmentId?: string } | undefined,
  reads: GoatBotConversationReads<Route>,
): ResolvedGoatBotTarget {
  const botId = params?.botId;
  const poolRoute = reads.poolRoute?.();
  if (poolRoute === null) return { kind: "blocked" };
  if (poolRoute !== undefined) {
    if (params?.rosterEnvironmentId !== undefined && params.rosterEnvironmentId !== poolRoute.environmentId) {
      return { kind: "blocked" };
    }
    const bots = reads.livePoolBots?.(poolRoute) ?? null;
    if (bots === null) return { kind: "unresolved" };
    if (botId === undefined) {
      const main = bots.find((bot) => bot.role === "main" && bot.state !== "deleted");
      if (main === undefined) return { kind: "blocked" };
      return {
        kind: "resolved",
        environmentId: main.environmentId,
        threadId: main.sessionThreadId,
      };
    }
    if (!reads.membersSupported(poolRoute.environmentId)) return { kind: "blocked" };
    const member = bots.find((bot) => bot.role === "member" && bot.botId === botId);
    if (member === undefined || member.state === "deleted") return { kind: "blocked" };
    return {
      kind: "resolved",
      environmentId: member.environmentId,
      threadId: member.sessionThreadId,
    };
  }
  if (botId === undefined) {
    const botRef = reads.mainBotRef();
    if (!botRef) return { kind: "unresolved" };
    if (reads.canReadStandalone && !reads.canReadStandalone(botRef.environmentId)) {
      return { kind: "blocked" };
    }
    return {
      kind: "resolved",
      environmentId: botRef.environmentId,
      threadId: botRef.threadId,
    };
  }
  const environmentId = reads.homeEnvironmentId();
  if (
    params?.rosterEnvironmentId !== undefined &&
    (environmentId === null || params.rosterEnvironmentId === environmentId) &&
    reads.pendingMemberSource?.(params.rosterEnvironmentId)
  ) {
    return { kind: "unresolved" };
  }
  if (params?.rosterEnvironmentId !== undefined && params.rosterEnvironmentId !== environmentId) {
    return { kind: "blocked" };
  }
  if (environmentId === null) return { kind: "unresolved" };
  if (!reads.membersSupported(environmentId)) return { kind: "blocked" };
  if (reads.canReadStandalone && !reads.canReadStandalone(environmentId)) return { kind: "blocked" };
  const kept = reads.keptBots(environmentId);
  if (kept === null) return { kind: "unresolved" };
  const member = kept.find((bot) => bot.role === "member" && bot.botId === botId);
  if (member === undefined || member.state === "deleted") return { kind: "blocked" };
  if (reads.canReadStandalone && !reads.canReadStandalone(member.environmentId)) {
    return { kind: "blocked" };
  }
  return {
    kind: "resolved",
    environmentId: member.environmentId,
    threadId: member.sessionThreadId,
  };
}

/**
 * The conversation a GOAT Bot route will show, as GoatBotRouteScreen picks it: the main bot's
 * saved conversation, or a named member's own. A named member that is unknown, deleted or not
 * supported resolves to nothing; it never falls back to the main bot's conversation.
 */
export function goatBotConversation<Route extends PreparedPoolRoute = PreparedPoolRoute>(
  params: { readonly taskId?: string; readonly botId?: string; readonly rosterEnvironmentId?: string } | undefined,
  reads: GoatBotConversationReads<Route>,
): PrepareConversationInput | null {
  // A task's rows are filtered by its screen once it resolves the task.
  if (params?.taskId !== undefined) return null;
  const botId = params?.botId;
  const poolRoute = reads.poolRoute?.();
  // A pooled host whose route is waiting/refused/unagreed must never leak a stale legacy mainBotRef.
  if (poolRoute === null) return null;
  if (poolRoute !== undefined) {
    if (params?.rosterEnvironmentId !== undefined && params.rosterEnvironmentId !== poolRoute.environmentId) {
      return null;
    }
    if (reads.canOperateBot && !reads.canOperateBot(poolRoute.environmentId)) return null;
    const bots = reads.livePoolBots?.(poolRoute) ?? null;
    if (bots === null) return null;
    if (botId === undefined) {
      const main = bots.find((bot) => bot.role === "main" && bot.state !== "deleted");
      if (main === undefined || !showsOneChat(main)) return null;
      return {
        destination: "bot",
        environmentId: main.environmentId,
        chatThreadId: main.sessionThreadId,
      };
    }
    if (!reads.membersSupported(poolRoute.environmentId)) return null;
    const member = bots.find((bot) => bot.role === "member" && bot.botId === botId);
    if (member === undefined || member.state === "deleted" || !showsOneChat(member)) return null;
    return {
      destination: "bot",
      environmentId: member.environmentId,
      botId,
      chatThreadId: member.sessionThreadId,
    };
  }
  if (botId === undefined) {
    const botRef = reads.mainBotRef();
    if (!botRef) return null;
    if (reads.canReadStandalone && !reads.canReadStandalone(botRef.environmentId)) return null;
    const main = reads.keptBots(botRef.environmentId)?.find((bot) => bot.role === "main");
    if (main !== undefined && !showsOneChat(main)) return null;
    return {
      destination: "bot",
      environmentId: botRef.environmentId,
      chatThreadId: botRef.threadId,
    };
  }
  const environmentId = reads.homeEnvironmentId();
  if (params?.rosterEnvironmentId !== undefined && params.rosterEnvironmentId !== environmentId) return null;
  if (environmentId === null || !reads.membersSupported(environmentId)) return null;
  if (reads.canReadStandalone && !reads.canReadStandalone(environmentId)) return null;
  const member = reads
    .keptBots(environmentId)
    ?.find((bot) => bot.role === "member" && bot.botId === botId);
  if (member === undefined || member.state === "deleted" || !showsOneChat(member)) return null;
  if (reads.canReadStandalone && !reads.canReadStandalone(member.environmentId)) return null;
  return {
    destination: "bot",
    environmentId: member.environmentId,
    botId,
    chatThreadId: member.sessionThreadId,
  };
}

