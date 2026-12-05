// P0-01.8 (GOAT 1 #3973): GOAT's instructions in the OpenCode 2 server session's "goat" instructions
// entry. The server's own background work for the session reads that entry, so the host replaces it
// (session.withdraw_memory) when memory goes off instead of waiting for the next turn to rewrite it.
// GOAT 1 clears its memory entry only inside a turn start
// (916b5ccc1b2 packages/provider-opencode/src/server/v2/adapter.ts:3287-3306).
import { HelperError } from "../../protocol.ts";
import type { OpenCode2Runtime } from "./runtime.ts";

/** How long a withdrawal may take to replace the entry. */
export const GOAT_ENTRY_WITHDRAW_MS = 10_000;
/** How long a withdrawal waits before writing the replacement again after an earlier write was abandoned. */
export const GOAT_ENTRY_SETTLE_MS = 1_000;

/**
 * Whether a failed entry write means the server has no instructions entry endpoint (an older OpenCode 2 server):
 * it answered, but with a "not found" that is not an OpenCode error (a non-JSON 404 page, an undeclared 404, 405 or
 * 501, or a JSON body without an OpenCode error tag). Such a server never stored a "goat" entry, so a session that
 * writes none has nothing to withdraw. A transport failure, a timeout or a tagged OpenCode error (bad request,
 * unauthorized, session not found) is not this.
 */
export function isMissingEntryEndpoint(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  const value = error as { name?: unknown; reason?: unknown; cause?: unknown; _tag?: unknown };
  if (value.name === "ClientError") {
    if (value.reason === "UnsupportedContentType" || value.reason === "MalformedResponse") return true;
    const status = (value.cause as { status?: unknown } | undefined)?.status;
    return value.reason === "UnexpectedStatus" && (status === 404 || status === 405 || status === 501);
  }
  // A declared 404 the client built from a JSON body: OpenCode's own errors carry a _tag.
  return error instanceof Error && value._tag === undefined && value.name === "Error";
}

export class GoatInstructionsEntry {
  readonly #runtime: OpenCode2Runtime;
  readonly #sessionID: string;
  /** The last write (settled either way): writes go out one at a time, in call order. That order is the helper's: */
  #last: Promise<void> = Promise.resolve();
  /** an earlier write abandoned (aborted, timed out) before the server answered may still land after a later one (review R1 P2-2). */
  #abandoned = false;
  constructor(runtime: OpenCode2Runtime, sessionID: string) { this.#runtime = runtime; this.#sessionID = sessionID; }

  /** Writes `value` after any earlier write has settled, so the last call's value lands last; ends when `signal` aborts. */
  write(value: string, signal: AbortSignal): Promise<void> {
    const write = this.#last.then(() => {
      if (signal.aborted) throw new Error("OpenCode 2 instructions write cancelled");
      let answered = false;
      const put = this.#runtime.client.session.instructions.entry.put({ sessionID: this.#sessionID, key: "goat", value }, { signal }).finally(() => { answered = true; });
      // Abort listeners run before the put's own rejection settles, so an abort before the server answered is seen as abandoned.
      const aborted = new Promise<never>((_, reject) => signal.addEventListener("abort", () => { if (!answered) this.#abandoned = true; reject(new Error("OpenCode 2 instructions write cancelled")); }, { once: true }));
      return Promise.race([put, aborted]);
    }).then(() => undefined);
    this.#last = write.catch(() => undefined);
    return write;
  }

  /**
   * Rewrites the entry with `value`, bounded at 10 s by `wait` (the session's timer) and cancelled with `parent`. When an
   * earlier write was abandoned, it may reach the server after this one: wait `GOAT_ENTRY_SETTLE_MS` and write `value` again.
   */
  async replace(value: string, wait: (milliseconds: number, signal: AbortSignal) => Promise<void>, parent: AbortSignal): Promise<void> {
    const controller = new AbortController(); const stop = () => controller.abort();
    parent.addEventListener("abort", stop, { once: true });
    const rewrite = async () => {
      await this.write(value, controller.signal);
      if (!this.#abandoned) return;
      await wait(GOAT_ENTRY_SETTLE_MS, controller.signal);
      await this.write(value, controller.signal);
      this.#abandoned = false;
    };
    try {
      await Promise.race([
        rewrite().catch(() => { throw new HelperError("transport", "OpenCode 2 could not replace GOAT's instructions"); }),
        wait(GOAT_ENTRY_WITHDRAW_MS, controller.signal).then(() => { throw new HelperError("transport", "OpenCode 2 did not replace GOAT's instructions within 10 s"); }),
      ]);
    } finally { parent.removeEventListener("abort", stop); controller.abort(); }
  }
}
