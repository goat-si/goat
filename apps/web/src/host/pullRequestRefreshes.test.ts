// Pull request refresh epochs (C-3b): the threadPrTracking gate, a bump per changed epoch, refusal, reconnect and the
// last unwatch, on the controller and through HostClient's frame routing.
import { describe, expect, it } from "vitest";
import type { HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "./client.ts";
import { HostStatusFeed } from "./hostStatus.ts";
import { memoryStorage } from "./outbox.ts";
import { PullRequestRefreshesFeedController, type PullRequestRefreshesFeed } from "./pullRequestRefreshes.ts";
import type { ClientFrame } from "./wire.ts";
import type { ConnectionState, Transport } from "./transport.ts";

const status = (subId: string, threadPrTracking?: boolean): HostFrame =>
  ({ type: "host_status", subId, ...(threadPrTracking !== undefined ? { threadPrTracking } : {}) }) as HostFrame;
const refreshes = (subId: string, epoch: number): HostFrame => ({ type: "pull_request_refreshes", subId, epoch });

function setup() {
  const sent: ClientFrame[] = [];
  let n = 0;
  const next = (p: string) => `${p}-${++n}`;
  const statusFeed = new HostStatusFeed((f) => sent.push(f), () => next("status"));
  const feed = new PullRequestRefreshesFeedController((f) => sent.push(f), next, statusFeed);
  const open = () => { statusFeed.onOpen(); feed.onOpen(); };
  const close = () => { statusFeed.onClosed(); feed.onClosed(); };
  const onFrame = (f: HostFrame) => statusFeed.onFrame(f) || feed.onFrame(f);
  const subOf = (type: ClientFrame["type"]) => (sent.filter((f) => f.type === type).at(-1) as { subId: string } | undefined)?.subId;
  const seen: PullRequestRefreshesFeed[] = [];
  const stop = feed.watch((f) => seen.push(f));
  return { sent, feed, open, close, onFrame, subOf, seen, stop, last: () => seen.at(-1)! };
}

describe("PullRequestRefreshesFeedController", () => {
  it("subscribes only once host_status advertises threadPrTracking", () => {
    const h = setup();
    h.open();
    h.onFrame(status(h.subOf("subscribe_host_status")!));
    expect(h.sent.map((f) => f.type)).toEqual(["subscribe_host_status"]);
    expect(h.last()).toMatchObject({ known: true, live: false });
    h.onFrame(status(h.subOf("subscribe_host_status")!, true));
    expect(h.sent.map((f) => f.type)).toEqual(["subscribe_host_status", "subscribe_pull_request_refreshes"]);
    // A repeated status sends nothing more.
    h.onFrame(status(h.subOf("subscribe_host_status")!, true));
    expect(h.sent.filter((f) => f.type === "subscribe_pull_request_refreshes")).toHaveLength(1);
  });

  it("moves the revision once per changed epoch, never for the first or a repeated one", () => {
    const h = setup();
    h.open();
    h.onFrame(status(h.subOf("subscribe_host_status")!, true));
    const sub = h.subOf("subscribe_pull_request_refreshes")!;
    expect(h.onFrame(refreshes(sub, 4))).toBe(true);
    expect(h.last()).toMatchObject({ live: true, epoch: 4, revision: 0 });
    const count = h.seen.length;
    h.onFrame(refreshes(sub, 4));
    expect(h.seen).toHaveLength(count);
    h.onFrame(refreshes(sub, 5));
    h.onFrame(refreshes(sub, 6));
    expect(h.last()).toMatchObject({ epoch: 6, revision: 2 });
    // Another subscription's frame is not this feed's.
    expect(h.feed.onFrame(refreshes("pr-other", 9))).toBe(false);
  });

  it("keeps the epoch across a reconnect: the same epoch is no refresh, a restarted host's is", () => {
    const h = setup();
    h.open();
    h.onFrame(status(h.subOf("subscribe_host_status")!, true));
    h.onFrame(refreshes(h.subOf("subscribe_pull_request_refreshes")!, 3));
    h.close();
    expect(h.last()).toMatchObject({ live: false, epoch: 3, revision: 0 });
    h.open();
    h.onFrame(status(h.subOf("subscribe_host_status")!, true));
    const subs = h.sent.filter((f) => f.type === "subscribe_pull_request_refreshes");
    expect(subs).toHaveLength(2);
    const sub = h.subOf("subscribe_pull_request_refreshes")!;
    // A frame from the old subscription is ignored.
    expect(h.feed.onFrame(refreshes((subs[0] as { subId: string }).subId, 8))).toBe(false);
    h.onFrame(refreshes(sub, 3));
    expect(h.last()).toMatchObject({ live: true, epoch: 3, revision: 0 });
    h.onFrame(refreshes(sub, 0));
    expect(h.last()).toMatchObject({ epoch: 0, revision: 1 });
  });

  it("shows a refusal and stops when the host stops advertising the feed", () => {
    const h = setup();
    h.open();
    h.onFrame(status(h.subOf("subscribe_host_status")!, true));
    const sub = h.subOf("subscribe_pull_request_refreshes")!;
    h.onFrame({ type: "error", subId: sub, code: "not_available", message: "no forge" } as HostFrame);
    expect(h.last()).toMatchObject({ live: false, unavailable: "no forge" });
    expect(h.feed.onFrame(refreshes(sub, 1))).toBe(false);

    const g = setup();
    g.open();
    g.onFrame(status(g.subOf("subscribe_host_status")!, true));
    const gsub = g.subOf("subscribe_pull_request_refreshes")!;
    g.onFrame(status(g.subOf("subscribe_host_status")!, false));
    expect(g.sent.at(-1)).toEqual({ type: "unsubscribe", subId: gsub });
    expect(g.last()).toMatchObject({ known: true, live: false });
  });

  it("unsubscribes with the last watcher and starts fresh for the next", () => {
    const h = setup();
    h.open();
    h.onFrame(status(h.subOf("subscribe_host_status")!, true));
    const sub = h.subOf("subscribe_pull_request_refreshes")!;
    h.onFrame(refreshes(sub, 2));
    const seen2: PullRequestRefreshesFeed[] = [];
    const stop2 = h.feed.watch((f) => seen2.push(f));
    expect(seen2).toEqual([h.last()]);
    h.stop();
    expect(h.sent.some((f) => f.type === "unsubscribe" && f.subId === sub)).toBe(false);
    stop2();
    expect(h.sent.some((f) => f.type === "unsubscribe" && f.subId === sub)).toBe(true);
    expect(h.feed.onFrame(refreshes(sub, 3))).toBe(false);
  });
});

describe("HostClient.watchPullRequestRefreshes", () => {
  it("routes pull_request_refreshes frames from the transport to watchers", () => {
    const sent: ClientFrame[] = [];
    const hooks: { onFrame: ((frame: HostFrame) => void) | null; onState: ((state: ConnectionState) => void) | null } = { onFrame: null, onState: null };
    const transport: Transport = {
      state: "closed",
      send(frame) { sent.push(frame); },
      onFrame(cb) { hooks.onFrame = cb; return () => { hooks.onFrame = null; }; },
      onState(cb) { hooks.onState = cb; return () => { hooks.onState = null; }; },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    try {
      const feeds: PullRequestRefreshesFeed[] = [];
      const stop = client.watchPullRequestRefreshes((f) => feeds.push(f));
      hooks.onState?.("open");
      const statusSub = sent.find((f) => f.type === "subscribe_host_status") as { subId: string };
      hooks.onFrame?.(status(statusSub.subId, true));
      const sub = sent.find((f) => f.type === "subscribe_pull_request_refreshes") as { subId: string } | undefined;
      expect(sub).toBeDefined();
      hooks.onFrame?.(refreshes(sub!.subId, 10));
      hooks.onFrame?.(refreshes(sub!.subId, 11));
      expect(feeds.at(-1)).toMatchObject({ live: true, epoch: 11, revision: 1 });
      stop();
      expect(sent.at(-1)).toEqual({ type: "unsubscribe", subId: sub!.subId });
    } finally {
      client.close();
    }
  });
});
