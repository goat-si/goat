import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { createHostForgePort } from "./forgePort.ts";

const pr = { host: "github.com", repository: "a/b", number: 1 };
const permissions = { capabilities: { diff: true, comment: true, actions: ["close"], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: ["close"], comment: false, resolve: false, verdicts: [], requestReviewers: false } };
function harness(options: { throwDuringAction?: boolean } = {}) {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | undefined;
  let stateCb: ((state: ConnectionState) => void) | undefined;
  const transport: Transport = { state: "connecting", send(frame) { sent.push(frame); if (options.throwDuringAction && frame.type === "pull_request_run_action") throw new Error("transport failure"); }, onFrame(cb) { frameCb = cb; return () => {}; }, onState(cb) { stateCb = cb; return () => {}; }, close() {} };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  stateCb?.("open");
  const port = createHostForgePort(client);
  const stop = port.subscribe(() => {});
  const hostSub = sent.find((frame) => frame.type === "subscribe_host_status");
  if (hostSub?.type !== "subscribe_host_status") throw new Error("missing status");
  frameCb?.({ type: "host_status", subId: hostSub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities", "pull_request_run_action", "pull_request_update", "pull_request_comment", "pull_request_update_comment", "pull_request_reply_thread", "pull_request_set_thread_resolution", "pull_request_set_reaction", "pull_request_submit_review", "pull_request_reviewer_candidates", "pull_request_request_reviewers", "pull_request_label_candidates", "pull_request_set_labels", "pull_request_assignee_candidates", "pull_request_set_assignees", "pull_request_milestone_candidates", "pull_request_set_milestone", "pull_request_timeline", "pull_request_diff"] } as unknown as HostFrame);
  const emit = (frame: HostFrame) => frameCb?.(frame);
  const flush = async () => { await Promise.resolve(); await Promise.resolve(); };
  const answerProvider = (index: number, account: string) => {
    const frame = sent.filter((item) => item.type === "forge_providers")[index];
    if (frame?.type !== "forge_providers") throw new Error(`missing provider frame ${index}`);
    emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { forgeProviders: [{ kind: "github", label: "GitHub", status: "available", version: null, installHint: "", detail: null, auth: { status: "authenticated", host: "github.com", account, detail: null } }] } });
  };
  const loadCapabilities = async (scope: { cwd: string; pullRequest: typeof pr; threadId: string; machine: { nodeId: string; name: string } }, providerIndex: number, accountId?: string) => {
    const promise = port.getPrCapabilities?.(scope);
    answerProvider(providerIndex, "alice"); await flush();
    const frame = sent.filter((item) => item.type === "pull_request_capabilities").at(-1);
    if (frame?.type !== "pull_request_capabilities") throw new Error("missing capabilities frame");
    expect(frame).toMatchObject({ threadId: scope.threadId, machine: scope.machine });
    const result = { ...permissions, ...(accountId ? { accountId } : {}) };
    emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestCapabilities: result } }); await flush();
    answerProvider(providerIndex + 1, "alice");
    await expect(promise).resolves.toEqual(result);
  };
  return { sent, emit, flush, port, stop: () => { stop(); client.close(); }, answerProvider, loadCapabilities };
}
const scope = { cwd: "/repo", pullRequest: pr, threadId: "t1", machine: { nodeId: "peer", name: "Peer" } };
describe("PR actions transport", () => {
  it("routes milestone reads and a single account-bound clear to the owning machine", async () => {
    const h = harness(); await h.loadCapabilities(scope, 0, "account-123");
    const read = h.port.getPrMilestoneCandidates?.({ ...scope, input: {} });
    h.answerProvider(2, "alice"); await h.flush();
    const query = h.sent.find((frame) => (frame.type as string) === "pull_request_milestone_candidates");
    expect(query).toMatchObject({ machine: scope.machine, threadId: scope.threadId, input: {} });
    if (!query || !("reqId" in query)) throw new Error("missing milestone query");
    h.emit({ type: "command_result", reqId: query.reqId, ok: true, value: { pullRequestMilestoneCandidates: { candidates: [], truncated: true } } } as unknown as HostFrame);
    await expect(read).resolves.toEqual({ candidates: [], truncated: true });
    const write = h.port.setPrMilestone?.({ ...scope, input: { milestone: null } }, "milestone-attempt");
    h.answerProvider(3, "alice"); await h.flush();
    const frame = h.sent.find((item) => (item.type as string) === "pull_request_set_milestone");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "milestone-attempt", input: { milestone: null, expectedAccountId: "account-123" } });
    if (!frame || !("reqId" in frame)) throw new Error("missing milestone write");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "unknown", retryable: false } });
    await expect(write).rejects.toMatchObject({ code: "unknown_outcome" });
    expect(h.sent.filter((item) => (item.type as string) === "pull_request_set_milestone")).toHaveLength(1); h.stop();
  });
  it("routes assignee searches to the owning machine", async () => {
    const h = harness(); await h.loadCapabilities(scope, 0);
    const read = h.port.getPrAssigneeCandidates?.({ ...scope, input: { query: "alice" } });
    h.answerProvider(2, "alice"); await h.flush();
    const frame = h.sent.find((entry) => (entry.type as string) === "pull_request_assignee_candidates");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, input: { query: "alice" } });
    if (!frame || !("reqId" in frame)) throw new Error("missing assignee query");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestAssigneeCandidates: { candidates: [], truncated: false } } } as unknown as HostFrame);
    await expect(read).resolves.toEqual({ candidates: [], truncated: false }); h.stop();
  });
  it("binds every PR write to the account from its capability read", async () => {
    const methods = [
      ["pull_request_run_action", (p: ReturnType<typeof harness>["port"]) => p.runPrAction?.({ ...scope, input: { action: "close" } }, "id")],
      ["pull_request_update", (p: ReturnType<typeof harness>["port"]) => p.updatePr?.({ ...scope, input: { title: "title" } }, "id")],
      ["pull_request_comment", (p: ReturnType<typeof harness>["port"]) => p.commentPr?.({ ...scope, input: { body: "body" } }, "id")],
      ["pull_request_update_comment", (p: ReturnType<typeof harness>["port"]) => p.updatePrComment?.({ ...scope, input: { commentId: "1", kind: "issue-comment", body: "body" } }, "id")],
      ["pull_request_reply_thread", (p: ReturnType<typeof harness>["port"]) => p.replyPrThread?.({ ...scope, input: { threadId: "1", body: "body" } }, "id")],
      ["pull_request_set_thread_resolution", (p: ReturnType<typeof harness>["port"]) => p.setPrThreadResolution?.({ ...scope, input: { threadId: "1", resolved: true } }, "id")],
      ["pull_request_set_reaction", (p: ReturnType<typeof harness>["port"]) => p.setPrReaction?.({ ...scope, input: { content: "thumbs-up", reacted: true } }, "id")],
      ["pull_request_submit_review", (p: ReturnType<typeof harness>["port"]) => p.submitPrReview?.({ ...scope, input: { verdict: "approve", body: "", comments: [] } }, "id")],
      ["pull_request_request_reviewers", (p: ReturnType<typeof harness>["port"]) => p.requestPrReviewers?.({ ...scope, input: { reviewers: [], requested: true } }, "id")],
      ["pull_request_set_labels", (p: ReturnType<typeof harness>["port"]) => p.setPrLabels?.({ ...scope, input: { labels: [], applied: true } }, "id")],
      ["pull_request_set_assignees", (p: ReturnType<typeof harness>["port"]) => p.setPrAssignees?.({ ...scope, input: { assignees: ["alice"], assigned: true } }, "id")],
    ] as const;
    for (const [name, invoke] of methods) {
      const h = harness(); await h.loadCapabilities(scope, 0, "account-123");
      const write = invoke(h.port); h.answerProvider(2, "alice"); await h.flush();
      const frame = h.sent.find((entry) => (entry.type as string) === name);
      expect(frame).toMatchObject({ input: { expectedAccountId: "account-123" }, machine: scope.machine });
      if (!frame || !("reqId" in frame)) throw new Error(`missing ${name}`);
      h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
      await expect(write).resolves.toBeUndefined(); h.stop();
    }
  });
  it("invalidates capabilities and reports an account verification refusal without retrying", async () => {
    const h = harness(); await h.loadCapabilities(scope, 0, "account-123"); const version = h.port.getVersion();
    const write = h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "id");
    h.answerProvider(2, "alice"); await h.flush();
    const frame = h.sent.find((entry) => entry.type === "pull_request_run_action");
    if (frame?.type !== "pull_request_run_action") throw new Error("missing action");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason: "failed_precondition", message: "The signed-in account could not be verified.", retryable: false } });
    await expect(write).rejects.toMatchObject({ reason: "account_changed", message: expect.stringMatching(/account changed.*refresh/i) });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    expect(h.sent.filter((entry) => entry.type === "pull_request_run_action")).toHaveLength(1); h.stop();
  });
  it("invalidates when a fresh capability read reports a different stable account under the same provider status", async () => {
    const h = harness(); await h.loadCapabilities(scope, 0, "account-a"); const version = h.port.getVersion();
    const read = h.port.getPrCapabilities?.(scope);
    h.answerProvider(2, "alice"); await h.flush();
    const frame = h.sent.filter((entry) => entry.type === "pull_request_capabilities").at(-1);
    if (frame?.type !== "pull_request_capabilities") throw new Error("missing capability read");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestCapabilities: { ...permissions, accountId: "account-b" } } }); await h.flush();
    h.answerProvider(3, "alice");
    await expect(read).rejects.toMatchObject({ reason: "account_changed" });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    await expect(h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "id")).rejects.toMatchObject({ reason: "stale_capability" });
    expect(h.sent.filter((entry) => entry.type === "pull_request_run_action")).toHaveLength(0); h.stop();
  });
  it("routes reviewer search and request to the remote owner", async () => {
    const h = harness(); await h.loadCapabilities(scope, 0);
    const read = h.port.getPrReviewerCandidates?.({ ...scope, input: { query: "alice" } });
    h.answerProvider(2, "alice"); await h.flush();
    const query = h.sent.find((frame) => frame.type === "pull_request_reviewer_candidates");
    if (query?.type !== "pull_request_reviewer_candidates") throw new Error("missing reviewer query");
    expect(query).toMatchObject({ machine: scope.machine, threadId: scope.threadId, input: { query: "alice" } });
    h.emit({ type: "command_result", reqId: query.reqId, ok: true, value: { pullRequestReviewerCandidates: { candidates: [], truncated: false } } });
    await expect(read).resolves.toEqual({ candidates: [], truncated: false });
    const write = h.port.requestPrReviewers?.({ ...scope, input: { reviewers: [{ id: "alice", kind: "user" }], requested: true } }, "reviewer-attempt");
    h.answerProvider(3, "alice"); await h.flush();
    const frame = h.sent.find((item) => item.type === "pull_request_request_reviewers");
    if (frame?.type !== "pull_request_request_reviewers") throw new Error("missing reviewer request");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "reviewer-attempt" });
    h.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason: "not_available", message: "unsupported", retryable: false } });
    await expect(write).rejects.toMatchObject({ reason: "owner_unavailable", message: "Pull request actions unavailable on Peer." });
    expect(h.sent.filter((item) => item.type === "pull_request_request_reviewers")).toHaveLength(1); h.stop();
  });
  it("rejects a candidate response that predates PR invalidation", async () => {
    const h = harness(); await h.loadCapabilities(scope, 0);
    const read = h.port.getPrLabelCandidates?.({ ...scope, input: {} });
    h.answerProvider(2, "alice"); await h.flush();
    const old = h.sent.find((frame) => frame.type === "pull_request_label_candidates");
    if (old?.type !== "pull_request_label_candidates") throw new Error("missing label query");
    const write = h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "mutate");
    h.answerProvider(3, "alice"); await h.flush();
    const frame = h.sent.find((item) => item.type === "pull_request_run_action");
    if (frame?.type !== "pull_request_run_action") throw new Error("missing write");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} }); await write;
    h.emit({ type: "command_result", reqId: old.reqId, ok: true, value: { pullRequestLabelCandidates: { candidates: [], truncated: false } } });
    await expect(read).rejects.toMatchObject({ reason: "stale_capability" }); h.stop();
  });
  it("routes label changes to the remote owner and does not retry an unknown outcome", async () => {
    const h = harness(); await h.loadCapabilities(scope, 0);
    const version = h.port.getVersion();
    const write = h.port.setPrLabels?.({ ...scope, input: { labels: ["bug"], applied: true } }, "label-attempt");
    h.answerProvider(2, "alice"); await h.flush();
    const frame = h.sent.find((item) => item.type === "pull_request_set_labels");
    if (frame?.type !== "pull_request_set_labels") throw new Error("missing label write");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "label-attempt", input: { labels: ["bug"], applied: true } });
    h.emit({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "lost", retryable: false } });
    await expect(write).rejects.toMatchObject({ code: "unknown_outcome" });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    expect(h.sent.filter((item) => item.type === "pull_request_set_labels")).toHaveLength(1); h.stop();
  });
  it("never dispatches candidate or label frames absent from host status", async () => {
    const h = harness();
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities"] } as unknown as HostFrame);
    await expect(h.port.getPrReviewerCandidates?.({ ...scope, input: {} })).rejects.toThrow("unavailable");
    await expect(h.port.getPrLabelCandidates?.({ ...scope, input: {} })).rejects.toThrow("unavailable");
    await expect(h.port.setPrLabels?.({ ...scope, input: { labels: ["bug"], applied: true } }, "attempt")).rejects.toThrow("unavailable");
    expect(h.sent.filter((frame) => frame.type === "pull_request_reviewer_candidates" || frame.type === "pull_request_label_candidates" || frame.type === "pull_request_set_labels")).toHaveLength(0); h.stop();
  });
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
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities"] } as unknown as HostFrame);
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
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities"] } as unknown as HostFrame);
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
    h.emit({ type: "host_status", subId: sub.subId, forge: false } as unknown as HostFrame);
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities", "pull_request_run_action", "pull_request_update", "pull_request_timeline", "pull_request_diff"] } as unknown as HostFrame);
    h.emit({ type: "command_result", reqId: capability.reqId, ok: true, value: { pullRequestCapabilities: permissions } }); await h.flush();
    h.answerProvider(1, "alice");
    await expect(result).rejects.toMatchObject({ code: "failed_precondition" });
    await expect(h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "stale")).rejects.toMatchObject({ reason: "stale_capability" });
    expect(h.sent.filter((frame) => frame.type === "pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("does not let a stale capability read erase a newer generation's capability entry", async () => {
    const h = harness();
    await h.loadCapabilities(scope, 0, "account-123");
    const staleRead = h.port.getPrCapabilities?.(scope);
    h.answerProvider(2, "alice"); await h.flush();
    const staleCap = h.sent.filter((frame) => frame.type === "pull_request_capabilities").at(-1);
    if (staleCap?.type !== "pull_request_capabilities") throw new Error("missing stale capabilities frame");
    const comment = h.port.commentPr?.({ ...scope, input: { body: "Posted" } }, "comment-1");
    h.answerProvider(3, "alice"); await h.flush();
    const commentFrame = h.sent.find((frame) => frame.type === "pull_request_comment");
    if (commentFrame?.type !== "pull_request_comment") throw new Error("missing comment frame");
    h.emit({ type: "command_result", reqId: commentFrame.reqId, ok: true, value: {} });
    await expect(comment).resolves.toBeUndefined();
    await h.loadCapabilities(scope, 4, "account-123");
    h.emit({ type: "command_result", reqId: staleCap.reqId, ok: true, value: { pullRequestCapabilities: { ...permissions, accountId: "account-123" } } });
    await h.flush();
    h.answerProvider(6, "alice");
    await expect(staleRead).rejects.toMatchObject({ code: "failed_precondition" });
    const edit = h.port.updatePrComment?.({ ...scope, input: { commentId: "posted", kind: "issue-comment", body: "Edited" } }, "edit-1");
    h.answerProvider(7, "alice"); await h.flush();
    const editFrame = h.sent.find((frame) => frame.type === "pull_request_update_comment");
    expect(editFrame).toMatchObject({ threadId: scope.threadId, input: { commentId: "posted", kind: "issue-comment", body: "Edited" } });
    if (editFrame?.type !== "pull_request_update_comment") throw new Error("missing edit frame");
    h.emit({ type: "command_result", reqId: editFrame.reqId, ok: true, value: {} });
    await expect(edit).resolves.toBeUndefined();
    h.stop();
  });
  it("drops permissions across forge and advertised-method capability epochs", async () => {
    const h = harness();
    await h.loadCapabilities(scope, 0);
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: false } as unknown as HostFrame);
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities", "pull_request_run_action", "pull_request_update"] } as unknown as HostFrame);
    await expect(h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-2")).rejects.toMatchObject({ code: "failed_precondition", reason: "stale_capability" });
    expect(h.sent.filter((item) => item.type === "pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("never sends a write whose method is absent", async () => {
    const h = harness();
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_capabilities"] } as unknown as HostFrame);
    await expect(h.port.runPrAction?.({ ...scope, input: { action: "close" } }, "attempt-1")).rejects.toThrow();
    expect(h.sent.filter((item) => item.type === "pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
});
