import { hasGoat2ConfirmedClientRequestId } from "@goat/client-runtime/goat2/thread-confirmation";
import { threadHasCaughtUpTo } from "@goat/client-runtime/state/threads";
import type { QueuedThreadMessage } from "./thread-outbox-model";

type MessageIdentity = Pick<
  QueuedThreadMessage,
  "environmentId" | "threadId" | "messageId" | "commandId"
>;
type Messages = ReadonlyArray<{ readonly id: string }> | undefined;

function isGoat2MessageConfirmed(message: MessageIdentity, messages: Messages): boolean {
  if (messages === undefined) return false;
  return hasGoat2ConfirmedClientRequestId({
    environmentId: message.environmentId,
    threadId: message.threadId,
    projection: { messages },
    clientRequestId: message.commandId,
  });
}

export function isThreadMessageEchoed(message: MessageIdentity, messages: Messages): boolean {
  return (
    messages?.some((entry) => entry.id === message.messageId) === true ||
    isGoat2MessageConfirmed(message, messages)
  );
}

export function hasThreadCaughtUpToMessage(
  message: MessageIdentity & { readonly sequence?: number | undefined },
  thread: { readonly sequence: number; readonly messages: Messages },
): boolean {
  // GOAT 2 receipts use a local synthetic sequence, so the exact accepted command ID
  // confirms delivery even if the projected host sequence has not reached that number.
  return isGoat2MessageConfirmed(message, thread.messages) || threadHasCaughtUpTo(message, thread);
}
