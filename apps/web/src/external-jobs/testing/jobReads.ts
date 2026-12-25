// The socket side of a job read, for tests: answers each frame as the host does, by its reqId.
import type { ClientFrame } from "@goat2/contracts-rs";
import type { JobsClient } from "../jobRequests.ts";

type JobRead = Extract<ClientFrame, { type: "external_job_list" | "external_job_detail" }>;
/** A sent read with the fields of both kinds. */
export interface SentFrame { readonly type: string; readonly reqId: string; readonly jobId?: string; readonly completedCursor?: string; readonly state?: string; readonly cursor?: string }
type Pending = JobsClient["answerPort"]["pending"];
type Answer = Parameters<Parameters<Pending["set"]>[1]>[0];

export function readsAnswered(answer: (frame: SentFrame) => Promise<object> | object): Pick<JobsClient, "answerPort" | "commandTimeoutMs"> {
  const pending: Pending = new Map();
  let reads = 0;
  const send = async (frame: JobRead) => {
    const { reqId } = frame;
    const result = await answer(frame);
    pending.get(reqId)?.({ type: "command_result", reqId, ...result } as Answer);
    pending.delete(reqId);
  };
  return {
    commandTimeoutMs: 1000,
    answerPort: { isOpen: () => true, newId: () => "read-" + ++reads, send: (frame) => void send(frame as JobRead), pending, timers: { setTimeout: () => 0, clearTimeout: () => {} } },
  };
}
