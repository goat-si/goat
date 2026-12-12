// Diff reads (vcs_commits, vcs_diff, vcs_patch, vcs_diff_file_contents) share one budget on the host:
// VCS_READS_IN_FLIGHT per connection (crates/goat2-host-ws/src/ws/outgoing.rs) and PEER_VCS_READS for every peer of
// a machine together (crates/goat2-host-core/src/ws/remote_panel/mod.rs). A read past it is refused `busy`, which
// the Diff surface showed as a hard error (#5672). Every read goes through one gate per client and asks again later.
import type { TimerPort } from "./ports.ts";

/** Diff reads one client keeps in flight: the host's per-connection VCS_READS_IN_FLIGHT. */
export const VCS_READS_IN_FLIGHT = 4;
/** The waits before each new attempt of a read the host refused as busy; still refused after the last, it fails. */
export const VCS_BUSY_RETRY_DELAYS_MS: readonly number[] = [100, 250, 500, 1000, 2000];

/** The host refused a diff read only because too many were in flight (error code `busy`): asking again later succeeds. */
export class VcsBusyError extends Error {
  readonly code = "busy";
}

/** First come, first served: at most `limit` reads run at once, the rest wait their turn. */
export class VcsReadGate {
  private readonly limit: number;
  private active = 0;
  private readonly waiting: Array<() => void> = [];

  constructor(limit = VCS_READS_IN_FLIGHT) {
    this.limit = limit;
  }

  async run<T>(read: () => Promise<T>): Promise<T> {
    // A finished read hands its slot straight to the next waiter, so `active` only counts down when none waits.
    if (this.active < this.limit) this.active++;
    else await new Promise<void>((resolve) => this.waiting.push(resolve));
    try {
      return await read();
    } finally {
      const next = this.waiting.shift();
      if (next) next();
      else this.active--;
    }
  }
}

/** Runs `read` through `gate`, waiting out of the gate and asking again while the host answers busy. Any other
 * failure (a real error, a closed connection, a timeout) fails at once. */
export async function readWithBusyRetry<T>(gate: VcsReadGate, timers: TimerPort, read: () => Promise<T>): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    try {
      return await gate.run(read);
    } catch (error) {
      const delay = VCS_BUSY_RETRY_DELAYS_MS[attempt];
      if (!(error instanceof VcsBusyError) || delay === undefined) throw error;
      await new Promise<void>((resolve) => timers.setTimeout(resolve, delay));
    }
  }
}
