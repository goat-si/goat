// The socket side of a job read, for tests: answers each frame as the host does, by its reqId.
import type { ClientFrame } from "@goat2/contracts-rs";
import type { JobsClient } from "./jobContract.ts";

export type SentFrame = ClientFrame & { readonly completedCursor?: string; readonly state?: string; readonly cursor?: string };
type Pending = JobsClient["answerPort"]["pending"];

export function readsAnswered(answer: (frame: SentFrame) => Promise<object> | object): Pick<JobsClient, "answerPort" | "commandTimeoutMs"> {
  const pending: Pending = new Map();
  let reads = 0;
  const send = async (frame: SentFrame) => {
    const reqId = (frame as { readonly reqId: string }).reqId;
    const result = await answer(frame);
    pending.get(reqId)?.({ type: "command_result", reqId, ...result } as Parameters<Pending extends Map<string, infer F> ? F & ((result: never) => void) : never>[0]);
    pending.delete(reqId);
  };
  return {
    commandTimeoutMs: 1000,
    answerPort: { isOpen: () => true, newId: () => "read-" + ++reads, send: (frame) => void send(frame), pending, timers: { setTimeout: () => 0, clearTimeout: () => {} } },
  };
}
