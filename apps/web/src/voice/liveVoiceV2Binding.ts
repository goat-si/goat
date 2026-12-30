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

// Reject remote targets because thread:<id> omits the machine and could bind a same-id thread elsewhere.
// Let the host resolve unknown ids. Address bot chats through their bot (scope.rs target).
function threadTargetRef(threadId: string): string | null {
  const card = cardOf(threadId);
  if (threadKeyParts(threadId) !== null || card?.machine) return null;
  if (card === undefined || card.kind === "user" || card.kind === "worker") return liveV2TargetRef("thread_live", threadId, null);
  return card.kind === "bot" && card.botId ? liveV2TargetRef("bot_live", threadId, card.botId, botSessionThreadOf(card.botId)) : null;
}

/** Null means the target cannot use v2. */
export function liveV2TargetOf(input: StartLiveVoiceInput): string | null {
  if (input.mode === "bot_live") return liveV2TargetRef("bot_live", input.threadId ?? null, input.botId ?? null, botSessionThreadOf(input.botId));
  return threadTargetRef(input.threadId ?? input.scopeKey);
}

// Only the v1 OpenAI key route runs tools here with the remote machine id.
// Reject other routes with remote_machine to avoid addressing the wrong host.
export function liveTargetIsRemote(input: StartLiveVoiceInput): boolean {
  const key = input.threadId ?? input.scopeKey;
  return threadKeyParts(key) !== null || Boolean(cardOf(key)?.machine);
}

// A change in granted features revokes the session (v2.rs complete). Only move between known
// local user or worker threads. Restart for bots, peers and unknown threads.
export function liveV2MoveTarget(channel: LiveV2Channel, threadId: string): string | null {
  const local = (id: string | undefined) => {
    const card = id === undefined ? undefined : cardOf(id);
    return card !== undefined && (card.kind === "user" || card.kind === "worker") && !card.machine;
  };
  const from = channel.target?.startsWith("thread:") ? channel.target.slice("thread:".length) : undefined;
  return local(from) && local(threadId) ? liveV2TargetRef("thread_live", threadId, null) : null;
}

/** A write requires the bound thread or bot chat and permission to propose work in that scope. */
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
