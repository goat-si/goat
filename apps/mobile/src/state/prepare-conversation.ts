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

/** What GOAT Bot selection reads to find the conversation its screen will show. */
export interface GoatBotConversationReads {
  /** The main bot's saved conversation; undefined while preferences load, null with none saved. */
  readonly mainBotRef: () => ChannelBotRef | null | undefined;
  /** The computer whose roster names the members, as the roster and Home pick it. */
  readonly homeEnvironmentId: () => EnvironmentId | null;
  readonly membersSupported: (environmentId: EnvironmentId) => boolean;
  /** The roster this phone last read from that computer, while it may still be shown. */
  readonly keptBots: (environmentId: EnvironmentId) => ReadonlyArray<BotProfile> | null;
}

// The chat a bot screen shows can be a chat tab the person picked earlier in this app run, kept
// where selection cannot read it; with other tabs open the shown conversation is unknown.
const showsOneChat = (bot: BotProfile) => mobileBotOpenChats(bot).length === 1;

/**
 * The conversation a GOAT Bot route will show, as GoatBotRouteScreen picks it: the main bot's
 * saved conversation, or a named member's own. A named member that is unknown, deleted or not
 * supported resolves to nothing; it never falls back to the main bot's conversation.
 */
export function goatBotConversation(
  params: { readonly taskId?: string; readonly botId?: string; readonly rosterEnvironmentId?: string } | undefined,
  reads: GoatBotConversationReads,
): PrepareConversationInput | null {
  // A task's rows are filtered by its screen once it resolves the task.
  if (params?.taskId !== undefined) return null;
  const botId = params?.botId;
  if (botId === undefined) {
    const botRef = reads.mainBotRef();
    if (!botRef) return null;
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
  const member = reads
    .keptBots(environmentId)
    ?.find((bot) => bot.role === "member" && bot.botId === botId);
  if (member === undefined || member.state === "deleted" || !showsOneChat(member)) return null;
  return {
    destination: "bot",
    environmentId: member.environmentId,
    botId,
    chatThreadId: member.sessionThreadId,
  };
}

