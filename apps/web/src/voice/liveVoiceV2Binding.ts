// What a Live v2 session is bound to: the canonical target a call names, the work proposals the host would take
// for it, and the wait for the host to acknowledge a scope change. Loaded with the session module (lazy).
import { resolveLiveVoiceContextSource } from "./liveVoiceContext.ts";
import { liveVoiceInputOf } from "./liveVoiceStateMachine.ts";
import type { LiveVoiceUiSnapshot, StartLiveVoiceInput } from "./liveVoiceStore.ts";
import { liveV2TargetRef, type LiveV2Channel } from "./liveVoiceV2.ts";

/** The default session thread of a bot on this host, when the workspace has its profile. */
function botSessionThreadOf(botId: string | null | undefined): string | null {
  if (!botId) return null;
  const source = resolveLiveVoiceContextSource({ mode: "bot_live", threadId: null, botId, botName: null });
  return source?.client.getSnapshot().state.bots[botId]?.sessionThreadId ?? null;
}

/**
 * Whether the host resolves "thread:<id>" for this thread: only a user or worker thread (scope.rs `target`); a bot's
 * chat needs its bot target. A thread this page does not know is left to the host.
 */
function threadTargetable(threadId: string): boolean {
  const source = resolveLiveVoiceContextSource({ mode: "thread_live", threadId, botId: null, botName: null });
  const kind = source?.client.getSnapshot().state.cards[threadId]?.kind;
  return kind === undefined || kind === "user" || kind === "worker";
}

/**
 * A Bot Live call names its bot and, for a chat tab, that tab; a Thread Live call names its thread. Null keeps the
 * call on v1, and a follow to such a thread restarts the call instead of moving the v2 session.
 */
export function liveV2TargetOf(input: StartLiveVoiceInput): string | null {
  if (input.mode === "bot_live") return liveV2TargetRef("bot_live", input.threadId ?? null, input.botId ?? null, botSessionThreadOf(input.botId));
  const threadId = input.threadId ?? input.scopeKey;
  return threadTargetable(threadId) ? liveV2TargetRef(input.mode, threadId, null) : null;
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
