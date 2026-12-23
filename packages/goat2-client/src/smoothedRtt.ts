// Smoothed round trip of a host connection, fed by client_ping / client_pong (capability client-ping/1).

/** The host answers client_ping (crates/goat2-contracts/src/connection_caps.rs). */
export const CLIENT_PING_CAP = "client-ping/1" as const;

/** Ping ids kept while they wait for their answer; an older one is forgotten. */
const MAX_WAITING = 8;

export const WAKE_PROBE_MIN_MS = 1_000;
export const WAKE_PROBE_MAX_MS = 3_000;
/** The round trip assumed before the first sample. */
const UNKNOWN_RTT_MS = 250;

/** How long an active probe waits: four round trips, between one and three seconds. */
export function wakeProbeTimeoutMs(srttMs: number | null): number {
  return Math.min(WAKE_PROBE_MAX_MS, Math.max(WAKE_PROBE_MIN_MS, Math.round(4 * (srttMs ?? UNKNOWN_RTT_MS))));
}

export class SmoothedRtt {
  private srtt: number | null = null;
  private nextId = 1;
  private readonly waiting = new Map<number, number>();

  /** Smoothed round trip (ms), or null before the first sample. */
  get ms(): number | null {
    return this.srtt;
  }

  /** The id for a ping sent now. */
  sent(nowMs: number): number {
    const id = this.nextId;
    this.nextId = id === 0xffff_ffff ? 1 : id + 1;
    this.waiting.set(id, nowMs);
    if (this.waiting.size > MAX_WAITING) {
      const oldest = this.waiting.keys().next().value;
      if (oldest !== undefined) this.waiting.delete(oldest);
    }
    return id;
  }

  /** A pong arrived: the sample (ms), or null for an id that is not waiting. */
  answered(id: number, nowMs: number): number | null {
    const sentAt = this.waiting.get(id);
    if (sentAt === undefined) return null;
    this.waiting.delete(id);
    const sample = Math.max(1, nowMs - sentAt);
    this.srtt = this.srtt === null ? sample : 0.875 * this.srtt + 0.125 * sample;
    return sample;
  }

  /** The connection ended: its pings are never answered. The estimate stays until the next sample. */
  connectionLost(): void {
    this.waiting.clear();
  }

  /** Another host: nothing learned so far applies. */
  reset(): void {
    this.waiting.clear();
    this.srtt = null;
  }
}
