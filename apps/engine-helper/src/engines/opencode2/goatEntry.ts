// P0-01.8 (GOAT 1 #3973): GOAT's instructions in the OpenCode 2 server session's "goat" instructions
// entry. The server's own background work for the session reads that entry, so the host replaces it
// (session.withdraw_memory) when memory goes off instead of waiting for the next turn to rewrite it.
// GOAT 1 clears its memory entry only inside a turn start
// (916b5ccc1b2 packages/provider-opencode/src/server/v2/adapter.ts:3287-3306).
import { HelperError } from "../../protocol.ts";
import type { OpenCode2Runtime } from "./runtime.ts";

/** How long a withdrawal may take to replace the entry. */
export const GOAT_ENTRY_WITHDRAW_MS = 10_000;

export class GoatInstructionsEntry {
  readonly #runtime: OpenCode2Runtime;
  readonly #sessionID: string;
  /** The last write (settled either way): writes go out one at a time, in call order. */
  #last: Promise<void> = Promise.resolve();
  constructor(runtime: OpenCode2Runtime, sessionID: string) { this.#runtime = runtime; this.#sessionID = sessionID; }

  /** Writes `value` after any earlier write has settled, so the last call's value lands last; ends when `signal` aborts. */
  write(value: string, signal: AbortSignal): Promise<void> {
    const write = this.#last.then(() => {
      if (signal.aborted) throw new Error("OpenCode 2 instructions write cancelled");
      const aborted = new Promise<never>((_, reject) => signal.addEventListener("abort", () => reject(new Error("OpenCode 2 instructions write cancelled")), { once: true }));
      return Promise.race([this.#runtime.client.session.instructions.entry.put({ sessionID: this.#sessionID, key: "goat", value }, { signal }), aborted]);
    }).then(() => undefined);
    this.#last = write.catch(() => undefined);
    return write;
  }

  /** Rewrites the entry with `value`, bounded at 10 s by `wait` (the session's timer) and cancelled with `parent`. */
  async replace(value: string, wait: (milliseconds: number, signal: AbortSignal) => Promise<void>, parent: AbortSignal): Promise<void> {
    const controller = new AbortController(); const stop = () => controller.abort();
    parent.addEventListener("abort", stop, { once: true });
    try {
      await Promise.race([
        this.write(value, controller.signal).catch(() => { throw new HelperError("transport", "OpenCode 2 could not replace GOAT's instructions"); }),
        wait(GOAT_ENTRY_WITHDRAW_MS, controller.signal).then(() => { throw new HelperError("transport", "OpenCode 2 did not replace GOAT's instructions within 10 s"); }),
      ]);
    } finally { parent.removeEventListener("abort", stop); controller.abort(); }
  }
}
