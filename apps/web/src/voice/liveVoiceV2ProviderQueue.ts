// Provider events of the OpenAI route on their way to the host over a Live v2 session (liveVoiceV2.ts).
import type { LiveV2ProviderEvent } from "@goat2/contracts-rs";
import { encodeLiveV2ClientFrame, type LiveV2Channel } from "./liveVoiceV2.ts";

const MAX_QUEUED_PROVIDER_EVENTS = 64;

interface QueuedProviderEvent {
  readonly event: LiveV2ProviderEvent;
  readonly settled: ((delivered: boolean) => void) | undefined;
}

/** Whether any session's frame could carry this event: its size with the smallest possible envelope. */
function fitsLiveV2ClientFrame(event: LiveV2ProviderEvent): boolean {
  return encodeLiveV2ClientFrame({ kind: "provider_event", sessionId: "s", epoch: "e", scopeRevision: 0, clientEventId: "c", args: event }) !== null;
}

/**
 * Provider events of the OpenAI route on their way to the host. The provider's channel can open before the
 * host's event socket does; events wait here (bounded) instead of being lost, and go out in order once it opens.
 * Waiting is not delivery: settled reports, exactly once, whether the host's socket took the event (true) or the
 * event was lost (false: too large, the queue is full, or the session ended first).
 */
export class LiveV2ProviderQueue {
  readonly #waiting: QueuedProviderEvent[] = [];

  /** Sends now, or keeps the event for the socket. False when it could be neither sent nor kept. */
  send(channel: LiveV2Channel | null, event: LiveV2ProviderEvent, settled?: (delivered: boolean) => void): boolean {
    if (channel) {
      // Order is the host's record: nothing overtakes an event that still waits.
      this.flush(channel);
      if (this.#waiting.length === 0) {
        const result = channel.deliver("provider_event", event, settled);
        if (result === "held") return true;
        if (result !== "closed") {
          settled?.(result === "sent");
          return result === "sent";
        }
      }
    }
    // An event no socket can carry is refused here; kept, it would hold back every event behind it.
    if (channel?.terminal || this.#waiting.length >= MAX_QUEUED_PROVIDER_EVENTS || !fitsLiveV2ClientFrame(event)) {
      settled?.(false);
      return false;
    }
    this.#waiting.push({ event, settled });
    return true;
  }

  /** Sends what waits, in order. An event this session cannot carry is dropped (and reported), never retried. */
  flush(channel: LiveV2Channel): void {
    while (this.#waiting.length > 0) {
      const next = this.#waiting[0];
      if (next === undefined) return;
      const result = channel.deliver("provider_event", next.event, next.settled);
      // The socket is not open: the events keep waiting until it is, or until the session ends (clear).
      if (result === "closed") return;
      this.#waiting.shift();
      if (result !== "held") next.settled?.(result === "sent");
    }
  }

  /** The session ended: whatever still waits was never delivered. */
  clear(): void {
    for (const lost of this.#waiting.splice(0)) lost.settled?.(false);
  }
}
