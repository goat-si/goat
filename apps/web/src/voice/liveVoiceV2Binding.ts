// What a Live v2 session is bound to: the canonical target a call names, the work proposals the host would take
// for it, and the wait for the host to acknowledge a scope change. Loaded with the session module (lazy).
import { resolveLiveVoiceContextSource } from "./liveVoiceContext.ts";
import { threadKeyParts } from "../host/threadIdentity.ts";
import { liveVoiceInputOf } from "./liveVoiceStateMachine.ts";
import type { LiveVoiceUiSnapshot, StartLiveVoiceInput } from "./liveVoiceStore.ts";
import { liveV2TargetRef, type LiveV2Channel } from "./liveVoiceV2.ts";

/** The default session thread of a bot on this host, when the workspace has its profile. */
function botSessionThreadOf(botId: string | null | undefined): string | null {
  if (!botId) return null;
  const source = resolveLiveVoiceContextSource({ mode: "bot_live", threadId: null, botId, botName: null });
  return source?.client.getSnapshot().state.bots[botId]?.sessionThreadId ?? null;
}

function cardOf(threadId: string) {
  const source = resolveLiveVoiceContextSource({ mode: "thread_live", threadId, botId: null, botName: null });
  return source?.client.getSnapshot().state.cards[threadId];
}

/**
 * How the host names a thread (scope.rs `target`): "thread:<id>" for a user or worker thread; a bot's chat only
 * through its bot. A thread this page does not know is left to the host as a thread; another kind is not named. A
 * user or worker thread another machine holds (a machine-scoped key) is named by its own id: the host resolves a
 * unique, reachable peer card for it and refuses anything else. A bot's chat on another machine cannot be named.
 */
function threadTargetRef(threadId: string): string | null {
  const card = cardOf(threadId);
  const remote = threadKeyParts(threadId);
  if (remote) return card !== undefined && (card.kind === "user" || card.kind === "worker") ? liveV2TargetRef("thread_live", remote.threadId, null) : null;
  if (card === undefined || card.kind === "user" || card.kind === "worker") return liveV2TargetRef("thread_live", threadId, null);
  return card.kind === "bot" && card.botId ? liveV2TargetRef("bot_live", threadId, card.botId, botSessionThreadOf(card.botId)) : null;
}

/**
 * A Bot Live call names its bot and, for a chat tab, that tab; a Thread Live call names its thread, or the bot of a
 * bot's chat. Null keeps the call on v1.
 */
export function liveV2TargetOf(input: StartLiveVoiceInput): string | null {
  if (input.mode === "bot_live") return liveV2TargetRef("bot_live", input.threadId ?? null, input.botId ?? null, botSessionThreadOf(input.botId));
  return threadTargetRef(input.threadId ?? input.scopeKey);
}

/**
 * Whether the call's conversation lives on another machine (a machine-scoped key). On v1 only the OpenAI key route can
 * serve it: its tools run on this page and name that machine. Every other v1 route would start on this host with an id
 * this host does not hold, so such a call fails with "remote_machine" instead of silently talking to the wrong place.
 */
export function liveTargetIsRemote(input: StartLiveVoiceInput): boolean {
  return threadKeyParts(input.threadId ?? input.scopeKey) !== null;
}

/**
 * The target a running session can be moved to with select_scope, or null when the call must restart instead. The
 * host keeps a session only when the new scope grants the same features (v2.rs `complete`, else revoked): a move
 * between two known local user or worker threads. A bot's chat, a peer's thread or an unknown thread restarts.
 */
export function liveV2MoveTarget(channel: LiveV2Channel, threadId: string): string | null {
  const local = (id: string | undefined) => {
    const card = id === undefined ? undefined : cardOf(id);
    return card !== undefined && (card.kind === "user" || card.kind === "worker") && !card.machine;
  };
  const from = channel.target?.startsWith("thread:") ? channel.target.slice("thread:".length) : undefined;
  return local(from) && local(threadId) ? liveV2TargetRef("thread_live", threadId, null) : null;
}

/**
 * The target a v2 write proposal for this thread names, or null when the host would refuse it: the host takes a
 * proposal only for the target the session is bound to (Thread Live: the bound thread; Bot Live: the bot's own
 * chat, never another thread) and only when the session may propose work there.
 */
export function liveV2ProposalTarget(snap: LiveVoiceUiSnapshot, channel: LiveV2Channel | null, threadId: string): string | null {
  const input = liveVoiceInputOf(snap);
  if (!input) return null;
  const bound = snap.mode === "bot_live" ? (snap.activeThreadId ?? botSessionThreadOf(snap.activeBotId)) : snap.activeThreadId;
  if (bound !== threadId) return null;
  const targetRef = liveV2TargetOf(input);
  if (targetRef === null) return null;
  // Until the host's socket is open the session's features are not on this page yet; the host decides then.
  return channel === null || channel.canPropose(targetRef) ? targetRef : null;
}

/** The host answers a move within its own 10 s resolve bound (v2.rs RPC_TIMEOUT); this waits a little longer. */
const SCOPE_SWITCH_TIMEOUT_MS = 12_000;

/**
 * Gives up on a scope change the host never acknowledged: what the channel held is dropped and onStuck starts a
 * session on the target the screen names. current: the channel of the running session.
 */
export function createLiveV2ScopeSwitchWatch(current: () => LiveV2Channel | null, onStuck: () => void) {
  let timer: ReturnType<typeof setTimeout> | null = null;
  const clear = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };
  return {
    clear,
    watch(channel: LiveV2Channel): void {
      clear();
      timer = setTimeout(() => {
        timer = null;
        if (current() !== channel || !channel.switching) return;
        channel.abandonScopeSwitch();
        onStuck();
      }, SCOPE_SWITCH_TIMEOUT_MS);
    },
  };
}
