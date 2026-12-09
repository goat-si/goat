// PullRequestRefreshesFeedController: the threadPrTracking gate, a revision per changed epoch, refusal, reconnect
// and the last unwatch.
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { HostStatusFeed, type HostStatus } from "./hostStatus.ts";
import { PullRequestRefreshesFeedController, type PullRequestRefreshesFeed } from "./pullRequestRefreshes.ts";

function setup() {
  const sent: ClientFrame[] = [];
  let n = 0;
  const send = (frame: ClientFrame) => void sent.push(frame);
  const status = new HostStatusFeed(send, () => `hs-${++n}`);
  const controller = new PullRequestRefreshesFeedController(send, (prefix) => `${prefix}-${++n}`, status);
  const seen: PullRequestRefreshesFeed[] = [];
  const open = () => { status.onOpen(); controller.onOpen(); };
  const route = (frame: HostFrame) => status.onFrame(frame) || controller.onFrame(frame);
  return { sent, status, controller, seen, open, route, watch: () => controller.watch((f) => void seen.push(f)) };
}
const hostStatus = (subId: string, threadPrTracking?: boolean) =>
  ({ type: "host_status", subId, ...(threadPrTracking === undefined ? {} : { threadPrTracking }) }) as unknown as HostStatus;
const refreshes = (subId: string, epoch: number) => ({ type: "pull_request_refreshes", subId, epoch }) as HostFrame;
const lastSub = (sent: ClientFrame[]) => (sent.at(-1) as { subId: string }).subId;

describe("PullRequestRefreshesFeedController", () => {
  it("stays unknown until host_status answers and never subscribes without threadPrTracking", () => {
    const t = setup();
    t.watch();
    expect(t.seen.at(-1)).toEqual({ known: false, live: false, epoch: null, revision: 0, unavailable: null });
    t.open();
    t.route(hostStatus(lastSub(t.sent)));
    expect(t.seen.at(-1)).toMatchObject({ known: true, live: false });
    expect(t.sent.map((f) => f.type)).toEqual(["subscribe_host_status"]);
  });

  it("subscribes when served and moves the revision once per changed epoch after the first", () => {
    const t = setup();
    t.watch();
    t.open();
    t.route(hostStatus(lastSub(t.sent), true));
    expect(t.sent.at(-1)).toMatchObject({ type: "subscribe_pull_request_refreshes" });
    const sub = lastSub(t.sent);
    expect(sub.startsWith("pr-refreshes-")).toBe(true);
    expect(t.route(refreshes(sub, 7))).toBe(true);
    expect(t.seen.at(-1)).toEqual({ known: true, live: true, epoch: 7, revision: 0, unavailable: null });
    const count = t.seen.length;
    t.route(refreshes(sub, 7));
    expect(t.seen).toHaveLength(count);
    t.route(refreshes(sub, 8));
    expect(t.seen.at(-1)).toMatchObject({ epoch: 8, revision: 1 });
    t.route(refreshes(sub, 1));
    expect(t.seen.at(-1)).toMatchObject({ epoch: 1, revision: 2 });
    expect(t.controller.onFrame(refreshes("other", 9))).toBe(false);
  });

  it("records a refusal and stops routing its frames", () => {
    const t = setup();
    t.watch();
    t.open();
    t.route(hostStatus(lastSub(t.sent), true));
    const sub = lastSub(t.sent);
    t.route({ type: "error", subId: sub, code: "forbidden", message: "no pull requests here" } as unknown as HostFrame);
    expect(t.seen.at(-1)).toMatchObject({ live: false, unavailable: "no pull requests here" });
    expect(t.controller.onFrame(refreshes(sub, 3))).toBe(false);
  });

  it("goes offline on close and subscribes again on reconnect, keeping the epoch", () => {
    const t = setup();
    t.watch();
    t.open();
    t.route(hostStatus(lastSub(t.sent), true));
    t.route(refreshes(lastSub(t.sent), 4));
    t.status.onClosed();
    t.controller.onClosed();
    expect(t.seen.at(-1)).toMatchObject({ live: false, epoch: 4 });
    t.open();
    t.route(hostStatus(lastSub(t.sent), true));
    const sub = lastSub(t.sent);
    expect(t.sent.at(-1)).toMatchObject({ type: "subscribe_pull_request_refreshes" });
    t.route(refreshes(sub, 4));
    expect(t.seen.at(-1)).toMatchObject({ live: true, epoch: 4, revision: 0 });
    t.route(refreshes(sub, 5));
    expect(t.seen.at(-1)).toMatchObject({ revision: 1 });
  });

  it("unsubscribes when the host stops serving the feed or the status feed errors", () => {
    const t = setup();
    t.watch();
    t.open();
    const statusSub = lastSub(t.sent);
    t.route(hostStatus(statusSub, true));
    const sub = lastSub(t.sent);
    t.route(hostStatus(statusSub, false));
    expect(t.sent.at(-1)).toEqual({ type: "unsubscribe", subId: sub });
    expect(t.seen.at(-1)).toMatchObject({ known: true, live: false });
    t.route(hostStatus(statusSub, true));
    const again = lastSub(t.sent);
    t.route({ type: "error", subId: statusSub, code: "forbidden", message: "" } as unknown as HostFrame);
    expect(t.sent.at(-1)).toEqual({ type: "unsubscribe", subId: again });
  });

  it("drops the subscription and the status watch with the last watcher", () => {
    const t = setup();
    const stopA = t.watch();
    const stopB = t.controller.watch(() => {});
    t.open();
    t.route(hostStatus(lastSub(t.sent), true));
    const sub = lastSub(t.sent);
    t.route(refreshes(sub, 2));
    stopA();
    expect(t.sent.at(-1)).toMatchObject({ type: "subscribe_pull_request_refreshes" });
    stopB();
    const types = t.sent.slice(-2);
    expect(types).toContainEqual({ type: "unsubscribe", subId: sub });
    const replay: PullRequestRefreshesFeed[] = [];
    // A fresh watch replays from scratch: the epoch is gone; the status feed's replay settles it as unknown.
    t.controller.watch((f) => void replay.push(f));
    expect(replay[0]).toMatchObject({ epoch: null, revision: 0 });
  });
});
