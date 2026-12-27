import type { HostSnapshot } from "../../host/client.ts";


export function isTurnMemorySendPending(snapshot: HostSnapshot, threadId: string): boolean {
  const botId = snapshot.state.cards[threadId]?.botId;
  return snapshot.outbox?.some((entry) =>
    (entry.status === "queued" || entry.status === "sending") &&
    (entry.target.threadId === threadId ||
      (!entry.target.threadId && !!botId && entry.target.botId === botId)),
  ) ?? false;
}

