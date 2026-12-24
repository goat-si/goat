// Which bot a thread belongs to, for the timeline, the turn cards and the composer. Everything comes from the bots and
// cards this app already holds (no request), and a caller re-renders only when the bot's own profile changes, never on a
// card or streaming frame.
import { useContext, useRef, useSyncExternalStore } from "react";
import type { BotFace, BotProfile, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { TurnThreadContextNode } from "../state/turnThreadCardPlace.ts";
import { cardRevision } from "./cardRevisions.ts";
import { useOptionalHostClient } from "./HostProvider.tsx";
import type { HostState } from "./store.ts";

export interface BotIdentity {
  readonly botId: string;
  readonly name: string;
  readonly role: "main" | "member";
  /** Null for a bot on another machine: its card names it, its profile stays on that machine. */
  readonly face: BotFace | null;
  /** The other machine the bot lives on; null for a bot of this machine. */
  readonly machine: MachineRef | null;
}

type Bots = HostState["bots"];
type Cards = HostState["cards"];

const localIdentities = new WeakMap<BotProfile, BotIdentity>();
const profilesByThread = new WeakMap<Bots, ReadonlyMap<string, BotProfile>>();
interface RemoteBots {
  /** Relayed bot threads by "<node id> <thread id>" and by bare thread id (null when two machines hold that id). */
  readonly byThread: ReadonlyMap<string, ThreadCard | null>;
  readonly keys: ReadonlySet<string>;
  readonly signature: string;
}
const remoteBotCards = new WeakMap<Cards, RemoteBots>();
const remoteBotsByRevision = new WeakMap<object, RemoteBots>();

function localIdentity(profile: BotProfile): BotIdentity {
  let identity = localIdentities.get(profile);
  if (!identity) {
    identity = { botId: profile.botId, name: profile.name.trim() || profile.botId, role: profile.role === "main" ? "main" : "member", face: profile.face, machine: null };
    localIdentities.set(profile, identity);
  }
  return identity;
}

function profileIndex(bots: Bots): ReadonlyMap<string, BotProfile> {
  let index = profilesByThread.get(bots);
  if (!index) {
    const next = new Map<string, BotProfile>();
    for (const botId in bots) {
      const profile = bots[botId];
      if (!profile) continue;
      for (const tab of profile.chatTabs ?? []) next.set(tab.threadId, profile);
      next.set(profile.sessionThreadId, profile);
    }
    index = next;
    profilesByThread.set(bots, index);
  }
  return index;
}

function remoteBotIndex(cards: Cards): RemoteBots {
  let index = remoteBotCards.get(cards);
  if (index) return index;
  // Most publications change cards that are no remote bot's (a running thread): they keep the previous index.
  const revision = cardRevision(cards);
  const previous = revision.previous && remoteBotsByRevision.get(revision.previous);
  const isRemoteBot = (card: ThreadCard | undefined) => card?.machine != null && card.kind === "bot";
  if (previous && revision.ids?.every((key) => !previous.keys.has(key) && !isRemoteBot(cards[key]))) index = previous;
  else {
    const byThread = new Map<string, ThreadCard | null>();
    const keys = new Set<string>();
    for (const key in cards) {
      const card = cards[key];
      if (!card?.machine || !isRemoteBot(card)) continue;
      keys.add(key);
      byThread.set(card.machine.nodeId + " " + card.id, card);
      byThread.set(card.id, byThread.has(card.id) ? null : card);
    }
    index = { byThread, keys, signature: [...keys].sort().join("\n") };
  }
  remoteBotCards.set(cards, index);
  remoteBotsByRevision.set(revision.token, index);
  return index;
}

/** Which remote bot threads this app holds: equal while none arrives or leaves. */
export const remoteBotSignature = (cards: Cards): string => remoteBotIndex(cards).signature;

function remoteIdentity(card: ThreadCard | null | undefined): BotIdentity | null {
  if (!card?.machine) return null;
  const botId = card.botId ?? card.id;
  return { botId, name: card.title.trim() || botId, role: botId === "main" ? "main" : "member", face: null, machine: card.machine };
}

/**
 * The bot whose thread this is (its session, a chat tab or a channel conversation), or null for any other thread.
 * `nodeId` names the machine the thread is on; null reads this machine first, then the one other machine holding it.
 */
export function botIdentityOfThread(state: Pick<HostState, "bots" | "cards">, threadId: string, nodeId: string | null): BotIdentity | null {
  if (nodeId !== null) return remoteIdentity(remoteBotIndex(state.cards).byThread.get(nodeId + " " + threadId));
  const profile = profileIndex(state.bots).get(threadId);
  if (profile) return localIdentity(profile);
  const card = state.cards[threadId];
  if (card) {
    const owner = card.kind === "bot" && card.botId ? state.bots[card.botId] : undefined;
    return owner ? localIdentity(owner) : null;
  }
  return remoteIdentity(remoteBotIndex(state.cards).byThread.get(threadId));
}

function sameIdentity(a: BotIdentity | null, b: BotIdentity | null): boolean {
  if (a === b) return true;
  return a !== null && b !== null && a.botId === b.botId && a.name === b.name && a.role === b.role && a.face === b.face &&
    a.machine?.nodeId === b.machine?.nodeId && a.machine?.name === b.machine?.name;
}

const NO_SUBSCRIBE = () => () => {};
const READ_NULL = () => null;

/** botIdentityOfThread for a row or chip. `nodeId` undefined: the machine of the timeline it is drawn in. */
export function useBotOfThread(threadId: string | null, nodeId?: string | null): BotIdentity | null {
  const client = useOptionalHostClient();
  const timelineNodeId = useContext(TurnThreadContextNode);
  const node = nodeId === undefined ? timelineNodeId : nodeId;
  const last = useRef<BotIdentity | null>(null);
  const read = () => {
    const next = client === null || threadId === null ? null : botIdentityOfThread(client.getSnapshot().state, threadId, node);
    if (!sameIdentity(last.current, next)) last.current = next;
    return last.current;
  };
  return useSyncExternalStore(client !== null && threadId !== null ? cardsSubscribeOf(client) : NO_SUBSCRIBE, read, READ_NULL);
}

/** The bots of this machine a message can go to, main bot first, without the one whose chat `threadId` is. */
export function reachableBots(bots: Bots, threadId: string | null): ReadonlyArray<BotProfile> {
  const own = threadId === null ? undefined : profileIndex(bots).get(threadId);
  return Object.values(bots)
    .filter((bot): bot is BotProfile => bot !== undefined && !bot.archivedAt && bot !== own)
    .sort((a, b) => Number(b.role === "main") - Number(a.role === "main") || a.name.localeCompare(b.name));
}
