import type { RunId } from "@goat2/contracts";
import type { ThreadFeedMessage } from "../../../lib/threadActivityTypes";

// The caller already selected a terminal, settled footer. Use the visible
// text Copy has assembled, including earlier segments in the same turn.
export function canReadResponse(
  message: ThreadFeedMessage,
  failedRunIds: ReadonlySet<RunId>,
  text: string,
): boolean {
  return (
    message.role === "assistant" &&
    !message.streaming &&
    message.projectedItem?.item.status === "completed" &&
    message.runId !== null &&
    !failedRunIds.has(message.runId) &&
    text.length >= 800
  );
}
