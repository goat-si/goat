/**
 * Tracks open native Slack streams (`chat.startStream` … `chat.stopStream`) per connection so the
 * helper knows Slack's 10-minute stream lifetime and the stream's content mode (markdown text or
 * chunks, which Slack does not let one stream mix).
 */
import type { SlackClock } from "./types.ts";
import { SLACK_STREAM_MAX_LIFETIME_MS } from "./agentApi.ts";

export type SlackStreamMode = "markdown" | "chunks";

interface OpenStream {
  readonly startedAtMs: number;
  mode: SlackStreamMode | undefined;
}

export type SlackStreamCheck =
  | { readonly state: "unknown" }
  | { readonly state: "open"; readonly expiresAtMs: number }
  | { readonly state: "expired"; readonly expiresAtMs: number }
  | { readonly state: "mode_mismatch"; readonly mode: SlackStreamMode };

const DEFAULT_MAX_OPEN_STREAMS = 256;

export class SlackStreamRegistry {
  private readonly clock: SlackClock;
  private readonly lifetimeMs: number;
  private readonly maxEntries: number;
  private readonly streams = new Map<string, OpenStream>();

  constructor(
    clock: SlackClock,
    lifetimeMs = SLACK_STREAM_MAX_LIFETIME_MS,
    maxEntries = DEFAULT_MAX_OPEN_STREAMS,
  ) {
    this.clock = clock;
    this.lifetimeMs = lifetimeMs;
    this.maxEntries = Math.max(1, maxEntries);
  }

  /** Records a started stream; returns when Slack will have closed it. */
  open(channel: string, ts: string, mode: SlackStreamMode | undefined): number {
    const startedAtMs = this.clock.now();
    this.prune(startedAtMs);
    this.streams.set(key(channel, ts), { startedAtMs, mode });
    while (this.streams.size > this.maxEntries) {
      const oldest = this.streams.keys().next().value;
      if (oldest === undefined) break;
      this.streams.delete(oldest);
    }
    return startedAtMs + this.lifetimeMs;
  }

  /**
   * Checks an append before it is sent; changes nothing. A stream this helper did not start (a
   * restart in between) is `unknown` and left to Slack to judge.
   */
  check(channel: string, ts: string, mode: SlackStreamMode): SlackStreamCheck {
    const entry = this.streams.get(key(channel, ts));
    if (entry === undefined) return { state: "unknown" };
    const expiresAtMs = entry.startedAtMs + this.lifetimeMs;
    if (this.clock.now() >= expiresAtMs) return { state: "expired", expiresAtMs };
    if (entry.mode !== undefined && entry.mode !== mode) {
      return { state: "mode_mismatch", mode: entry.mode };
    }
    return { state: "open", expiresAtMs };
  }

  /** Records the content mode once Slack accepted an append in it. */
  commitMode(channel: string, ts: string, mode: SlackStreamMode): void {
    const entry = this.streams.get(key(channel, ts));
    if (entry !== undefined && entry.mode === undefined) entry.mode = mode;
  }

  /** Whether a stream this helper started has outlived Slack's limit (false when unknown). */
  isExpired(channel: string, ts: string): boolean {
    const entry = this.streams.get(key(channel, ts));
    return entry !== undefined && this.clock.now() >= entry.startedAtMs + this.lifetimeMs;
  }

  /** Forgets a stream once Slack stopped it; reports whether it had outlived Slack's limit. */
  close(channel: string, ts: string): { readonly known: boolean; readonly expired: boolean } {
    const k = key(channel, ts);
    const entry = this.streams.get(k);
    if (entry === undefined) return { known: false, expired: false };
    this.streams.delete(k);
    return { known: true, expired: this.clock.now() >= entry.startedAtMs + this.lifetimeMs };
  }

  size(): number {
    return this.streams.size;
  }

  private prune(nowMs: number): void {
    for (const [k, entry] of this.streams) {
      // Keep expired entries one extra lifetime so a late append still hears "expired".
      if (nowMs >= entry.startedAtMs + 2 * this.lifetimeMs) this.streams.delete(k);
    }
  }
}

function key(channel: string, ts: string): string {
  return channel + ":" + ts;
}
