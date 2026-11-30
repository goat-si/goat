import { describe, expect, it } from "vitest";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import { memoryStorage } from "./outbox.ts";
import { apply, emptyState, emptyThread, pullRequestKey, startPullRequestSubscription } from "./store.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame, HostFrame, PullRequestDetail } from "./wire.ts";

const ref = { host: "github.com", repository: "a/b", number: 3 };
const other = { ...ref, number: 4 };
const detail = { summary: { ...ref, url: "https://github.com/a/b/pull/3", state: "open", title: "Fix", headBranch: "fix", baseBranch: "main", isDraft: false, updatedAt: null, syncedAt: "now" } } as PullRequestDetail;
const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

class TestTransport implements Transport {
  state: ConnectionState = "open";
  sent: ClientFrame[] = [];
  private frame = (_frame: HostFrame) => {};
  private changed = (_state: ConnectionState) => {};
  send(frame: ClientFrame) { this.sent.push(frame); }
  onFrame(cb: (frame: HostFrame) => void) { this.frame = cb; return () => {}; }
  onState(cb: (state: ConnectionState) => void) { this.changed = cb; return () => {}; }
  emit(frame: HostFrame) { this.frame(frame); }
  change(state: ConnectionState) { this.state = state; this.changed(state); }
  close() { this.change("closed"); }
}
const setup = () => {
  const transport = new TestTransport();
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  transport.sent = [];
  return { transport, client };
};

describe("pull request client", () => {
  it("sends all typed commands with exact inputs and correlation ids", async () => {
    const { client, transport } = setup();
    const commands = [
      [() => client.forgeProviders("p"), { type: "forge_providers", projectId: "p" }],
      [() => client.prForThread("t"), { type: "pr_for_thread", threadId: "t" }],
      [() => client.prGet("t", ref, { fresh: true }), { type: "pr_get", threadId: "t", pullRequest: ref, fresh: true }],
      [() => client.prLink("t", ref, "key"), { type: "pr_link", threadId: "t", pullRequest: ref }],
      [() => client.prLinkMany("t", [ref, "url"], "key"), { type: "pr_link_many", threadId: "t", pullRequests: [ref, "url"] }],
      [() => client.prUnlink("t", "url", "key"), { type: "pr_unlink", threadId: "t", pullRequest: "url" }],
      [() => client.prUnlinkMany("t", [ref], "key"), { type: "pr_unlink_many", threadId: "t", pullRequests: [ref] }],
    ] as const;
    for (const [run, body] of commands) {
      const result = run();
      const frame = transport.sent.at(-1)!;
      expect(frame).toEqual({ ...body, reqId: expect.any(String), clientRequestId: "pullRequest" in body && body.type !== "pr_get" || "pullRequests" in body ? "key" : expect.any(String) });
      if (!("reqId" in frame)) throw new Error("expected command");
      transport.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
      expect((await result).ok).toBe(true);
    }
  });

  it("shares a subscription, applies changes, ignores stale ids, reconnects and cleans up", () => {
    const { client, transport } = setup();
    const seen: string[] = [];
    const stop = client.subscribePullRequest("t", ref, (state) => seen.push(state.status));
    const stop2 = client.subscribePullRequest("t", ref, () => {});
    const first = transport.sent.at(-1)!;
    expect(first).toEqual({ type: "subscribe_pull_request", subId: expect.any(String), threadId: "t", pullRequest: ref });
    if (first.type !== "subscribe_pull_request") throw new Error("expected subscription");
    transport.emit({ type: "pr_changed", subId: first.subId, pullRequest: detail });
    expect(client.getSnapshot().state.pullRequests[pullRequestKey("t", ref)]).toMatchObject({ status: "ready", detail });
    transport.change("closed");
    transport.change("open");
    const second = transport.sent.at(-1)!;
    if (second.type !== "subscribe_pull_request") throw new Error("expected resubscription");
    expect(second.subId).not.toBe(first.subId);
    transport.emit({ type: "pr_changed", subId: first.subId, pullRequest: detail });
    expect(client.getSnapshot().state.pullRequests[pullRequestKey("t", ref)]?.status).toBe("loading");
    transport.emit({ type: "error", subId: second.subId, code: "not_available", message: "unavailable" });
    expect(seen).toEqual(["loading", "ready", "loading", "unavailable"]);
    stop();
    expect(client.getSnapshot().state.pullRequests[pullRequestKey("t", ref)]?.status).toBe("unavailable");
    stop2();
    expect(transport.sent.at(-1)).toEqual({ type: "unsubscribe", subId: second.subId });
    expect(client.getSnapshot().state.pullRequests).toEqual({});
    transport.emit({ type: "pr_changed", subId: second.subId, pullRequest: detail });
    expect(client.getSnapshot().state.pullRequests).toEqual({});
  });

  it("the fake host exposes unavailability for reads and subscriptions", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    await tick();
    expect(await client.prGet("t", ref)).toMatchObject({ ok: false, error: { code: "unavailable", reason: "not_available" } });
    const stop = client.subscribePullRequest("t", ref, () => {});
    await tick();
    expect(client.getSnapshot().state.pullRequests[pullRequestKey("t", ref)]?.status).toBe("unavailable");
    stop();
    client.close();
  });

  it("reusing a subId replaces its old state and thread reset clears only that thread", () => {
    let state = startPullRequestSubscription(emptyState(), "t", ref, "s");
    state = startPullRequestSubscription(state, "u", other, "s");
    expect(state.pullRequests[pullRequestKey("t", ref)]).toBeUndefined();
    state = startPullRequestSubscription(state, "t", ref, "s2");
    state = { ...state, threads: { t: emptyThread("t", "thread") } };
    state = apply(state, { type: "thread_reset", subId: "thread", threadId: "t", reason: "epoch_changed", epoch: "e2" }).state;
    expect(state.pullRequests[pullRequestKey("t", ref)]).toBeUndefined();
    expect(state.pullRequests[pullRequestKey("u", other)]?.status).toBe("loading");
  });
});
