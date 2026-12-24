// Sends many read marks of one machine as few commands (mark_read_many), or one by one where the batch is not taken.
import { MARK_READ_MANY_MAX, type ReadMark } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "./wire.ts";

export type ReadMarkError = NonNullable<CommandResult["error"]>;
type Machine = { readonly nodeId: string; readonly name: string };
export interface ReadMarkClient {
  command(body: CommandBody): Promise<CommandResult>;
}

/** Single marks on the way at once where the host does not take a batch. */
const SINGLES_AT_ONCE = 4;
/** The host or the machine does not take this batch at all; nothing was marked and single marks may still land. */
const BATCH_REFUSED: ReadonlySet<string> = new Set(["remote_outdated", "invalid_request", "bad_frame"]);
const NO_RESULT: ReadMarkError = {
  code: "unknown_outcome", reason: "no_answer", message: "The host did not say which threads it marked.", retryable: true,
};

/** One batch of at most MARK_READ_MANY_MAX marks: each mark's error (null: marked), or "refused" (send single marks). */
export async function sendReadMarkBatch(
  client: ReadMarkClient, marks: readonly ReadMark[], machine?: Machine,
): Promise<ReadonlyArray<ReadMarkError | null> | "refused"> {
  const entries = marks.map(({ threadId, seq }) => ({ threadId, seq }));
  const r = await client.command({ type: "mark_read_many", entries, ...(machine ? { machine } : {}) } as CommandBody);
  if (!r.ok) {
    const error = r.error ?? NO_RESULT;
    return BATCH_REFUSED.has(error.reason) || error.code === "invalid_request" ? "refused" : marks.map(() => error);
  }
  // An ok without the per-thread result says nothing about any thread: never taken as marked.
  const failed = r.value?.markReadMany?.failed;
  if (!failed) return marks.map(() => NO_RESULT);
  const byThread = new Map(failed.map((f) => [f.threadId, f]));
  return marks.map((mark) => {
    const failure = byThread.get(mark.threadId);
    return failure ? { code: failure.code, reason: failure.reason, message: "The thread was not marked read.", retryable: false } : null;
  });
}

/** Marks threads of the connected host read; each mark's error, or null when it was marked. */
export async function sendReadMarks(
  client: ReadMarkClient, marks: readonly ReadMark[], batch: boolean,
): Promise<Array<ReadMarkError | null>> {
  const errors: Array<ReadMarkError | null> = [];
  let batching = batch && marks.length > 1;
  for (let at = 0; batching && at < marks.length; at += MARK_READ_MANY_MAX) {
    const answer = await sendReadMarkBatch(client, marks.slice(at, at + MARK_READ_MANY_MAX));
    if (answer === "refused") batching = false;
    else errors.push(...answer);
  }
  let next = errors.length;
  const single = async () => {
    while (next < marks.length) {
      const at = next++;
      const mark = marks[at];
      if (!mark) return;
      const r = await client.command({ type: "mark_read", threadId: mark.threadId, seq: mark.seq } as CommandBody);
      errors[at] = r.ok ? null : r.error ?? NO_RESULT;
    }
  };
  await Promise.all(Array.from({ length: SINGLES_AT_ONCE }, single));
  return errors;
}
