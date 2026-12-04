import { describe, expect, it } from "vitest";
import type {
  ClientFrame,
  GitActionResult,
  GitStatusResult,
  HostFrame,
  PullRequestDetail,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import { HostCapabilityFeed } from "../../../../host/computerUsePermissions.ts";
import { HostClient } from "../../../../host/client.ts";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import { createHostForgePort, resolveThreadPullRequests } from "./forgePort.ts";
import { getWorkspaceMutationRevision } from "../files/hostFiles.ts";

const SAMPLE_PR: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 7712,
  url: "https://github.com/goat-si/goat/pull/7712",
  state: "open",
  title: "Wire S12 forge UI",
  headBranch: "goat2_neon_s12_forge_ui",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-01T08:00:00Z",
  syncedAt: "2026-12-01T08:00:00Z",
  additions: 120,
  deletions: 14,
  changedFiles: 5,
  checksState: "passing",
  reviewDecision: "approved",
  mergeability: "mergeable",
};

const SAMPLE_DETAIL: PullRequestDetail = {
  summary: SAMPLE_PR,
  body: "Lifts GitActionsControl, PR chip, and Pull Requests right-panel tab.",
  headSha: "abcdef1234567",
  checks: [
    { name: "typecheck", status: "success", description: "All clear", url: "https://ci.example/1" },
  ],
  mergeCapabilities: { merge: true, squash: true, rebase: false },
};

const SAMPLE_GIT_STATUS: GitStatusResult = {
  isRepo: true,
  hasPrimaryRemote: true,
  isDefaultRef: false,
  refName: "goat2_neon_s12_forge_ui",
  hasUpstream: true,
  aheadCount: 1,
  behindCount: 0,
  aheadOfDefaultCount: 1,
  hasWorkingTreeChanges: true,
  workingTree: {
    rootPath: "/repo",
    files: [{ path: "README.md", insertions: 2, deletions: 0 }],
    insertions: 2,
    deletions: 0,
  },
  pr: null,
};

const SAMPLE_GIT_ACTION: GitActionResult = {
  action: "commit_push_pr",
  branch: { status: "skipped_not_requested" },
  commit: { status: "created", commitSha: "abc1234", subject: "feat: wire forge" },
  push: { status: "pushed", branch: "goat2_neon_s12_forge_ui", upstreamBranch: "origin/goat2_neon_s12_forge_ui", setUpstream: true },
  pr: { status: "created", number: 7712, url: SAMPLE_PR.url, summary: SAMPLE_PR },
};

function makeHarness() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    send(frame) { sent.push(frame); },
    onFrame(cb) { frameCb = cb; return () => { frameCb = null; }; },
    onState(cb) { stateCb = cb; return () => { stateCb = null; }; },
    close() {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null });
  return {
    client,
    sent,
    open: () => stateCb?.("open"),
    close: () => stateCb?.("closed"),
    emit: (frame: HostFrame) => frameCb?.(frame),
  };
}

describe("HostCapabilityFeed forge gating and real @goat2/contracts-rs forge wire frames", () => {
  it("a thread read that was in flight when a link change invalidated the thread neither fills the cache nor is joined", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (sub?.type === "subscribe_host_status") h.emit({ type: "host_status", subId: sub.subId, forge: true } as HostFrame);
    const frames = () => h.sent.filter((f) => f.type === "thread_pull_request");
    const answer = (index: number, pullRequest: PullRequestSummary | null) => {
      const frame = frames()[index];
      if (frame?.type === "thread_pull_request") {
        h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadPullRequest: { pullRequest } } });
      }
    };

    // A read starts while the PR is still linked; the person unlinks before it answers.
    const before = port.getThreadPullRequest({ threadId: "t1" });
    port.invalidateThreadPullRequest?.({ threadId: "t1" });
    const after = port.getThreadPullRequest({ threadId: "t1" });
    expect(frames()).toHaveLength(2);
    answer(0, SAMPLE_PR);
    answer(1, null);
    expect((await before).pullRequest?.number).toBe(7712);
    expect((await after).pullRequest).toBeNull();

    // The cache holds the answer given after the unlink.
    expect((await port.getThreadPullRequest({ threadId: "t1" })).pullRequest).toBeNull();
    expect(frames()).toHaveLength(2);
    stop();
  });

  it("coalesces identical list reads and preserves a structured rate limit", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (sub?.type === "subscribe_host_status") h.emit({ type: "host_status", subId: sub.subId, forge: true } as HostFrame);
    const input = { cwd: "/repo", state: "all" as const, involvement: "all" as const, limit: 20 };
    const a = port.listPullRequests(input); const b = port.listPullRequests({ limit: 20, involvement: "all", state: "all", cwd: "/repo" });
    const frames = h.sent.filter((f) => f.type === "pull_request_list");
    expect(frames).toHaveLength(1);
    if (frames[0]?.type === "pull_request_list") h.emit({ type: "command_result", reqId: frames[0].reqId, ok: false, error: { code: "resource_exhausted", reason: "rate_limited", message: "rate limit", retryable: true, details: { retryAt: 123 } } });
    await expect(a).rejects.toMatchObject({ code: "resource_exhausted", reason: "rate_limited", retryable: true, details: { retryAt: 123 } });
    await expect(b).rejects.toMatchObject({ reason: "rate_limited" });
    stop();
  });
  it("tracks host_status.forge natively and resets on disconnect", () => {
    const sent: ClientFrame[] = [];
    const feed = new HostCapabilityFeed((frame) => sent.push(frame), () => "sub-forge");
    const values: Array<boolean | null> = [];
    const stop = feed.watch((enabled) => values.push(enabled), "forge");
    feed.onOpen();
    expect(sent).toContainEqual({ type: "subscribe_host_status", subId: "sub-forge" });

    feed.onFrame({ type: "host_status", subId: "sub-forge", forge: true } as HostFrame);
    expect(values.at(-1)).toBe(true);

    feed.onFrame({ type: "host_status", subId: "sub-forge" } as HostFrame);
    expect(values.at(-1)).toBe(false);

    feed.onClosed();
    expect(values.at(-1)).toBeNull();
    stop();
  });

  it("never sends forge commands while host_status.forge is absent or false", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    const unsub = port.subscribe(() => {});
    const beforeCount = h.sent.length;

    expect(port.isEnabled()).toBe(false);
    await expect(port.getGitStatus({ cwd: "/repo" })).rejects.toThrow(/not enabled/i);
    await expect(port.getThreadPullRequest({ threadId: "t1" })).resolves.toEqual({ pullRequest: null });
    await expect(
      port.getPullRequest({ cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 } }),
    ).rejects.toThrow(/not enabled/i);
    expect(h.sent.length).toBe(beforeCount);
    unsub();
  });

  it("sends exact @goat2/contracts-rs git_status, git_run_action (prDraft), thread_pull_request, pull_request_get, and subscribe_pull_request frames", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    const unsub = port.subscribe(() => {});

    // Host advertises forge capability on host_status.
    const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
    expect(statusSub).toBeDefined();
    if (statusSub?.type === "subscribe_host_status") {
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as HostFrame);
    }
    expect(port.isEnabled()).toBe(true);

    // 1. git_status sends exact fields (NO unknown `refresh` field!) and parses value.gitStatus.
    const statusPromise = port.getGitStatus({ cwd: "/repo", threadId: "t1", includePr: true });
    const gitStatusFrame = h.sent.find((f) => f.type === "git_status");
    expect(gitStatusFrame).toMatchObject({ type: "git_status", cwd: "/repo", threadId: "t1", includePr: true });
    expect("refresh" in (gitStatusFrame ?? {})).toBe(false);
    if (gitStatusFrame?.type === "git_status") {
      h.emit({ type: "command_result", reqId: gitStatusFrame.reqId, ok: true, value: { gitStatus: SAMPLE_GIT_STATUS } });
    }
    await expect(statusPromise).resolves.toEqual(SAMPLE_GIT_STATUS);

    // 2. git_run_action sends `prDraft` (NOT `draft`!) and parses value.gitAction.
    const actionPromise = port.runGitAction({
      cwd: "/repo",
      action: "commit_push_pr",
      prDraft: true,
      threadId: "t1",
    });
    const actionFrame = h.sent.find((f) => f.type === "git_run_action");
    expect(actionFrame).toMatchObject({ type: "git_run_action", cwd: "/repo", action: "commit_push_pr", prDraft: true, threadId: "t1" });
    expect("draft" in (actionFrame ?? {})).toBe(false);
    if (actionFrame?.type === "git_run_action") {
      h.emit({ type: "command_result", reqId: actionFrame.reqId, ok: true, value: { gitAction: SAMPLE_GIT_ACTION } });
    }
    await expect(actionPromise).resolves.toEqual(SAMPLE_GIT_ACTION);

    // 3. thread_pull_request coalesces concurrent calls and caches for 15s unless refresh: true.
    const p1 = port.getThreadPullRequest({ threadId: "t1" });
    const p2 = port.getThreadPullRequest({ threadId: "t1" });
    const tprFrames = h.sent.filter((f) => f.type === "thread_pull_request");
    expect(tprFrames).toHaveLength(1);
    if (tprFrames[0]?.type === "thread_pull_request") {
      h.emit({
        type: "command_result",
        reqId: tprFrames[0].reqId,
        ok: true,
        value: { threadPullRequest: { pullRequest: SAMPLE_PR, detail: SAMPLE_DETAIL } },
      });
    }
    const [r1, r2] = await Promise.all([p1, p2]);
    expect(r1.pullRequest?.number).toBe(7712);
    expect(r2.pullRequest?.number).toBe(7712);

    // Cached hit sends no second frame.
    await port.getThreadPullRequest({ threadId: "t1" });
    expect(h.sent.filter((f) => f.type === "thread_pull_request")).toHaveLength(1);

    // 4. pull_request_get with refresh: true sends exact frame and parses pullRequest + pullRequestDetail.
    const prPromise = port.getPullRequest({
      cwd: "/repo",
      pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 },
      includeDetail: true,
      refresh: true,
    });
    const prFrame = h.sent.find((f) => f.type === "pull_request_get");
    expect(prFrame).toMatchObject({
      type: "pull_request_get",
      cwd: "/repo",
      pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 },
      includeDetail: true,
      refresh: true,
    });
    if (prFrame?.type === "pull_request_get") {
      h.emit({
        type: "command_result",
        reqId: prFrame.reqId,
        ok: true,
        value: { pullRequest: SAMPLE_PR, pullRequestDetail: SAMPLE_DETAIL },
      });
    }
    const got = await prPromise;
    expect(got.summary.number).toBe(7712);
    expect(got.detail?.headSha).toBe("abcdef1234567");

    // 5. subscribe_pull_request sends ClientFrame and receives HostFrame pull_request_changed.
    const updates: PullRequestDetail[] = [];
    const beforeVersion = port.getVersion();
    const stopSub = port.subscribePullRequest(
      { cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 }, threadId: "t1" },
      (detail) => updates.push(detail),
    );
    const subFrame = h.sent.find((f) => f.type === "subscribe_pull_request");
    expect(subFrame).toBeDefined();
    if (subFrame?.type === "subscribe_pull_request") {
      const updatedDetail: PullRequestDetail = {
        ...SAMPLE_DETAIL,
        summary: { ...SAMPLE_PR, checksState: "failing" },
      };
      h.emit({ type: "pull_request_changed", subId: subFrame.subId, detail: updatedDetail });
      expect(updates).toHaveLength(1);
      expect(updates[0]?.summary.checksState).toBe("failing");
      expect(port.getVersion()).toBeGreaterThan(beforeVersion);
    }
    stopSub();
    expect(h.sent.some((f) => f.type === "unsubscribe")).toBe(true);

    unsub();
  });

  it("notifies subscribers and bumps workspace mutation revision on commit git actions", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    let notifications = 0;
    const unsub = port.subscribe(() => {
      notifications += 1;
    });

    const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (statusSub?.type === "subscribe_host_status") {
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as HostFrame);
    }

    const cwd = "/repo-commit-notify";
    const versionBefore = port.getVersion();
    const notificationsBefore = notifications;
    const mutationBefore = getWorkspaceMutationRevision(cwd);

    const commitPromise = port.runGitAction({ cwd, action: "commit", threadId: "t1" });
    const commitFrame = h.sent.find((f) => f.type === "git_run_action");
    expect(commitFrame).toMatchObject({ type: "git_run_action", cwd, action: "commit", threadId: "t1" });
    if (commitFrame?.type === "git_run_action") {
      h.emit({
        type: "command_result",
        reqId: commitFrame.reqId,
        ok: true,
        value: {
          gitAction: {
            action: "commit",
            branch: { status: "skipped_not_requested" },
            commit: { status: "created", commitSha: "def5678", subject: "chore: local commit" },
            push: { status: "skipped_not_requested" },
            pr: { status: "skipped_not_requested" },
          },
        },
      });
    }
    await expect(commitPromise).resolves.toMatchObject({ action: "commit" });
    expect(port.getVersion()).toBeGreaterThan(versionBefore);
    expect(notifications).toBeGreaterThan(notificationsBefore);
    expect(getWorkspaceMutationRevision(cwd)).toBeGreaterThan(mutationBefore);
    unsub();
  });

  it("propagates subscribe_pull_request error frames to onError cleanly", () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    const unsub = port.subscribe(() => {});
    const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (statusSub?.type === "subscribe_host_status") {
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as HostFrame);
    }

    const errors: Error[] = [];
    const stopSub = port.subscribePullRequest(
      { cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 } },
      () => {},
      (err) => errors.push(err),
    );
    const subFrame = h.sent.find((f) => f.type === "subscribe_pull_request");
    expect(subFrame).toBeDefined();
    if (subFrame?.type === "subscribe_pull_request") {
      h.emit({ type: "error", subId: subFrame.subId, code: "not_available", message: "Forge token expired" });
    }
    expect(errors).toHaveLength(1);
    expect(errors[0]?.message).toBe("Forge token expired");

    const unsubBefore = h.sent.filter((f) => f.type === "unsubscribe").length;
    stopSub();
    // Refused subscription is already closed on the host; cleanup must not send an orphan unsubscribe.
    expect(h.sent.filter((f) => f.type === "unsubscribe")).toHaveLength(unsubBefore);
    unsub();
  });

  it("resolveThreadPullRequests deduplicates pullRequests[] + pullRequest and orders current branch first", () => {
    const prA: PullRequestSummary = { ...SAMPLE_PR, number: 101, headBranch: "feat/a" };
    const prB: PullRequestSummary = { ...SAMPLE_PR, number: 202, headBranch: "feat/b" };
    const prC: PullRequestSummary = { ...SAMPLE_PR, number: 303, headBranch: "feat/c" };

    const ordered = resolveThreadPullRequests(
      { pullRequest: prA, pullRequests: [prA, prB, prC, prB] },
      "feat/b",
    );
    expect(ordered.map((pr) => pr.number)).toEqual([202, 101, 303]);

    const fallback = resolveThreadPullRequests(
      { pullRequest: prA, pullRequests: [prB, prC] },
      "feat/nonexistent",
    );
    expect(fallback.map((pr) => pr.number)).toEqual([101, 202, 303]);
  });

  it("preserves all linked pullRequests[] in threadCache across pull_request_changed and pull_request_get updates", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    const unsub = port.subscribe(() => {});
    const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (statusSub?.type === "subscribe_host_status") {
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as HostFrame);
    }

    const pr1: PullRequestSummary = { ...SAMPLE_PR, number: 123, headBranch: "feat/one", checksState: "passing" };
    const pr2: PullRequestSummary = { ...SAMPLE_PR, number: 124, headBranch: "feat/two", checksState: "pending" };
    const pr3: PullRequestSummary = { ...SAMPLE_PR, number: 125, headBranch: "feat/three", checksState: "passing" };

    const tprPromise = port.getThreadPullRequest({ threadId: "t-multi" });
    const tprFrame = h.sent.find((f) => f.type === "thread_pull_request");
    expect(tprFrame).toBeDefined();
    if (tprFrame?.type === "thread_pull_request") {
      h.emit({
        type: "command_result",
        reqId: tprFrame.reqId,
        ok: true,
        value: {
          threadPullRequest: {
            pullRequest: pr1,
            pullRequests: [pr1, pr2, pr3],
          },
        },
      });
    }
    const initial = await tprPromise;
    expect(initial.pullRequests?.map((pr) => pr.number)).toEqual([123, 124, 125]);

    // Live pull_request_changed for PR #124 updates PR #124 while preserving #123 and #125.
    const stopSub = port.subscribePullRequest(
      { cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 124 }, threadId: "t-multi" },
      () => {},
    );
    const subFrame = h.sent.find((f) => f.type === "subscribe_pull_request");
    if (subFrame?.type === "subscribe_pull_request") {
      h.emit({
        type: "pull_request_changed",
        subId: subFrame.subId,
        detail: { summary: { ...pr2, checksState: "failing" } },
      });
    }

    const afterLive = await port.getThreadPullRequest({ threadId: "t-multi" });
    expect(afterLive.pullRequest?.number).toBe(123);
    expect(afterLive.pullRequests?.map((pr) => `${pr.number}:${pr.checksState}`)).toEqual([
      "123:passing",
      "124:failing",
      "125:passing",
    ]);

    // pull_request_get refresh for PR #125 updates PR #125 inside cached threadPullRequest too.
    const getPromise = port.getPullRequest({
      cwd: "/repo",
      pullRequest: { host: "github.com", repository: "goat-si/goat", number: 125 },
      refresh: true,
    });
    const getFrame = h.sent.find((f) => f.type === "pull_request_get");
    if (getFrame?.type === "pull_request_get") {
      h.emit({
        type: "command_result",
        reqId: getFrame.reqId,
        ok: true,
        value: { pullRequest: { ...pr3, state: "merged" } },
      });
    }
    await getPromise;

    const afterGet = await port.getThreadPullRequest({ threadId: "t-multi" });
    expect(afterGet.pullRequests?.map((pr) => `${pr.number}:${pr.state}`)).toEqual([
      "123:open",
      "124:open",
      "125:merged",
    ]);

    stopSub();
    unsub();
  });

  it("gates subscribe_pull_request_refreshes and watch_thread_pull_request on host_status.threadPrTracking and invalidates caches on newer epochs", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    const unsub = port.subscribe(() => {});

    // Host advertises forge only (older host without threadPrTracking): no refresh subscription, watch fails cleanly.
    const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
    expect(statusSub).toBeDefined();
    if (statusSub?.type === "subscribe_host_status") {
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as HostFrame);
    }
    expect(port.supportsThreadPrTracking?.()).toBe(false);
    expect(h.sent.some((f) => f.type === "subscribe_pull_request_refreshes")).toBe(false);
    await expect(
      port.watchThreadPullRequest?.({
        threadId: "t1",
        pullRequest: { host: SAMPLE_PR.host, repository: SAMPLE_PR.repository, number: SAMPLE_PR.number },
        watching: true,
      }),
    ).rejects.toThrow(/not supported/i);
    expect(h.sent.some((f) => f.type === "watch_thread_pull_request")).toBe(false);

    // Host upgrades capability to threadPrTracking: true -> subscribes to pull_request_refreshes.
    if (statusSub?.type === "subscribe_host_status") {
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true, threadPrTracking: true } as HostFrame);
    }
    expect(port.supportsThreadPrTracking?.()).toBe(true);
    const refreshSub = h.sent.find((f) => f.type === "subscribe_pull_request_refreshes");
    expect(refreshSub).toBeDefined();

    // Initial epoch 0 establishes baseline without spurious invalidation.
    const vBaseline = port.getVersion();
    if (refreshSub?.type === "subscribe_pull_request_refreshes") {
      h.emit({ type: "pull_request_refreshes", subId: refreshSub.subId, epoch: 0 });
      expect(port.getVersion()).toBe(vBaseline);
    }

    // Populate thread_pull_request cache.
    const p1 = port.getThreadPullRequest({ threadId: "t1" });
    const tpr1 = h.sent.find((f) => f.type === "thread_pull_request");
    if (tpr1?.type === "thread_pull_request") {
      h.emit({ type: "command_result", reqId: tpr1.reqId, ok: true, value: { threadPullRequest: { pullRequest: SAMPLE_PR } } });
    }
    await p1;
    expect(h.sent.filter((f) => f.type === "thread_pull_request")).toHaveLength(1);

    // Epoch 1 invalidates caches and bumps version; duplicate epoch 1 is ignored; host restart epoch 0 also invalidates.
    const v0 = port.getVersion();
    if (refreshSub?.type === "subscribe_pull_request_refreshes") {
      h.emit({ type: "pull_request_refreshes", subId: refreshSub.subId, epoch: 1 });
      expect(port.getVersion()).toBe(v0 + 1);
      h.emit({ type: "pull_request_refreshes", subId: refreshSub.subId, epoch: 1 });
      expect(port.getVersion()).toBe(v0 + 1);
      h.emit({ type: "pull_request_refreshes", subId: refreshSub.subId, epoch: 0 });
      expect(port.getVersion()).toBe(v0 + 2);
    }

    // Cache was cleared by epoch 1, so next read fetches fresh from host.
    const p2 = port.getThreadPullRequest({ threadId: "t1" });
    const tprFrames = h.sent.filter((f) => f.type === "thread_pull_request");
    expect(tprFrames).toHaveLength(2);
    const tpr2 = tprFrames[1];
    if (tpr2?.type === "thread_pull_request") {
      h.emit({ type: "command_result", reqId: tpr2.reqId, ok: true, value: { threadPullRequest: { pullRequest: { ...SAMPLE_PR, state: "merged" } } } });
    }
    expect((await p2).pullRequest?.state).toBe("merged");

    // watch_thread_pull_request sends exact wire frame and bumps version.
    const vBeforeWatch = port.getVersion();
    const watchPromise = port.watchThreadPullRequest!({
      threadId: "t1",
      pullRequest: { host: SAMPLE_PR.host, repository: SAMPLE_PR.repository, number: SAMPLE_PR.number },
      watching: true,
      url: SAMPLE_PR.url,
    });
    const watchFrame = h.sent.find((f) => f.type === "watch_thread_pull_request");
    expect(watchFrame).toMatchObject({
      type: "watch_thread_pull_request",
      threadId: "t1",
      pullRequest: { host: SAMPLE_PR.host, repository: SAMPLE_PR.repository, number: SAMPLE_PR.number },
      watching: true,
      url: SAMPLE_PR.url,
    });
    if (watchFrame?.type === "watch_thread_pull_request") {
      h.emit({ type: "command_result", reqId: watchFrame.reqId, ok: true, value: { threadPullRequest: { pullRequest: SAMPLE_PR } } });
    }
    await watchPromise;
    expect(port.getVersion()).toBeGreaterThan(vBeforeWatch);

    unsub();
  });

  it("fences in-flight thread_pull_request and pull_request_get reads across a pull_request_refreshes epoch advance", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    const unsub = port.subscribe(() => {});

    const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (statusSub?.type === "subscribe_host_status") {
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true, threadPrTracking: true } as HostFrame);
    }
    const refreshSub = h.sent.find((f) => f.type === "subscribe_pull_request_refreshes");
    expect(refreshSub).toBeDefined();
    if (refreshSub?.type === "subscribe_pull_request_refreshes") {
      h.emit({ type: "pull_request_refreshes", subId: refreshSub.subId, epoch: 0 });
    }

    // Start both reads before refresh epoch 1 arrives.
    const prRef = { host: SAMPLE_PR.host, repository: SAMPLE_PR.repository, number: SAMPLE_PR.number };
    const staleThreadRead = port.getThreadPullRequest({ threadId: "t-race" });
    const stalePrRead = port.getPullRequest({ cwd: "/repo", pullRequest: prRef });
    expect(h.sent.filter((f) => f.type === "thread_pull_request")).toHaveLength(1);
    expect(h.sent.filter((f) => f.type === "pull_request_get")).toHaveLength(1);

    // Refresh epoch advances while both reads are still in flight.
    if (refreshSub?.type === "subscribe_pull_request_refreshes") {
      h.emit({ type: "pull_request_refreshes", subId: refreshSub.subId, epoch: 1 });
    }

    // Post-refresh reads must NOT coalesce onto the pre-refresh in-flight promises.
    const freshThreadRead = port.getThreadPullRequest({ threadId: "t-race" });
    const freshPrRead = port.getPullRequest({ cwd: "/repo", pullRequest: prRef });
    const tprFrames = h.sent.filter((f) => f.type === "thread_pull_request");
    const prFrames = h.sent.filter((f) => f.type === "pull_request_get");
    expect(tprFrames).toHaveLength(2);
    expect(prFrames).toHaveLength(2);

    // Fresh reads resolve first with merged state; stale pre-refresh reads arrive late with open state.
    const mergedPr: PullRequestSummary = { ...SAMPLE_PR, state: "merged" };
    if (tprFrames[1]?.type === "thread_pull_request") {
      h.emit({ type: "command_result", reqId: tprFrames[1].reqId, ok: true, value: { threadPullRequest: { pullRequest: mergedPr } } });
    }
    if (prFrames[1]?.type === "pull_request_get") {
      h.emit({ type: "command_result", reqId: prFrames[1].reqId, ok: true, value: { pullRequest: mergedPr } });
    }
    if (tprFrames[0]?.type === "thread_pull_request") {
      h.emit({ type: "command_result", reqId: tprFrames[0].reqId, ok: true, value: { threadPullRequest: { pullRequest: SAMPLE_PR } } });
    }
    if (prFrames[0]?.type === "pull_request_get") {
      h.emit({ type: "command_result", reqId: prFrames[0].reqId, ok: true, value: { pullRequest: SAMPLE_PR } });
    }

    expect((await freshThreadRead).pullRequest?.state).toBe("merged");
    expect((await freshPrRead).summary.state).toBe("merged");
    expect((await staleThreadRead).pullRequest?.state).toBe("open");
    expect((await stalePrRead).summary.state).toBe("open");

    // Late stale answers must NOT have overwritten the fresh merged cache entries!
    expect((await port.getThreadPullRequest({ threadId: "t-race" })).pullRequest?.state).toBe("merged");
    expect((await port.getPullRequest({ cwd: "/repo", pullRequest: prRef })).summary.state).toBe("merged");
    expect(h.sent.filter((f) => f.type === "thread_pull_request")).toHaveLength(2);
    expect(h.sent.filter((f) => f.type === "pull_request_get")).toHaveLength(2);

    unsub();
  });
});
