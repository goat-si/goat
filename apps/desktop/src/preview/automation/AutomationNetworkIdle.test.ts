import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createNetworkIdleTracker, NETWORK_QUIET_MS } from "./AutomationNetworkIdle.ts";

const main = "main-frame";
const navigated = (loaderId = "l1", url = "https://app.test/") => ["Page.frameNavigated", { frame: { id: main, loaderId, url } }] as const;
const sent = (requestId: string, over: Record<string, unknown> = {}) =>
  ["Network.requestWillBeSent", { requestId, frameId: main, loaderId: "l1", type: "Fetch", request: { url: "https://app.test/data" }, ...over }] as const;

describe("network idle tracker", () => {
  it("is quiet only half a second after the last request ended", () => {
    const idle = createNetworkIdleTracker(0, true);
    idle.feed(...navigated(), 0);
    idle.feed(...sent("r1"), 100);
    assert.equal(idle.state(5_000), "busy");
    idle.feed("Network.loadingFinished", { requestId: "r1" }, 5_000);
    assert.equal(idle.state(5_000 + NETWORK_QUIET_MS - 1), "busy");
    assert.equal(idle.state(5_000 + NETWORK_QUIET_MS), "quiet");
    idle.feed(...sent("r2"), 6_000);
    idle.feed("Network.loadingFailed", { requestId: "r2" }, 6_100);
    assert.equal(idle.state(6_600), "quiet");
  });

  it("counts the main frame and the page's origin, not streams, workers or other sites' frames", () => {
    const idle = createNetworkIdleTracker(0, true);
    idle.feed(...navigated(), 0);
    idle.feed(...sent("stream", { type: "EventSource" }), 0);
    idle.feed(...sent("worker", { frameId: undefined }), 0);
    idle.feed(...sent("ad", { frameId: "ad-frame", request: { url: "https://ads.test/x" } }), 0);
    idle.feed(...sent("data", { request: { url: "data:text/plain,x" } }), 0);
    assert.equal(idle.state(1_000), "quiet");
    idle.feed(...sent("own", { frameId: "child", request: { url: "https://app.test/child" } }), 1_000);
    assert.equal(idle.state(9_000), "busy");
    idle.feed("Page.frameDetached", { frameId: "child", reason: "swap" }, 9_000);
    assert.equal(idle.state(9_000), "quiet");
  });

  it("drops the requests of the previous document", () => {
    const idle = createNetworkIdleTracker(0, true);
    idle.feed(...navigated(), 0);
    idle.feed(...sent("old"), 0);
    idle.feed(...sent("new", { loaderId: "l2" }), 900);
    idle.feed(...navigated("l2"), 1_000);
    assert.equal(idle.state(2_000), "busy", "the new document's own request is still open");
    idle.feed("Network.loadingFinished", { requestId: "new" }, 2_000);
    assert.equal(idle.state(2_500), "quiet");
  });

  it("never calls a page idle whose earlier requests it could not see", () => {
    const idle = createNetworkIdleTracker(0, false);
    idle.seed({ id: main, url: "https://app.test/" });
    assert.equal(idle.state(60_000), "incomplete");
    idle.feed(...navigated("l2"), 60_000);
    assert.equal(idle.state(60_500), "quiet");
  });
});
