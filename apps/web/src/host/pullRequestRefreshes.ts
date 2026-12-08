// Pull request refresh epochs (subscribe_pull_request_refreshes -> pull_request_refreshes, C-3b): the host bumps one
// epoch whenever its linked pull request data may have changed (a refresh after a turn, a PR action, a background poll),
// and a view holding pull request reads reads them again when the feed's revision moves (v1 client-runtime
// prMethods.ts hostRefreshes). One subscription however many views watch, renewed on reconnect; sent only while
// host_status says the host tracks thread pull requests (threadPrTracking), so a host without them never sees it.
import type { HostFrame } from "@goat2/contracts-rs";
import type { HostStatus, HostStatusEvent } from "./hostStatus.ts";
import type { ClientFrame } from "./wire.ts";

type HostStatusSource = {
  watch(cb: (status: HostStatus | null, event: HostStatusEvent) => void): () => void;
};

export interface PullRequestRefreshesFeed {
  /** host_status has answered: until then whether the host serves the feed is unknown. */
  readonly known: boolean;
  /** The host advertises the feed (host_status.threadPrTracking) and has not refused it. */
  readonly live: boolean;
  /** The host's latest epoch, null until its first frame (kept across a reconnect). */
  readonly epoch: number | null;
  /** Moves by one each time the host's epoch changes after the first one a view saw: read again when it moves. */
  readonly revision: number;
  /** The host refused the feed (its reason). */
  readonly unavailable: string | null;
}

const EMPTY: PullRequestRefreshesFeed = { known: false, live: false, epoch: null, revision: 0, unavailable: null };

export class PullRequestRefreshesFeedController {
  private feed: PullRequestRefreshesFeed = EMPTY;
  private readonly watchers = new Set<(feed: PullRequestRefreshesFeed) => void>();
  private subId: string | null = null;
  private open = false;
  private served = false;
  private stopStatusFeed: (() => void) | null = null;
  private readonly send: (frame: ClientFrame) => void;
  private readonly nextSubId: (prefix: string) => string;
  private readonly statusFeed: HostStatusSource;

  constructor(send: (frame: ClientFrame) => void, nextSubId: (prefix: string) => string, statusFeed: HostStatusSource) {
    this.send = send;
    this.nextSubId = nextSubId;
    this.statusFeed = statusFeed;
  }

  watch(cb: (feed: PullRequestRefreshesFeed) => void): () => void {
    const first = this.watchers.size === 0;
    if (first) {
      // Attached before `cb` joins, so the status feed's replay settles the feed once before `cb(this.feed)`.
      this.stopStatusFeed = this.statusFeed.watch((status, event) => {
        if (status !== null) this.onServed(status.threadPrTracking === true);
        else if (event === "error") this.onServed(false);
      });
    }
    this.watchers.add(cb);
    cb(this.feed);
    return () => {
      if (!this.watchers.delete(cb) || this.watchers.size > 0) return;
      this.stopStatusFeed?.();
      this.stopStatusFeed = null;
      if (this.open && this.subId !== null) this.send({ type: "unsubscribe", subId: this.subId });
      this.subId = null;
      this.served = false;
      this.feed = EMPTY;
    };
  }

  onOpen() {
    this.open = true;
    this.subId = null;
    // The host status feed answers again on this connection and onServed subscribes then.
    this.served = false;
  }

  onClosed() {
    this.open = false;
    this.subId = null;
    this.served = false;
    if (this.feed.live) this.publish({ ...this.feed, live: false });
  }

  /** True when the frame was this feed's. */
  onFrame(frame: HostFrame): boolean {
    if (this.subId === null || !("subId" in frame) || frame.subId !== this.subId) return false;
    if (frame.type === "pull_request_refreshes") {
      const { epoch } = frame;
      if (epoch === this.feed.epoch) return true;
      // The first epoch only says where the host is; each later change (a restarted host starts again lower) is a refresh.
      const revision = this.feed.epoch === null ? this.feed.revision : this.feed.revision + 1;
      this.publish({ ...this.feed, live: true, epoch, revision, unavailable: null });
    } else if (frame.type === "error") {
      this.subId = null;
      this.publish({ ...this.feed, live: false, unavailable: frame.message || frame.code });
    }
    return true;
  }

  private onServed(served: boolean) {
    const known = this.feed.known;
    if (served === this.served && known) return;
    this.served = served;
    // Only called while someone watches: the status feed is attached from the first watch to the last unwatch.
    if (served && this.subId === null && this.open) {
      this.subId = this.nextSubId("pr-refreshes");
      this.send({ type: "subscribe_pull_request_refreshes", subId: this.subId });
    } else if (!served && this.subId !== null) {
      if (this.open) this.send({ type: "unsubscribe", subId: this.subId });
      this.subId = null;
    }
    this.publish(served ? { ...this.feed, known: true, live: true, unavailable: null } : { ...this.feed, known: true, live: false, unavailable: null });
  }

  private publish(feed: PullRequestRefreshesFeed) {
    this.feed = feed;
    for (const cb of this.watchers) cb(feed);
  }
}
