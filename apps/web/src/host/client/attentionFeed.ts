// The host's bot attention stream (subscribe_attention -> attention; docs/structure/71 I-2, host ws/feeds_status.rs
// attention): one subscription however many watchers, renewed on reconnect from the newest sequence this client has
// seen (afterSequence), so a reconnect never replays an event the watchers already got. Only a subscription without a
// cursor (the first one, or one before any event arrived) replays the host's kept history; its batches say so
// (replay), and the watcher decides what of that history is new (Mobile keeps the same cursor rule:
// apps/mobile/src/features/agent-awareness/goatBotLocalAlerts.ts). A refusal (not_available on a host without the
// feed, store_error when its event file cannot be read) is published as not served and retried on the next connection.
import type { AttentionGap, ChannelAttentionEvent, ClientFrame, HostFrame } from "@goat2/contracts-rs";

/** Events per attention page (goat2-host-ports bot::alerts PAGE_SIZE): a cursorless subscription's backlog arrives as
 * full pages back to back, so its first shorter frame ends the replay. */
export const ATTENTION_PAGE_SIZE = 50;

export interface AttentionBatch {
  /** New events, oldest first. */
  readonly events: ReadonlyArray<ChannelAttentionEvent>;
  /** Events the host lost before this client got them (C5-22); they never arrive. */
  readonly gap: AttentionGap | null;
  /** The subscription started without a cursor, so these events may be history from before the client started. */
  readonly replay: boolean;
  /** A frame shorter than a full page: the host has sent everything it kept up to now (a catch-up burst ended). */
  readonly caughtUp: boolean;
}

export interface AttentionWatcher {
  readonly events: (batch: AttentionBatch) => void;
  /** Whether the host serves the feed: true once subscribed, false after a refusal (until the next connection). */
  readonly served?: (served: boolean) => void;
}

export class AttentionFeedController {
  private readonly watchers = new Set<AttentionWatcher>();
  private subId: string | null = null;
  private open = false;
  /** The newest sequence delivered (or skipped past a gap); null until the first event. */
  private after: number | null = null;
  /** The current subscription was sent without afterSequence and its backlog has not ended yet. */
  private replay = false;
  private served: boolean | null = null;
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: (prefix: string) => string;

  constructor(send: (frame: ClientFrame) => void, nextSubId: (prefix: string) => string) {
    this.send = send;
    this.nextSubId = nextSubId;
  }

  watch(watcher: AttentionWatcher): () => void {
    this.watchers.add(watcher);
    if (this.served !== null) watcher.served?.(this.served);
    if (this.watchers.size === 1 && this.open && this.subId === null) this.subscribe();
    return () => {
      this.watchers.delete(watcher);
      if (this.watchers.size > 0) return;
      this.unsubscribe();
      // A later first watcher starts over: what it has not seen is its own replay to judge.
      this.after = null;
      this.served = null;
    };
  }

  onOpen() {
    this.open = true;
    this.subId = null;
    if (this.watchers.size > 0) this.subscribe();
  }

  onClosed() {
    this.open = false;
    this.subId = null;
  }

  /** True when the frame belonged to this feed's subscription. */
  onFrame(frame: HostFrame): boolean {
    if (this.subId === null || !("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "attention") {
      const events = Array.isArray(frame.events)
        ? frame.events.filter((e) => Number.isSafeInteger(e.sequence) && (this.after === null || e.sequence > this.after))
        : [];
      const gap = frame.gap ?? null;
      const replay = this.replay;
      const caughtUp = !Array.isArray(frame.events) || frame.events.length < ATTENTION_PAGE_SIZE;
      if (replay && caughtUp) this.replay = false;
      let newest = this.after;
      for (const e of events) if (newest === null || e.sequence > newest) newest = e.sequence;
      if (gap !== null && Number.isSafeInteger(gap.to) && (newest === null || gap.to > newest)) newest = gap.to;
      this.after = newest;
      if (events.length === 0 && gap === null) return true;
      const batch: AttentionBatch = { events, gap, replay, caughtUp };
      for (const w of [...this.watchers]) if (this.watchers.has(w)) w.events(batch);
      return true;
    }
    if (frame.type === "error") {
      this.subId = null;
      this.publishServed(false);
    }
    return true;
  }

  private subscribe() {
    this.subId = this.nextSubId("attention");
    this.replay = this.after === null;
    this.send(
      this.after === null
        ? { type: "subscribe_attention", subId: this.subId }
        : { type: "subscribe_attention", subId: this.subId, afterSequence: this.after },
    );
    this.publishServed(true);
  }

  private unsubscribe() {
    if (this.subId !== null && this.open) this.send({ type: "unsubscribe", subId: this.subId });
    this.subId = null;
  }

  private publishServed(served: boolean) {
    if (this.served === served) return;
    this.served = served;
    for (const w of [...this.watchers]) w.served?.(served);
  }
}
