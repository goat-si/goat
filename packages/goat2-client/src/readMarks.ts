// Sends many read marks of one machine as few commands (mark_read_many), or one by one where the batch is not taken.
import { MARK_READ_MANY_MAX, type ReadMark } from "@goat2/contracts-rs";
import type { CommandBody, CommandResult } from "./wire.ts";

export type ReadMarkError = NonNullable<CommandResult["error"]>;
type Machine = { readonly nodeId: string; readonly name: string };
export interface ReadMarkClient {
  command(body: CommandBody, clientRequestId?: string, options?: { readonly timeoutMs?: number }): Promise<CommandResult>;
}

/** The host or the machine does not take this batch at all; nothing was marked and single marks may still land. */
const BATCH_REFUSED: ReadonlySet<string> = new Set(["remote_outdated", "invalid_request", "bad_frame"]);
const NO_RESULT: ReadMarkError = {
  code: "unknown_outcome", reason: "no_answer", message: "The host did not say which threads it marked.", retryable: true,
};

/** One batch of at most MARK_READ_MANY_MAX marks: each mark's error (null: marked), or "refused" (send single marks). */
export async function sendReadMarkBatch(
  client: ReadMarkClient, marks: readonly ReadMark[], machine?: Machine, timeoutMs?: number, unattended?: boolean,
): Promise<ReadonlyArray<ReadMarkError | null> | "refused"> {
  const entries = marks.map(({ threadId, seq }) => ({ threadId, seq }));
  const body = { type: "mark_read_many", entries, ...(machine ? { machine } : {}), ...(unattended ? { attended: false } : {}) } as CommandBody;
  const r = await (timeoutMs === undefined ? client.command(body) : client.command(body, undefined, { timeoutMs }));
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

/**
 * Marks threads of the connected host read; each mark's error, or null when it was marked. Everything is sent now, in
 * batches where the host takes them (unattended: no person was there, for a host with readAttended): a mark held back here would be lost when the page closes.
 */
export async function sendReadMarks(
  client: ReadMarkClient, marks: readonly ReadMark[], options: { readonly batch: boolean; readonly timeoutMs: number; readonly unattended?: boolean },
): Promise<ReadonlyArray<ReadMarkError | null>> {
  const { batch, timeoutMs, unattended } = options;
  const singles = (some: readonly ReadMark[]) => Promise.all(some.map(async ({ threadId, seq }) => {
    const r = await client.command({ type: "mark_read", threadId, seq, ...(unattended ? { attended: false } : {}) } as CommandBody, undefined, { timeoutMs });
    return r.ok ? null : r.error ?? NO_RESULT;
  }));
  if (!batch || marks.length < 2) return singles(marks);
  const chunks: ReadMark[][] = [];
  for (let at = 0; at < marks.length; at += MARK_READ_MANY_MAX) chunks.push(marks.slice(at, at + MARK_READ_MANY_MAX));
  const answers = await Promise.all(chunks.map(async (chunk) => {
    const answer = await sendReadMarkBatch(client, chunk, undefined, timeoutMs, unattended);
    return answer === "refused" ? singles(chunk) : answer;
  }));
  return answers.flat();
}
