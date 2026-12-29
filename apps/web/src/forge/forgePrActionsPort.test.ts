import { describe, expect, it } from "vitest";
import type { ClientFrame, CommandValue, CommandError, HostFrame } from "@goat2/contracts-rs";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { createHostForgePort } from "./forgePort.ts";

const pr = { host: "github.com", repository: "a/b", number: 1 };
const permissions = { capabilities: { diff: true, comment: true, actions: ["close"], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: ["close"], comment: false, resolve: false, verdicts: [], requestReviewers: false } };
const scope = { cwd: "/repo", pullRequest: pr, threadId: "t1", machine: { nodeId: "peer", name: "Peer" } };

function oldSummary() {
  return {
    ...pr, url: "https://github.com/a/b/pull/1", state: "open", title: "old",
    headBranch: "head", baseBranch: "base", isDraft: false, updatedAt: null, syncedAt: "now",
  };
}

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
  const statusId = hostSub.subId;
  function advertise(pullRequestMethods: string[]) {
    frameCb?.({ type: "host_status", subId: statusId, forge: true, remotePanels: true, pullRequestMethods } as HostFrame);
  }
  advertise([
    "pull_request_capabilities", "pull_request_run_action", "pull_request_update", "pull_request_comment",
    "pull_request_update_comment", "pull_request_reply_thread", "pull_request_set_thread_resolution",
    "pull_request_set_reaction", "pull_request_submit_review", "pull_request_reviewer_candidates",
    "pull_request_request_reviewers", "pull_request_label_candidates", "pull_request_set_labels",
    "pull_request_assignee_candidates", "pull_request_set_assignees", "pull_request_milestone_candidates",
    "pull_request_set_milestone", "pull_request_timeline", "pull_request_diff",
  ]);
  const emit = (frame: HostFrame) => frameCb?.(frame);
  const frames = (type: ClientFrame["type"]) => sent.filter((item) => item.type === type);
  function request(type: ClientFrame["type"], index = 0) {
    const frame = frames(type).at(index);
    if (!frame || !("reqId" in frame)) throw new Error(`Missing ${type} request at index ${index}`);
    return frame;
  }
  function reply({ reqId }: { reqId: string }, value: CommandValue) {
    emit({ type: "command_result", reqId, ok: true, value });
  }
  function refuse({ reqId }: { reqId: string }, error: CommandError) {
    emit({ type: "command_result", reqId, ok: false, error });
  }
  function unknownOutcome(frame: { reqId: string }, message = "lost") {
    refuse(frame, { code: "unknown_outcome", reason: "unknown_outcome", message, retryable: false });
  }
  function answerProvider(index: number, account: string) {
    reply(request("forge_providers", index), { forgeProviders: [{
      kind: "github", label: "GitHub", status: "available", version: null, installHint: "", detail: null,
      auth: { status: "authenticated", host: "github.com", account, detail: null },
    }] });
  }
  async function flush(providerIndex?: number) {
    if (providerIndex !== undefined) answerProvider(providerIndex, "alice");
    await Promise.resolve();
    await Promise.resolve();
  }
  async function loadCapabilities(providerIndex: number, accountId?: string) {
    const promise = port.getPrCapabilities?.(scope);
    await flush(providerIndex);
    const frame = request("pull_request_capabilities", -1);
    expect(frame).toMatchObject({ threadId: scope.threadId, machine: scope.machine });
    const result = { ...permissions, ...(accountId ? { accountId } : {}) };
    reply(frame, { pullRequestCapabilities: result });
    await flush();
    answerProvider(providerIndex + 1, "alice");
    await expect(promise).resolves.toEqual(result);
  }
  function dispose() {
    stop();
    client.close();
  }
  return {
    sent, emit, flush, port, stop: dispose, answerProvider, loadCapabilities, request, reply, refuse, unknownOutcome,
    advertise, statusId, frames,
    closePr: (id: string) => port.runPrAction?.({ ...scope, input: { action: "close" } }, id),
  };
}

async function readyHarness(accountId?: string) {
  const h = harness();
  await h.loadCapabilities(0, accountId);
  return h;
}

describe("PR actions transport", () => {
  it("routes milestone reads and a single account-bound clear to the owning machine", async () => {
    const h = await readyHarness("account-123");
    const read = h.port.getPrMilestoneCandidates?.({ ...scope, input: {} });
    await h.flush(2);
    const query = h.request("pull_request_milestone_candidates");
    expect(query).toMatchObject({ machine: scope.machine, threadId: scope.threadId, input: {} });
    h.reply(query, { pullRequestMilestoneCandidates: { candidates: [], truncated: true } });
    await expect(read).resolves.toEqual({ candidates: [], truncated: true });
    const write = h.port.setPrMilestone?.({ ...scope, input: { milestone: null } }, "milestone-attempt");
    await h.flush(3);
    const frame = h.request("pull_request_set_milestone");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "milestone-attempt", input: { milestone: null, expectedAccountId: "account-123" } });
    h.unknownOutcome(frame, "unknown");
    await expect(write).rejects.toMatchObject({ code: "unknown_outcome" });
    expect(h.frames("pull_request_set_milestone")).toHaveLength(1);
    h.stop();
  });
  it("routes assignee searches to the owning machine", async () => {
    const h = await readyHarness();
    const read = h.port.getPrAssigneeCandidates?.({ ...scope, input: { query: "alice" } });
    await h.flush(2);
    const frame = h.request("pull_request_assignee_candidates");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, input: { query: "alice" } });
    h.reply(frame, { pullRequestAssigneeCandidates: { candidates: [], truncated: false } });
    await expect(read).resolves.toEqual({ candidates: [], truncated: false });
    h.stop();
  });
  it("binds every PR write to the account from its capability read", async () => {
    type Write = (port: ReturnType<typeof harness>["port"]) => Promise<unknown> | undefined;
    const methods: Array<[ClientFrame["type"], Write]> = [
      ["pull_request_run_action", (p) => p.runPrAction?.({ ...scope, input: { action: "close" } }, "id")],
      ["pull_request_update", (p) => p.updatePr?.({ ...scope, input: { title: "title" } }, "id")],
      ["pull_request_comment", (p) => p.commentPr?.({ ...scope, input: { body: "body" } }, "id")],
      ["pull_request_update_comment", (p) => p.updatePrComment?.({ ...scope, input: { commentId: "1", kind: "issue-comment", body: "body" } }, "id")],
      ["pull_request_reply_thread", (p) => p.replyPrThread?.({ ...scope, input: { threadId: "1", body: "body" } }, "id")],
      ["pull_request_set_thread_resolution", (p) => p.setPrThreadResolution?.({ ...scope, input: { threadId: "1", resolved: true } }, "id")],
      ["pull_request_set_reaction", (p) => p.setPrReaction?.({ ...scope, input: { content: "thumbs-up", reacted: true } }, "id")],
      ["pull_request_submit_review", (p) => p.submitPrReview?.({ ...scope, input: { verdict: "approve", body: "", comments: [] } }, "id")],
      ["pull_request_request_reviewers", (p) => p.requestPrReviewers?.({ ...scope, input: { reviewers: [], requested: true } }, "id")],
      ["pull_request_set_labels", (p) => p.setPrLabels?.({ ...scope, input: { labels: [], applied: true } }, "id")],
      ["pull_request_set_assignees", (p) => p.setPrAssignees?.({ ...scope, input: { assignees: ["alice"], assigned: true } }, "id")],
    ];
    for (const [name, invoke] of methods) {
      const h = await readyHarness("account-123");
      const write = invoke(h.port);
      await h.flush(2);
      const frame = h.request(name);
      expect(frame).toMatchObject({ input: { expectedAccountId: "account-123" }, machine: scope.machine });
      h.reply(frame, {});
      await expect(write).resolves.toBeUndefined();
      h.stop();
    }
  });
  it("invalidates capabilities and reports an account verification refusal without retrying", async () => {
    const h = await readyHarness("account-123");
    const version = h.port.getVersion();
    const write = h.closePr("id");
    await h.flush(2);
    const frame = h.request("pull_request_run_action");
    h.refuse(frame, { code: "failed_precondition", reason: "failed_precondition", message: "The signed-in account could not be verified.", retryable: false });
    await expect(write).rejects.toMatchObject({ reason: "account_changed", message: expect.stringMatching(/account changed.*refresh/i) });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    expect(h.frames("pull_request_run_action")).toHaveLength(1);
    h.stop();
  });
  it("invalidates when a fresh capability read reports a different stable account under the same provider status", async () => {
    const h = await readyHarness("account-a");
    const version = h.port.getVersion();
    const read = h.port.getPrCapabilities?.(scope);
    await h.flush(2);
    const frame = h.request("pull_request_capabilities", -1);
    h.reply(frame, { pullRequestCapabilities: { ...permissions, accountId: "account-b" } });
    await h.flush();
    h.answerProvider(3, "alice");
    await expect(read).rejects.toMatchObject({ reason: "account_changed" });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    await expect(h.closePr("id")).rejects.toMatchObject({ reason: "stale_capability" });
    expect(h.frames("pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("routes reviewer search and request to the remote owner", async () => {
    const h = await readyHarness();
    const read = h.port.getPrReviewerCandidates?.({ ...scope, input: { query: "alice" } });
    await h.flush(2);
    const query = h.request("pull_request_reviewer_candidates");
    expect(query).toMatchObject({ machine: scope.machine, threadId: scope.threadId, input: { query: "alice" } });
    h.reply(query, { pullRequestReviewerCandidates: { candidates: [], truncated: false } });
    await expect(read).resolves.toEqual({ candidates: [], truncated: false });
    const write = h.port.requestPrReviewers?.({ ...scope, input: { reviewers: [{ id: "alice", kind: "user" }], requested: true } }, "reviewer-attempt");
    await h.flush(3);
    const frame = h.request("pull_request_request_reviewers");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "reviewer-attempt" });
    h.refuse(frame, { code: "failed_precondition", reason: "not_available", message: "unsupported", retryable: false });
    await expect(write).rejects.toMatchObject({ reason: "owner_unavailable", message: "Pull request actions unavailable on Peer." });
    expect(h.frames("pull_request_request_reviewers")).toHaveLength(1);
    h.stop();
  });
  it("rejects a candidate response that predates PR invalidation", async () => {
    const h = await readyHarness();
    const read = h.port.getPrLabelCandidates?.({ ...scope, input: {} });
    await h.flush(2);
    const old = h.request("pull_request_label_candidates");
    const write = h.closePr("mutate");
    await h.flush(3);
    const frame = h.request("pull_request_run_action");
    h.reply(frame, {});
    await write;
    h.reply(old, { pullRequestLabelCandidates: { candidates: [], truncated: false } });
    await expect(read).rejects.toMatchObject({ reason: "stale_capability" });
    h.stop();
  });
  it("routes label changes to the remote owner and does not retry an unknown outcome", async () => {
    const h = await readyHarness();
    const version = h.port.getVersion();
    const write = h.port.setPrLabels?.({ ...scope, input: { labels: ["bug"], applied: true } }, "label-attempt");
    await h.flush(2);
    const frame = h.request("pull_request_set_labels");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "label-attempt", input: { labels: ["bug"], applied: true } });
    h.unknownOutcome(frame);
    await expect(write).rejects.toMatchObject({ code: "unknown_outcome" });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    expect(h.frames("pull_request_set_labels")).toHaveLength(1);
    h.stop();
  });
  it("never dispatches candidate or label frames absent from host status", async () => {
    const h = harness();
    h.advertise(["pull_request_capabilities"]);
    await expect(h.port.getPrReviewerCandidates?.({ ...scope, input: {} })).rejects.toThrow("unavailable");
    await expect(h.port.getPrLabelCandidates?.({ ...scope, input: {} })).rejects.toThrow("unavailable");
    await expect(h.port.setPrLabels?.({ ...scope, input: { labels: ["bug"], applied: true } }, "attempt")).rejects.toThrow("unavailable");
    expect(h.sent.filter((frame) => frame.type === "pull_request_reviewer_candidates" || frame.type === "pull_request_label_candidates" || frame.type === "pull_request_set_labels")).toHaveLength(0);
    h.stop();
  });
  it("routes review submission to the owner and reports an unsupported owner without retry", async () => {
    const h = await readyHarness();
    const review = h.port.submitPrReview?.({ ...scope, input: { verdict: "approve", body: "", comments: [], expectedHeadSha: "head", revision: { baseSha: "base", headSha: "head" } } }, "review-attempt");
    await h.flush(2);
    const frame = h.request("pull_request_submit_review");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "review-attempt", input: { expectedHeadSha: "head", revision: { baseSha: "base", headSha: "head" } } });
    h.refuse(frame, { code: "failed_precondition", reason: "not_available", message: "unsupported", retryable: false });
    await expect(review).rejects.toMatchObject({ message: "Pull request actions unavailable on Peer.", reason: "owner_unavailable", retryable: false });
    expect(h.frames("pull_request_submit_review")).toHaveLength(1);
    h.stop();
  });
  it("does not send review submission when its method is not advertised", async () => {
    const h = harness();
    h.advertise(["pull_request_capabilities"]);
    await expect(h.port.submitPrReview?.({ ...scope, input: { verdict: "approve", body: "", comments: [] } }, "attempt")).rejects.toThrow("unavailable");
    expect(h.frames("pull_request_submit_review")).toHaveLength(0);
    h.stop();
  });
  it("routes a review reply to the remote owner and invalidates on unknown outcome without retry", async () => {
    const h = await readyHarness();
    const version = h.port.getVersion();
    const reply = h.port.replyPrThread?.({ ...scope, input: { threadId: "review-1", body: "Reply" } }, "reply-attempt");
    await h.flush(2);
    const frame = h.request("pull_request_reply_thread");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: scope.threadId, clientRequestId: "reply-attempt", input: { threadId: "review-1", body: "Reply" } });
    h.unknownOutcome(frame);
    await expect(reply).rejects.toMatchObject({ code: "unknown_outcome" });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    expect(h.frames("pull_request_reply_thread")).toHaveLength(1);
    h.stop();
  });
  it("does not send a remote reply when its method is absent", async () => {
    const h = harness();
    h.advertise(["pull_request_capabilities"]);
    await expect(h.port.replyPrThread?.({ ...scope, input: { threadId: "review", body: "Reply" } }, "attempt")).rejects.toThrow("unavailable");
    expect(h.frames("pull_request_reply_thread")).toHaveLength(0);
    h.stop();
  });
  it.each(["remote_outdated", "unsupported", "not_available"])("reports %s from the owner as unavailable without a local retry", async (reason) => {
    const h = await readyHarness();
    const action = h.closePr("attempt-owner");
    await h.flush(2);
    const frame = h.request("pull_request_run_action");
    expect(frame).toMatchObject({ threadId: scope.threadId, machine: scope.machine });
    h.refuse(frame, { code: "failed_precondition", reason, message: "owner does not support this method", retryable: false });
    await expect(action).rejects.toMatchObject({ message: "Pull request actions unavailable on Peer.", retryable: false });
    expect(h.frames("pull_request_run_action")).toHaveLength(1);
    h.stop();
  });
  it("routes to the owner and never retries an unknown outcome", async () => {
    const h = await readyHarness();
    const oldDetail = h.port.getPullRequest({ ...scope, includeDetail: true });
    const oldFrame = h.request("pull_request_get");
    const action = h.closePr("attempt-1");
    await h.flush(2);
    const frame = h.request("pull_request_run_action");
    expect(frame).toMatchObject({ machine: scope.machine, threadId: "t1", clientRequestId: "attempt-1", input: { action: "close" } });
    h.unknownOutcome(frame);
    await expect(action).rejects.toMatchObject({ code: "unknown_outcome" });
    const summary = oldSummary();
    h.reply(oldFrame, { pullRequest: summary });
    await expect(oldDetail).rejects.toThrow("changed while loading");
    const fresh = h.port.getPullRequest({ ...scope, includeDetail: true });
    const reads = h.frames("pull_request_get");
    expect(reads).toHaveLength(2);
    h.reply(h.request("pull_request_get", 1), { pullRequest: { ...summary, title: "fresh" } });
    await expect(fresh).resolves.toMatchObject({ summary: { title: "fresh" } });
    expect(h.frames("pull_request_run_action")).toHaveLength(1);
    h.stop();
  });
  it("invalidates timeline, diff and linked-thread caches after an unknown write", async () => {
    const h = await readyHarness();
    const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] };
    const diff = { patch: "", truncated: false, nextCursor: null };
    const readAll = () => [
      h.port.getThreadPullRequest({ threadId: scope.threadId, machine: scope.machine }),
      h.port.getPullRequestTimeline?.(scope),
      h.port.getPullRequestDiff?.(scope),
    ];
    const pending = readAll();
    for (const frame of h.sent) {
      if (frame.type === "thread_pull_request") h.reply(frame, { threadPullRequest: { pullRequest: null } });
      if (frame.type === "pull_request_timeline") h.reply(frame, { pullRequestTimeline: activity });
      if (frame.type === "pull_request_diff") h.reply(frame, { pullRequestDiff: diff });
    }
    await Promise.all(pending);
    const action = h.closePr("uncertain");
    await h.flush(2);
    const write = h.request("pull_request_run_action");
    h.unknownOutcome(write);
    await expect(action).rejects.toMatchObject({ code: "unknown_outcome" });
    const fresh = readAll();
    for (const [type, value] of [["thread_pull_request", { threadPullRequest: { pullRequest: null } }], ["pull_request_timeline", { pullRequestTimeline: activity }], ["pull_request_diff", { pullRequestDiff: diff }]] as const) {
      const frames = h.frames(type);
      expect(frames).toHaveLength(2);
      h.reply(h.request(type, 1), value);
    }
    await Promise.all(fresh);
    h.stop();
  });
  it("invalidates the cached detail after a successful write", async () => {
    const h = await readyHarness();
    const summary = oldSummary();
    const initial = h.port.getPullRequest({ ...scope, includeDetail: true });
    const first = h.request("pull_request_get");
    h.reply(first, { pullRequest: summary });
    await initial;
    const action = h.closePr("attempt-success");
    await h.flush(2);
    const frame = h.request("pull_request_run_action");
    h.reply(frame, {});
    await expect(action).resolves.toBeUndefined();
    const next = h.port.getPullRequest({ ...scope, includeDetail: true });
    const reads = h.frames("pull_request_get");
    expect(reads).toHaveLength(2);
    h.reply(h.request("pull_request_get", 1), { pullRequest: { ...summary, title: "server value" } });
    await expect(next).resolves.toMatchObject({ summary: { title: "server value" } });
    h.stop();
  });
  it("treats a thrown transport send as an unknown outcome and invalidates", async () => {
    const h = harness({ throwDuringAction: true });
    await h.loadCapabilities(0);
    const version = h.port.getVersion();
    const action = h.closePr("attempt-1");
    h.answerProvider(2, "alice");
    await expect(action).rejects.toMatchObject({ code: "unknown_outcome" });
    expect(h.port.getVersion()).toBeGreaterThan(version);
    expect(h.frames("pull_request_run_action")).toHaveLength(1);
    h.stop();
  });
  it("rejects an account change before dispatching a write", async () => {
    const h = await readyHarness();
    const action = h.closePr("attempt-1");
    h.answerProvider(2, "bob");
    await expect(action).rejects.toMatchObject({ code: "failed_precondition", reason: "account_changed" });
    expect(h.frames("pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("drops permissions when a newly observed provider account changes", async () => {
    const h = await readyHarness();
    const version = h.port.getVersion();
    const providers = h.port.listProviders?.(undefined, { threadId: scope.threadId, machine: scope.machine });
    h.answerProvider(2, "bob");
    await providers;
    expect(h.port.getVersion()).toBeGreaterThan(version);
    await expect(h.closePr("attempt-2")).rejects.toMatchObject({ code: "failed_precondition", reason: "stale_capability" });
    expect(h.frames("pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("drops a capability response started before a host capability epoch changed", async () => {
    const h = harness();
    const result = h.port.getPrCapabilities?.(scope);
    await h.flush(0);
    const capability = h.request("pull_request_capabilities");
    h.emit({ type: "host_status", subId: h.statusId, forge: false } as unknown as HostFrame);
    h.advertise(["pull_request_capabilities", "pull_request_run_action", "pull_request_update", "pull_request_timeline", "pull_request_diff"]);
    h.reply(capability, { pullRequestCapabilities: permissions });
    await h.flush();
    h.answerProvider(1, "alice");
    await expect(result).rejects.toMatchObject({ code: "failed_precondition" });
    await expect(h.closePr("stale")).rejects.toMatchObject({ reason: "stale_capability" });
    expect(h.frames("pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("does not let a stale capability read erase a newer generation's capability entry", async () => {
    const h = await readyHarness("account-123");
    const staleRead = h.port.getPrCapabilities?.(scope);
    await h.flush(2);
    const staleCap = h.request("pull_request_capabilities", -1);
    const comment = h.port.commentPr?.({ ...scope, input: { body: "Posted" } }, "comment-1");
    await h.flush(3);
    const commentFrame = h.request("pull_request_comment");
    h.reply(commentFrame, {});
    await expect(comment).resolves.toBeUndefined();
    await h.loadCapabilities(4, "account-123");
    h.reply(staleCap, { pullRequestCapabilities: { ...permissions, accountId: "account-123" } });
    await h.flush();
    h.answerProvider(6, "alice");
    await expect(staleRead).rejects.toMatchObject({ code: "failed_precondition" });
    const edit = h.port.updatePrComment?.({ ...scope, input: { commentId: "posted", kind: "issue-comment", body: "Edited" } }, "edit-1");
    await h.flush(7);
    const editFrame = h.request("pull_request_update_comment");
    expect(editFrame).toMatchObject({ threadId: scope.threadId, input: { commentId: "posted", kind: "issue-comment", body: "Edited" } });
    h.reply(editFrame, {});
    await expect(edit).resolves.toBeUndefined();
    h.stop();
  });
  it("drops permissions across forge and advertised-method capability epochs", async () => {
    const h = await readyHarness();
    h.emit({ type: "host_status", subId: h.statusId, forge: false } as unknown as HostFrame);
    h.advertise(["pull_request_capabilities", "pull_request_run_action", "pull_request_update"]);
    await expect(h.closePr("attempt-2")).rejects.toMatchObject({ code: "failed_precondition", reason: "stale_capability" });
    expect(h.frames("pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
  it("never sends a write whose method is absent", async () => {
    const h = harness();
    h.advertise(["pull_request_capabilities"]);
    await expect(h.closePr("attempt-1")).rejects.toThrow();
    expect(h.frames("pull_request_run_action")).toHaveLength(0);
    h.stop();
  });
});
