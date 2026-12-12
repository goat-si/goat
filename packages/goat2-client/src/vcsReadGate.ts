// Diff reads (vcs_commits, vcs_diff, vcs_patch, vcs_diff_file_contents) have a budget on each machine that serves them:
// this host allows VCS_READS_IN_FLIGHT per connection (crates/goat2-host-ws/src/ws/outgoing.rs), and a peer machine
// allows PEER_VCS_READS for all of its viewers together (crates/goat2-host-core/src/ws/remote_panel/mod.rs); reads for a
// peer are forwarded outside this host's per-connection budget. A read past a budget is refused `busy`, which the Diff
// surface showed as a hard error (#5672). Each machine's reads go through their own gate and are asked again later.
import type { TimerPort } from "./ports.ts";

/** Diff reads one client keeps in flight per machine: the host's per-connection VCS_READS_IN_FLIGHT. */
export const VCS_READS_IN_FLIGHT = 4;
/** The waits before each new attempt of a read the host refused as busy; still refused after the last, it fails. Callers
 * with a longer patience (checkpointRollback.ts) wait again on top of these. */
export const VCS_BUSY_RETRY_DELAYS_MS: readonly number[] = [100, 250, 500, 1000];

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

/** One gate per machine that serves the reads (`""` for this host), made on first use. */
export class VcsReadGates {
  private readonly gates = new Map<string, VcsReadGate>();

  for(machineNodeId: string | undefined): VcsReadGate {
    const key = machineNodeId ?? "";
    let gate = this.gates.get(key);
    if (!gate) {
      gate = new VcsReadGate();
      this.gates.set(key, gate);
    }
    return gate;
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
