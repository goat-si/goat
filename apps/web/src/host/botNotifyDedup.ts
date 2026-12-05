// Shared pure helpers for bot thread `user.notified` multi-bubble dedup and user request message ids.
// Lives under `src/host/` (outside `src/v1/`) so both GOAT 2 (`bot-home/`) and the v1 seam (`projectThread.ts`)
// share identical logic without crossing the `@v1/surfaces` compiler boundary.

export const USER_REQUEST_MESSAGE_ID_PREFIX = "req:";

/** Namespaces clientRequestId so user message ids never collide with engine item ids (e.g. "c1"). */
export function userMessageIdForRequest(clientRequestId: string): string {
  return `${USER_REQUEST_MESSAGE_ID_PREFIX}${clientRequestId}`;
}

export function normalizeBotBubbleText(text: string): string {
  return text.trim().replace(/\r\n?/g, "\n").replace(/\s+/g, " ");
}

export interface BotNotifyDeduper {
  acceptAssistantMessage(runId: string | null, text: string): boolean;
  acceptUserNotified(runId: string | null, kind: string, text: string): boolean;
}

export function createBotNotifyDeduper(): BotNotifyDeduper {
  const assistantByRun = new Map<string, Set<string>>();
  const notifiedByRun = new Map<string, Set<string>>();
  const acksByRun = new Map<string, Set<string>>();

  const addTo = (map: Map<string, Set<string>>, runId: string, value: string) => {
    let set = map.get(runId);
    if (!set) {
      set = new Set<string>();
      map.set(runId, set);
    }
    set.add(value);
  };

  return {
    acceptAssistantMessage(runId, text) {
      const norm = normalizeBotBubbleText(text);
      if (runId !== null && norm.length > 0) {
        if (notifiedByRun.get(runId)?.has(norm)) return false;
        addTo(assistantByRun, runId, norm);
      }
      return true;
    },
    acceptUserNotified(runId, kind, text) {
      const norm = normalizeBotBubbleText(text);
      if (norm.length === 0) return false;
      if (runId !== null) {
        if (kind === "ack") addTo(acksByRun, runId, norm);
        const seenAssistant = assistantByRun.get(runId);
        if (seenAssistant?.has(norm)) return false;
        if (notifiedByRun.get(runId)?.has(norm)) return false;
        // Host guards::final_text strips a repeated leading ack from `last_answer`; dedupe that suffix mirror too.
        if (kind === "result" && seenAssistant && seenAssistant.size > 0) {
          const acks = acksByRun.get(runId);
          if (acks) {
            for (const ack of acks) {
              if (seenAssistant.has(`${ack} ${norm}`)) return false;
            }
          }
        }
        addTo(notifiedByRun, runId, norm);
      }
      return true;
    },
  };
}
