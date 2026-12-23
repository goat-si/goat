// C-4: the host ForgePort follows the host's pull request refresh epochs (subscribe_pull_request_refreshes, C-3b feed), so
// the Pull Requests list tab, the PR detail (checks) and the Pulls screen read again on a host push instead of waiting
// for a manual refresh or a TTL. Mirrors v1 client-runtime prMethods.ts hostRefreshes + oweRefreshForEveryRead.
import { describe, expect, it } from "vitest";
import type { HostFrame, PullRequestDetail, PullRequestSummary } from "@goat2/contracts-rs";
import { createHostForgePort } from "./forgePort.ts";
import { makeHarness } from "./testing/forgePortTestHarness.ts";

const PR: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 7712,
  url: "https://github.com/goat-si/goat/pull/7712",
  state: "open",
  title: "Follow refresh epochs",
  headBranch: "goat2_track-c4",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-10T08:00:00Z",
  syncedAt: "2026-12-10T08:00:00Z",
  checksState: "pending",
};
const DETAIL: PullRequestDetail = { summary: PR, checks: [{ name: "ci", status: "pending", description: null, url: null }] };
const REF = { host: "github.com", repository: "goat-si/goat", number: 7712 };

function setup(threadPrTracking = true) {
  const h = makeHarness();
  h.open();
  const port = createHostForgePort(h.client);
  const stop = port.subscribe(() => {});
  for (const sub of h.sent) {
    if (sub.type === "subscribe_host_status") h.emit({ type: "host_status", subId: sub.subId, forge: true, threadPrTracking } as unknown as HostFrame);
  }
  const epoch = (value: number) => {
    const sub = h.sent.filter((f) => f.type === "subscribe_pull_request_refreshes").at(-1);
    if (sub?.type !== "subscribe_pull_request_refreshes") throw new Error("no refresh feed subscription");
    h.emit({ type: "pull_request_refreshes", subId: sub.subId, epoch: value });
  };
  const answer = (type: "pull_request_get" | "thread_pull_request", value: unknown) => {
    const frame = h.sent.filter((f) => f.type === type).at(-1);
    if (frame?.type !== type) throw new Error(`no ${type} frame`);
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value } as unknown as HostFrame);
    return frame;
  };
  return { h, port, stop, epoch, answer };
}

describe("ForgePort follows pull request refresh epochs", () => {
  it("subscribes to the refresh feed while watched and drops it on the last unwatch", () => {
    const { h, stop } = setup();
    const sub = h.sent.find((f) => f.type === "subscribe_pull_request_refreshes");
    expect(sub).toBeDefined();
    stop();
    expect(h.sent.some((f) => f.type === "unsubscribe" && sub?.type === "subscribe_pull_request_refreshes" && f.subId === sub.subId)).toBe(true);
  });

  it("moves version and listVersion once per moved epoch, never for the first epoch", () => {
    const { port, epoch, stop } = setup();
    epoch(4);
    const version = port.getVersion();
    const listVersion = port.getListVersion?.() ?? -1;
    epoch(4);
    expect(port.getVersion()).toBe(version);
    epoch(5);
    expect(port.getVersion()).toBeGreaterThan(version);
    expect(port.getListVersion?.()).toBeGreaterThan(listVersion);
    stop();
  });

  it("drops the cached thread pull requests so the list tab reads the host again", async () => {
    const { h, port, epoch, answer, stop } = setup();
    epoch(1);
    const first = port.getThreadPullRequest({ threadId: "t1" });
    answer("thread_pull_request", { threadPullRequest: { pullRequest: PR } });
    await first;
    await port.getThreadPullRequest({ threadId: "t1" });
    expect(h.sent.filter((f) => f.type === "thread_pull_request")).toHaveLength(1);
    epoch(2);
    const next = port.getThreadPullRequest({ threadId: "t1" });
    expect(h.sent.filter((f) => f.type === "thread_pull_request")).toHaveLength(2);
    answer("thread_pull_request", { threadPullRequest: { pullRequest: { ...PR, title: "Moved" } } });
    await expect(next).resolves.toMatchObject({ pullRequest: { title: "Moved" } });
    stop();
  });

  it("asks the host for fresh pull request data (checks) once per reference after a moved epoch", async () => {
    const { h, port, epoch, answer, stop } = setup();
    epoch(1);
    const read = () => port.getPullRequest({ cwd: "/repo", pullRequest: REF, includeDetail: true });
    const first = read();
    expect(answer("pull_request_get", { pullRequest: PR, pullRequestDetail: DETAIL })).not.toHaveProperty("refresh");
    await first;
    epoch(2);
    const owed = read();
    const fresh = { ...DETAIL, checks: [{ name: "ci", status: "success", description: null, url: null }] } satisfies PullRequestDetail;
    expect(answer("pull_request_get", { pullRequest: PR, pullRequestDetail: fresh })).toMatchObject({ refresh: true });
    await expect(owed).resolves.toMatchObject({ detail: { checks: [{ status: "success" }] } });
    // The owed refresh is spent: the next read is served from the cache it filled.
    const before = h.sent.filter((f) => f.type === "pull_request_get").length;
    await read();
    expect(h.sent.filter((f) => f.type === "pull_request_get")).toHaveLength(before);
    stop();
  });

  it("keeps the owed refresh when the refreshing read fails", async () => {
    const { h, port, epoch, stop } = setup();
    epoch(1);
    epoch(2);
    const read = () => port.getPullRequest({ cwd: "/repo", pullRequest: REF, includeDetail: true });
    const failed = read();
    const frame = h.sent.filter((f) => f.type === "pull_request_get").at(-1);
    if (frame?.type !== "pull_request_get") throw new Error("no read");
    expect(frame.refresh).toBe(true);
    h.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "forge_unavailable", message: "offline" } } as unknown as HostFrame);
    await expect(failed).rejects.toThrow("offline");
    void read().catch(() => {});
    expect(h.sent.filter((f) => f.type === "pull_request_get").at(-1)).toMatchObject({ refresh: true });
    stop();
  });

  it("never subscribes on a host that does not track thread pull requests", () => {
    const { h, port, stop } = setup(false);
    expect(h.sent.some((f) => f.type === "subscribe_pull_request_refreshes")).toBe(false);
    expect(port.isEnabled()).toBe(true);
    stop();
  });
  it("never answers a list read after a moved epoch with a list flight started before it (A-gate P1)", async () => {
    const { h, port, epoch, stop } = setup();
    epoch(1);
    const input = { cwd: "/repo", state: "open" as const, involvement: "all" as const, limit: 20 };
    const before = port.listPullRequests?.(input);
    epoch(2);
    const after = port.listPullRequests?.(input);
    const lists = h.sent.filter((f) => f.type === "pull_request_list");
    expect(lists).toHaveLength(2);
    for (const [i, frame] of lists.entries()) {
      if (frame.type === "pull_request_list") h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestList: { pullRequests: [{ ...PR, title: `list ${i}` }], continues: false } } } as unknown as HostFrame);
    }
    await expect(before).resolves.toMatchObject({ pullRequests: [{ title: "list 0" }] });
    await expect(after).resolves.toMatchObject({ pullRequests: [{ title: "list 1" }] });
    stop();
  });

  it("keeps a pull request read started before a moved epoch out of the thread cache (A-gate P1)", async () => {
    const { h, port, epoch, answer, stop } = setup();
    epoch(1);
    const stale = port.getPullRequest({ cwd: "/repo", pullRequest: REF, includeDetail: true });
    const staleFrame = h.sent.filter((f) => f.type === "pull_request_get").at(-1);
    epoch(2);
    const fresh = port.getThreadPullRequest({ threadId: "t1" });
    answer("thread_pull_request", { threadPullRequest: { pullRequest: { ...PR, title: "New" } } });
    await fresh;
    if (staleFrame?.type !== "pull_request_get") throw new Error("no read");
    h.emit({ type: "command_result", reqId: staleFrame.reqId, ok: true, value: { pullRequest: { ...PR, title: "Old", updatedAt: "2026-12-10T09:00:00Z" }, pullRequestDetail: DETAIL } } as unknown as HostFrame);
    await stale;
    await expect(port.getThreadPullRequest({ threadId: "t1" })).resolves.toMatchObject({ pullRequest: { title: "New" } });
    stop();
  });
});
