import { useState } from "react";

interface DraftOwner {
  readonly botId: string | null;
  readonly taskId: string | null;
  /** Where the message would go; null while the session has not resolved it. */
  readonly destination: string | null;
  /** The bot chat (tab) the draft is written in, when the caller tracks chats. */
  readonly chatId: string | null;
  /** Counts owner changes; what the draft's files, picks and answering are keyed on. */
  readonly generation: number;
}

/**
 * Who the message being written belongs to: the bot or member and task shown, and the destination
 * the session sends to. A different bot, task or destination drops the draft; a destination that
 * goes missing for a while, resolves for the first time or is confirmed again keeps it.
 */
export function useGoatBotDraftOwner(
  current: {
    readonly botId: string | null;
    readonly taskId: string | null;
    readonly environmentId: string | null;
    readonly threadId: string | null;
  },
  onChange: () => void,
): number {
  return useGoatBotDraftOwnerState(current, onChange).generation;
}

/**
 * The owner's generation, and whether the draft already belongs to a resolved destination. Until it does (a bot entered
 * while its session still connects), the first destination that resolves adopts the draft, so text typed before then
 * can only ever go to this bot. Once one is known, a later, different one drops the draft (see above).
 */
export function useGoatBotDraftOwnerState(
  current: {
    readonly botId: string | null;
    readonly taskId: string | null;
    readonly environmentId: string | null;
    readonly threadId: string | null;
    /** The selected bot chat: another chat drops the draft even before any destination resolves. */
    readonly chatId?: string | null | undefined;
  },
  onChange: () => void,
): { readonly generation: number; readonly destinationKnown: boolean } {
  const destination =
    current.environmentId === null || current.threadId === null
      ? null
      : JSON.stringify([current.environmentId, current.threadId]);
  const [owner, setOwner] = useState<DraftOwner>({
    botId: current.botId,
    taskId: current.taskId,
    destination,
    chatId: current.chatId ?? null,
    generation: 0,
  });
  const changed =
    owner.botId !== current.botId ||
    owner.taskId !== current.taskId ||
    (current.chatId !== undefined && owner.chatId !== current.chatId) ||
    (destination !== null && owner.destination !== null && destination !== owner.destination);
  // Set during render, before the new owner's screen commits, so the old draft is never shown for it.
  if (changed) {
    setOwner({
      botId: current.botId,
      taskId: current.taskId,
      destination,
      chatId: current.chatId ?? null,
      generation: owner.generation + 1,
    });
    onChange();
  } else if (destination !== null && owner.destination === null) {
    setOwner({ ...owner, destination });
  }
  return changed
    ? { generation: owner.generation + 1, destinationKnown: destination !== null }
    : { generation: owner.generation, destinationKnown: owner.destination !== null || destination !== null };
}
