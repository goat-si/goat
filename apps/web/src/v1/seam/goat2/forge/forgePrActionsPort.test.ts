import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import { createHostForgePort } from "./forgePort.ts";

const pr = { host: "github.com", repository: "a/b", number: 1 };
const permissions = { capabilities: { diff: true, comment: true, actions: ["close"], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: ["close"], comment: false, resolve: false, verdicts: [], requestReviewers: false } };
function harness(options: { throwDuringAction?: boolean } = {}) {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | undefined;
  let stateCb: ((state: ConnectionState) => void) | undefined;
  const transport: Transport = { state: "connecting", send(frame) { sent.push(frame); if (options.throwDuringAction && frame.type === "pull_request_run_action") throw new Error("transport failure"); }, onFrame(cb) { frameCb = cb; return () => {}; }, onState(cb) { stateCb = cb; return () => {}; }, close() {} };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null });
  stateCb?.("open");
  const port = createHostForgePort(client);
  const stop = port.subscribe(() => {});
  const hostSub = sent.find((frame) => frame.type === "subscribe_host_status");
  if (hostSub?.type !== "subscribe_host_status") throw new Error("missing status");
  frameCb?.({ type: "host_status", subId: hostSub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities", "pull_request_run_action", "pull_request_update", "pull_request_comment", "pull_request_update_comment", "pull_request_reply_thread", "pull_request_set_thread_resolution", "pull_request_set_reaction", "pull_request_submit_review", "pull_request_timeline", "pull_request_diff"] } as HostFrame);
  const emit = (frame: HostFrame) => frameCb?.(frame);
  const flush = async () => { await Promise.resolve(); await Promise.resolve(); };
  const answerProvider = (index: number, account: string) => {
    const frame = sent.filter((item) => item.type === "forge_providers")[index];
    if (frame?.type !== "forge_providers") throw new Error(`missing provider frame ${index}`);
    emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { forgeProviders: [{ kind: "github", label: "GitHub", status: "available", version: null, installHint: "", detail: null, auth: { status: "authenticated", host: "github.com", account, detail: null } }] } });
  };
  const loadCapabilities = async (scope: { cwd: string; pullRequest: typeof pr; threadId: string; machine: { nodeId: string; name: string } }, providerIndex: number) => {
    const promise = port.getPrCapabilities?.(scope);
    answerProvider(providerIndex, "alice"); await flush();
    const frame = sent.filter((item) => item.type === "pull_request_capabilities").at(-1);
    if (frame?.type !== "pull_request_capabilities") throw new Error("missing capabilities frame");
    expect(frame).toMatchObject({ threadId: scope.threadId, machine: scope.machine });
    emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestCapabilities: permissions } }); await flush();
    answerProvider(providerIndex + 1, "alice");
    await expect(promise).resolves.toEqual(permissions);
  };
  return { sent, emit, flush, port, stop: () => { stop(); client.close(); }, answerProvider, loadCapabilities };
}
const scope = { cwd: "/repo", pullRequest: pr, threadId: "t1", machine: { nodeId: "peer", name: "Peer" } };
describe("PR actions transport", () => {
  it("routes review submission to the owner and reports an unsupported owner without retry", async () => {
    const h = harness(); await h.loadCapabilities(scope, 0);
    const review = h.port.submitPrReview?.({ ...scope, input: { verdict: "approve", body: "", comments: [], expectedHeadSha: "head", revision: { baseSha: "base", headSha: "head" } } }, "review-attempt");
    h.answerProvider(2, "alice"); await h.flush();
    const frame = h.sent.find((item) => item.type === "pull_request_submit_review");
    if (frame?.type !== "pull_request_submit_review") throw new Error("missing review frame");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "review-attempt", input: { expectedHeadSha: "head", revision: { baseSha: "base", headSha: "head" } } });
    h.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason: "not_available", message: "unsupported", retryable: false } });
    await expect(review).rejects.toMatchObject({ message: "Pull request actions unavailable on Peer.", reason: "owner_unavailable", retryable: false });
    expect(h.sent.filter((item) => item.type === "pull_request_submit_review")).toHaveLength(1);
    h.stop();
  });
  it("does not send review submission when its method is not advertised", async () => {
    const h = harness();
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities"] } as HostFrame);
    await expect(h.port.submitPrReview?.({ ...scope, input: { verdict: "approve", body: "", comments: [] } }, "attempt")).rejects.toThrow("unavailable");
    expect(h.sent.filter((frame) => frame.type === "pull_request_submit_review")).toHaveLength(0);
    h.stop();
  });
  it("routes a review reply to the remote owner and invalidates on unknown outcome without retry", async () => {
    const h = harness(); await h.loadCapabilities(scope, 0);
    const version = h.port.getVersion();
    const reply = h.port.replyPrThread?.({ ...scope, input: { threadId: "review-1", body: "Reply" } }, "reply-attempt");
    h.answerProvider(2, "alice"); await h.flush();
    const frame = h.sent.find((item) => item.type === "pull_request_reply_thread");
    if (frame?.type !== "pull_request_reply_thread") throw new Error("missing reply frame");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "reply-attempt", input: { threadId: "review-1", body: "Reply" } });
    h.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "lost", retryable: false } });
    await expect(reply).rejects.toMatchObject({ code: "unknown_outcome" });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    expect(h.sent.filter((item) => item.type === "pull_request_reply_thread")).toHaveLength(1);
    h.stop();
  });
  it("does not send a remote reply when its method is absent", async () => {
    const h = harness();
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities"] } as HostFrame);
    await expect(h.port.replyPrThread?.({ ...scope, input: { threadId: "review", body: "Reply" } }, "attempt")).rejects.toThrow("unavailable");
    expect(h.sent.filter((frame) => frame.type === "pull_request_reply_thread")).toHaveLength(0);
    h.stop();
  });
  it.each(["remote_outdated", "unsupported", "not_available"])("reports %s from the owner as unavailable without a local retry", async (reason) => {
    const h = harness();
    await h.loadCapabilities(scope, 0);
    const action = h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-owner");
    h.answerProvider(2, "alice"); await h.flush();
    const frame = h.sent.find((item) => item.type === "pull_request_run_action");
    if (frame?.type !== "pull_request_run_action") throw new Error("missing action frame");
    expect(frame).toMatchObject({ threadId: scope.threadId, machine: scope.machine });
    h.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason, message: "owner does not support this method", retryable: false } });
    await expect(action).rejects.toMatchObject({ message: "Pull request actions unavailable on Peer.", retryable: false });
    expect(h.sent.filter((item) => item.type === "pull_request_run_action")).toHaveLength(1);
    h.stop();
  });
  it("routes to the owner and never retries an unknown outcome", async () => {
    const h = harness();
    await h.loadCapabilities(scope, 0);
    const oldDetail = h.port.getPullRequest({ ...scope, includeDetail: true });
    const oldFrame = h.sent.find((item) => item.type === "pull_request_get");
    if (oldFrame?.type !== "pull_request_get") throw new Error("missing detail frame");
    const action = h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-1");
    h.answerProvider(2, "alice"); await h.flush();
    const frame = h.sent.find((item) => item.type === "pull_request_run_action");
    if (frame?.type !== "pull_request_run_action") throw new Error("missing action frame");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: "t1", clientRequestId: "attempt-1", input: { action: "close" } });
    h.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "lost", retryable: false } });
    await expect(action).rejects.toMatchObject({ code: "unknown_outcome" });
    const summary = { ...pr, url: "https://github.com/a/b/pull/1", state: "open", title: "old", headBranch: "head", baseBranch: "base", isDraft: false, updatedAt: null, syncedAt: "now" };
    h.emit({ type: "command_result", reqId: oldFrame.reqId, ok: true, value: { pullRequest: summary } });
    await expect(oldDetail).rejects.toThrow("changed while loading");
    const fresh = h.port.getPullRequest({ ...scope, includeDetail: true });
    const reads = h.sent.filter((item) => item.type === "pull_request_get");
    expect(reads).toHaveLength(2);
    const freshFrame = reads[1]; if (freshFrame?.type !== "pull_request_get") throw new Error("missing fresh detail frame");
    h.emit({ type: "command_result", reqId: freshFrame.reqId, ok: true, value: { pullRequest: { ...summary, title: "fresh" } } });
    await expect(fresh).resolves.toMatchObject({ summary: { title: "fresh" } });
    expect(h.sent.filter((item) => item.type === "pull_request_run_action")).toHaveLength(1);
    h.stop();
  });
  it("invalidates timeline, diff and linked-thread caches after an unknown write", async () => {
    const h = harness();
    await h.loadCapabilities(scope, 0);
    const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] };
    const diff = { patch: "", truncated: false, nextCursor: null };
    const thread = h.port.getThreadPullRequest({ threadId: scope.threadId, machine: scope.machine });
    const timeline = h.port.getPullRequestTimeline?.(scope);
    const patch = h.port.getPullRequestDiff?.(scope);
    for (const frame of h.sent) {
      if (frame.type === "thread_pull_request") h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadPullRequest: { pullRequest: null } } });
      if (frame.type === "pull_request_timeline") h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestTimeline: activity } });
      if (frame.type === "pull_request_diff") h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDiff: diff } });
    }
    await Promise.all([thread, timeline, patch]);
    const action = h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "uncertain");
    h.answerProvider(2, "alice"); await h.flush();
    const write = h.sent.find((frame) => frame.type === "pull_request_run_action");
    if (write?.type !== "pull_request_run_action") throw new Error("missing action");
    h.emit({ type: "command_result", reqId: write.reqId, ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "lost", retryable: false } });
    await expect(action).rejects.toMatchObject({ code: "unknown_outcome" });
    const nextThread = h.port.getThreadPullRequest({ threadId: scope.threadId, machine: scope.machine });
    const nextTimeline = h.port.getPullRequestTimeline?.(scope);
    const nextPatch = h.port.getPullRequestDiff?.(scope);
    for (const [type, value] of [["thread_pull_request", { threadPullRequest: { pullRequest: null } }], ["pull_request_timeline", { pullRequestTimeline: activity }], ["pull_request_diff", { pullRequestDiff: diff }]] as const) {
      const frames = h.sent.filter((frame) => frame.type === type);
      expect(frames).toHaveLength(2);
      const next = frames[1]; if (!next || !("reqId" in next)) throw new Error("missing fresh read");
      h.emit({ type: "command_result", reqId: next.reqId, ok: true, value });
    }
    await Promise.all([nextThread, nextTimeline, nextPatch]);
    h.stop();
  });
  it("invalidates the cached detail after a successful write", async () => {
    const h = harness();
    await h.loadCapabilities(scope, 0);
    const summary = { ...pr, url: "https://github.com/a/b/pull/1", state: "open", title: "old", headBranch: "head", baseBranch: "base", isDraft: false, updatedAt: null, syncedAt: "now" };
    const initial = h.port.getPullRequest({ ...scope, includeDetail: true });
    const first = h.sent.find((item) => item.type === "pull_request_get");
    if (first?.type !== "pull_request_get") throw new Error("missing detail frame");
    h.emit({ type: "command_result", reqId: first.reqId, ok: true, value: { pullRequest: summary } });
    await initial;
    const action = h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-success");
    h.answerProvider(2, "alice"); await h.flush();
    const frame = h.sent.find((item) => item.type === "pull_request_run_action");
    if (frame?.type !== "pull_request_run_action") throw new Error("missing action frame");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
    await expect(action).resolves.toBeUndefined();
    const next = h.port.getPullRequest({ ...scope, includeDetail: true });
    const reads = h.sent.filter((item) => item.type === "pull_request_get");
    expect(reads).toHaveLength(2);
    const fresh = reads[1]; if (fresh?.type !== "pull_request_get") throw new Error("missing new detail frame");
    h.emit({ type: "command_result", reqId: fresh.reqId, ok: true, value: { pullRequest: { ...summary, title: "server value" } } });
    await expect(next).resolves.toMatchObject({ summary: { title: "server value" } });
    h.stop();
  });
  it("treats a thrown transport send as an unknown outcome and invalidates", async () => {
    const h = harness({ throwDuringAction: true });
    await h.loadCapabilities(scope, 0);
    const version = h.port.getVersion();
    const action = h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-1");
    h.answerProvider(2, "alice");
    await expect(action).rejects.toMatchObject({ code: "unknown_outcome" });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    expect(h.sent.filter((item) => item.type === "pull_request_run_action")).toHaveLength(1);
    h.stop();
  });
  it("rejects an account change before dispatching a write", async () => {
    const h = harness();
    await h.loadCapabilities(scope, 0);
    const action = h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-1");
    h.answerProvider(2, "bob");
    await expect(action).rejects.toMatchObject({ code: "failed_precondition", reason: "account_changed" });
    expect(h.sent.filter((item) => item.type === "pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("drops permissions when a newly observed provider account changes", async () => {
    const h = harness();
    await h.loadCapabilities(scope, 0);
    const version = h.port.getVersion();
    const providers = h.port.listProviders?.(undefined, { threadId: scope.threadId, machine: scope.machine });
    h.answerProvider(2, "bob");
    await providers;
    expect(h.port.getVersion()).toBeGreaterThan(version);
    await expect(h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-2")).rejects.toMatchObject({ code: "failed_precondition", reason: "stale_capability" });
    expect(h.sent.filter((item) => item.type === "pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("drops a capability response started before a host capability epoch changed", async () => {
    const h = harness();
    const result = h.port.getPrCapabilities?.(scope);
    h.answerProvider(0, "alice"); await h.flush();
    const capability = h.sent.find((frame) => frame.type === "pull_request_capabilities");
    if (capability?.type !== "pull_request_capabilities") throw new Error("missing capabilities frame");
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: false } as HostFrame);
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities", "pull_request_run_action", "pull_request_update", "pull_request_timeline", "pull_request_diff"] } as HostFrame);
    h.emit({ type: "command_result", reqId: capability.reqId, ok: true, value: { pullRequestCapabilities: permissions } }); await h.flush();
    h.answerProvider(1, "alice");
    await expect(result).rejects.toMatchObject({ code: "failed_precondition" });
    await expect(h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "stale")).rejects.toMatchObject({ reason: "stale_capability" });
    expect(h.sent.filter((frame) => frame.type === "pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("drops permissions across forge and advertised-method capability epochs", async () => {
    const h = harness();
    await h.loadCapabilities(scope, 0);
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: false } as HostFrame);
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities", "pull_request_run_action", "pull_request_update"] } as HostFrame);
    await expect(h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-2")).rejects.toMatchObject({ code: "failed_precondition", reason: "stale_capability" });
    expect(h.sent.filter((item) => item.type === "pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("never sends a write whose method is absent", async () => {
    const h = harness();
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities"] } as HostFrame);
    await expect(h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-1")).rejects.toThrow();
    expect(h.sent.filter((item) => item.type === "pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
});
