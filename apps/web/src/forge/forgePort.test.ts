import { describe, expect, it, vi } from "vitest";
import type {
  ClientFrame,
  CommandValue,
  GitActionResult,
  GitStatusResult,
  HostFrame,
  PullRequestDetail,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import type { CommandBody } from "../host/wire.ts";
import { HostCapabilityFeed } from "../host/computerUsePermissions.ts";
import { createHostForgePort, resolveThreadPullRequests } from "./forgePort.ts";
import { makeHarness } from "./testing/forgePortTestHarness.ts";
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

function prRef(number: number) {
  return { host: "github.com", repository: "goat-si/goat", number };
}

function emptyList() {
  return {
    pullRequestList: {
      scopeId: "s", host: "github.com", repository: "a/b", items: [], truncated: false, continues: false,
    },
  };
}

type ForgeStatus = Partial<Pick<Extract<HostFrame, { type: "host_status" }>, "pullRequestMethods" | "remotePanels" | "gitPull">>;

function openForge(initial: ForgeStatus | null = {}, listener: () => void = () => {}) {
  const h = makeHarness();
  h.open();
  const port = createHostForgePort(h.client);
  const stop = port.subscribe(listener);
  function frames<T extends ClientFrame["type"]>(type: T) {
    return h.sent.filter((item): item is Extract<ClientFrame, { type: T }> => item.type === type);
  }
  function frame<T extends ClientFrame["type"]>(type: T, index = 0) {
    const found = frames(type).at(index);
    if (!found) throw new Error(`Missing ${type} frame at index ${index}`);
    return found;
  }
  const status = frame("subscribe_host_status");
  function advertise(fields: ForgeStatus = {}) {
    const { subId } = status;
    h.emit({ type: "host_status", subId, forge: true, ...fields } as HostFrame);
  }
  function reply(request: { reqId: string } | undefined, value: CommandValue) {
    if (!request) throw new Error("Missing request for forge command result");
    h.emit({ type: "command_result", reqId: request.reqId, ok: true, value });
  }
  if (initial !== null) advertise(initial);
  return { h: { ...h, status, frames, frame, advertise, reply }, port, stop };
}

describe("HostCapabilityFeed forge gating and real @goat2/contracts-rs forge wire frames", () => {
  it("gates issue reads and routes the issue identity to the host", async () => {
    const { h, port, stop } = openForge(null);
    const issue = { host: "github.com", repository: "acme/web", number: 7 };
    await expect(port.getIssue!({ cwd: "/repo", issue })).rejects.toThrow();
    expect(h.frames("issue_get")).toHaveLength(0);
    h.advertise({ pullRequestMethods: ["issue_get"] });
    expect(port.supportsIssueGet?.()).toBe(true);
    const pending = port.getIssue!({ cwd: "/repo", issue });
    const frame = h.frame("issue_get");
    expect(frame.issue).toEqual(issue);
    const detail = { ...issue, url: "https://github.com/acme/web/issues/7", title: "Example", state: "open" as const, stateReason: null, body: "", commentCount: 0, author: null, labels: [], assignees: [] };
    h.reply(frame, { issue: detail });
    await expect(pending).resolves.toEqual(detail);
    stop();
  });
  it("requests the repository parent only from a supporting host", async () => {
    const { h, port, stop } = openForge({ pullRequestMethods: [] });
    await expect(port.getRepositoryParent!({ cwd: "/repo", threadId: "t1" })).rejects.toThrow();
    expect(h.sent.some((frame) => frame.type === "git_status")).toBe(false);
    h.advertise({ pullRequestMethods: ["git_repository_parent"] });
    const pending = port.getRepositoryParent!({ cwd: "/repo", threadId: "t1" });
    const frame = h.frame("git_status");
    expect(frame.includeRepositoryParent).toBe(true);
    h.reply(frame, { gitStatus: { ...SAMPLE_GIT_STATUS, repositoryParent: ["fork/project", "upstream/project"] } });
    await expect(pending).resolves.toEqual({ repository: "fork/project", parent: "upstream/project" });
    stop();
  });
  it("never sends new involvement values to an unknown peer or older host", async () => {
    const { h, port, stop } = openForge({ remotePanels: true, pullRequestMethods: ["pull_request_list_involvement"] });
    await expect(port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "assigned", limit: 20, machine: { nodeId: "peer", name: "Peer" } })).rejects.toThrow();
    expect(h.frames("pull_request_list")).toHaveLength(0);
    const local = port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "assigned", limit: 20 });
    const frame = h.frame("pull_request_list");
    expect(frame.involvement).toBe("assigned");
    h.reply(frame, emptyList());
    await local;
    h.advertise({ remotePanels: true, pullRequestMethods: [] });
    await expect(port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "mentions", limit: 20 })).rejects.toThrow();
    expect(h.frames("pull_request_list")).toHaveLength(1);
    stop();
  });
  it("omits list filters for a peer whose capability is unknown", async () => {
    const { h, port, stop } = openForge({ remotePanels: true, pullRequestMethods: ["pull_request_list_filters", "pull_request_list_advanced_filters_v2"] });
    const pending = port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "all", limit: 20, author: "alice", draft: false, review: "approved", checks: "passing", labels: ["bug", "needs review"], machine: { nodeId: "peer", name: "Peer" } });
    const frame = h.frame("pull_request_list");
    expect(frame.machine?.nodeId).toBe("peer");
    expect(frame).not.toHaveProperty("author");
    expect(frame).not.toHaveProperty("draft");
    expect(frame).not.toHaveProperty("review");
    expect(frame).not.toHaveProperty("checks");
    expect(frame).not.toHaveProperty("labels");
    h.reply(frame, emptyList());
    await pending;
    // Host status may advertise GH-20 without advertising the newer filter fields.
    h.advertise({ remotePanels: true, pullRequestMethods: ["pull_request_list_filters", "pull_request_list_advanced_filters"] });
    const older = port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "all", limit: 20, review: "approved", checks: "passing", labels: ["bug", "needs review"] });
    const olderFrame = h.frame("pull_request_list", -1);
    expect(olderFrame).not.toHaveProperty("review");
    expect(olderFrame).not.toHaveProperty("checks");
    expect(olderFrame).not.toHaveProperty("labels");
    h.reply(olderFrame, emptyList());
    await older;
    h.advertise({ remotePanels: true, pullRequestMethods: ["pull_request_list_filters", "pull_request_list_advanced_filters_v2"] });
    const local = port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "all", limit: 20, author: "alice", draft: false, review: "approved", checks: "passing", labels: ["bug", "needs review"] });
    const localFrame = h.frame("pull_request_list", -1);
    expect(localFrame).toMatchObject({ author: "alice", draft: false, review: "approved", checks: "passing", labels: ["bug", "needs review"] });
    h.reply(localFrame, emptyList());
    await local;
    stop();
  });
  it("requests template choices only when the host advertises the capability", async () => {
    const { h, port, stop } = openForge();
    expect(port.supportsPrTemplates?.()).toBe(false);
    await expect(port.getPrTemplates?.({ cwd: "/repo", threadId: "t1" })).rejects.toThrow();
    expect(h.sent.some((frame) => frame.type === "git_status")).toBe(false);
    h.advertise({ pullRequestMethods: ["git_create_pr_templates"] });
    expect(port.supportsPrTemplates?.()).toBe(true);
    const pending = port.getPrTemplates?.({ cwd: "/repo", threadId: "t1", baseBranch: "main" });
    const frame = h.frame("git_status");
    expect(frame.prTemplatesBase).toBe("main");
    expect(frame.prTemplatesTargetParent).toBeUndefined();
    h.reply(frame, { gitStatus: { ...SAMPLE_GIT_STATUS, prTemplates: [[".github/pull_request_template.md", "Body"]] } });
    await expect(pending).resolves.toEqual([{ path: ".github/pull_request_template.md", body: "Body" }]);
    await expect(port.getPrTemplates?.({ cwd: "/repo", targetParent: true })).rejects.toThrow();
    expect(h.frames("git_status")).toHaveLength(1);
    h.advertise({ pullRequestMethods: ["git_create_pr_templates", "git_create_pr_fork"] });
    const parent = port.getPrTemplates?.({ cwd: "/repo", targetParent: true });
    const parentFrame = h.frame("git_status", -1);
    expect(parentFrame).toMatchObject({ prTemplatesBase: "", prTemplatesTargetParent: true });
    h.reply(parentFrame, { gitStatus: { ...SAMPLE_GIT_STATUS, prTemplates: [] } });
    await expect(parent).resolves.toEqual([]);
    stop();
  });
  it("does not let an old PR detail read overwrite a live update", async () => {
    const { h, port, stop } = openForge();
    const input = { cwd: "/repo", pullRequest: prRef(7712), threadId: "t1", includeDetail: true };
    const stopPr = port.subscribePullRequest(input, () => {});
    const sub = h.frame("subscribe_pull_request");
    const old = port.getPullRequest(input);
    const frame = h.frame("pull_request_get");
    const fresh = { ...SAMPLE_DETAIL, summary: { ...SAMPLE_PR, title: "Fresh title" } };
    h.emit({ type: "pull_request_changed", subId: sub.subId, detail: fresh });
    h.reply(frame, { pullRequestDetail: SAMPLE_DETAIL });
    await expect(old).rejects.toThrow("changed while loading");
    await expect(port.getPullRequest(input)).resolves.toMatchObject({ summary: { title: "Fresh title" } });
    stopPr();
    stop();
  });
  it("bounds diff and file-content caches and keeps recently used entries", async () => {
    const { h, port, stop } = openForge({ pullRequestMethods: ["pull_request_diff", "pull_request_diff_file_contents"] });
    const fileScope = (path: string) => ({
      cwd: "/repo", pullRequest: prRef(1000 + Number(path.slice(5))), threadId: "t1",
    });
    const diff = async (path: string, answer: boolean) => {
      const before = h.sent.length;
      const pending = port.getPullRequestDiff?.({ ...fileScope(path), path });
      const frame = h.sent.at(-1);
      expect(h.sent.length > before).toBe(answer);
      if (answer && frame?.type === "pull_request_diff") h.reply(frame, { pullRequestDiff: { patch: path, truncated: false, nextCursor: null } });
      await expect(pending).resolves.toMatchObject({ patch: path });
    };
    for (let i = 0; i < 64; i++) await diff(`file-${i}`, true);
    await diff("file-0", false);
    await diff("file-64", true);
    await diff("file-0", false);
    await diff("file-1", true);
    const contents = async (path: string, answer: boolean) => {
      const before = h.sent.length;
      const pending = port.getPullRequestDiffFileContents?.({
        ...fileScope(path), commit: "abc", changeType: "change", oldPath: path, newPath: path,
      });
      const frame = h.sent.at(-1);
      expect(h.sent.length > before).toBe(answer);
      if (answer && frame?.type === "pull_request_diff_file_contents") h.reply(frame, { pullRequestDiffFileContents: { oldContents: path, newContents: path } });
      await expect(pending).resolves.toMatchObject({ oldContents: path });
    };
    for (let i = 0; i < 256; i++) await contents(`file-${i}`, true);
    await contents("file-0", false);
    await contents("file-256", true);
    await contents("file-0", false);
    await contents("file-1", true);
    const now = Date.now();
    const clock = vi.spyOn(Date, "now").mockReturnValue(now + 60_001);
    try {
      await diff("file-65", true);
      await diff("file-0", true);
      await contents("file-257", true);
      await contents("file-0", true);
    } finally {
      clock.mockRestore();
      stop();
    }
  });
  it("does not send diff frames without the advertised capability", async () => {
    const { h, port, stop } = openForge();
    expect(port.supportsPullRequestDiff?.()).toBe(false);
    await expect(port.getPullRequestDiff?.({ cwd: "/repo", pullRequest: prRef(7712) })).rejects.toThrow();
    expect(h.frames("pull_request_diff")).toHaveLength(0);
    stop();
  });
  it("gates and scopes PR file contents reads", async () => {
    const { h, port, stop } = openForge({ pullRequestMethods: ["pull_request_diff"] });
    const input = { cwd: "/repo", pullRequest: prRef(7712), threadId: "t1", changeType: "change" as const, oldPath: "a", newPath: "a", commit: "abc" };
    await expect(port.getPullRequestDiffFileContents?.(input)).rejects.toThrow();
    expect(h.frames("pull_request_diff_file_contents")).toHaveLength(0);
    h.advertise({ pullRequestMethods: ["pull_request_diff", "pull_request_diff_file_contents"] });
    const pending = port.getPullRequestDiffFileContents?.(input);
    const frame = h.frame("pull_request_diff_file_contents");
    expect(frame).toMatchObject({ threadId: "t1", commit: "abc", oldPath: "a", newPath: "a" });
    const value = { oldContents: "old", newContents: "new" };
    h.reply(frame, { pullRequestDiffFileContents: value });
    await expect(pending).resolves.toEqual(value);
    await expect(port.getPullRequestDiffFileContents?.(input)).resolves.toEqual(value);
    expect(h.frames("pull_request_diff_file_contents")).toHaveLength(1);
    const next = port.getPullRequestDiffFileContents?.({ ...input, cacheRevision: { baseSha: "base", headSha: "new-head" } });
    const frames = h.frames("pull_request_diff_file_contents");
    expect(frames).toHaveLength(2);
    const nextFrame = frames[1];
    if (nextFrame?.type !== "pull_request_diff_file_contents") throw new Error("missing second contents frame");
    expect(nextFrame).not.toHaveProperty("cacheRevision");
    h.reply(nextFrame, { pullRequestDiffFileContents: value });
    await expect(next).resolves.toEqual(value);
    stop();
  });
  it("scopes PR diff paging, revision and stale requests", async () => {
    const { h, port, stop } = openForge({ remotePanels: true, pullRequestMethods: ["pull_request_diff"] });
    const input = { cwd: "/repo", pullRequest: prRef(7712), threadId: "t1", machine: { nodeId: "peer", name: "Peer" } };
    const stopPr = port.subscribePullRequest(input, () => {});
    const sub = h.frame("subscribe_pull_request");
    const read = (args: Partial<Omit<CommandBody<"pull_request_diff">, "type">> = {}) =>
      port.getPullRequestDiff!({ ...input, ...args });
    const old = read();
    h.emit({ type: "pull_request_changed", subId: sub.subId, detail: SAMPLE_DETAIL });
    const fresh = read();
    const revision = { baseSha: "base", headSha: "head" };
    const page = read({ cursor: "p2", revision });
    const commit = read({ commit: "abc", path: "a.ts" });
    const frames = h.frames("pull_request_diff");
    expect(frames).toHaveLength(4);
    expect(frames[2]).toMatchObject({ cursor: "p2", revision, threadId: "t1", machine: { nodeId: "peer" } });
    expect(frames[3]).toMatchObject({ commit: "abc", path: "a.ts" });
    for (const index of [1, 2, 3, 0]) {
      const frame = frames[index];
      if (frame?.type === "pull_request_diff") h.reply(frame, { pullRequestDiff: { patch: String(index), truncated: false, nextCursor: null } });
    }
    await Promise.all([old, fresh, page, commit]);
    await expect(read()).resolves.toMatchObject({ patch: "1" });
    stopPr();
    stop();
  });
  it("does not join or cache a timeline read invalidated by a PR update", async () => {
    const { h, port, stop } = openForge({ pullRequestMethods: ["pull_request_timeline"] });
    const input = { cwd: "/repo", pullRequest: prRef(7712), threadId: "t1" };
    const stopPr = port.subscribePullRequest(input, () => {});
    const sub = h.frame("subscribe_pull_request");
    const before = port.getPullRequestTimeline?.(input);
    h.emit({ type: "pull_request_changed", subId: sub.subId, detail: SAMPLE_DETAIL });
    const after = port.getPullRequestTimeline?.(input);
    const frames = h.frames("pull_request_timeline");
    expect(frames).toHaveLength(2);
    const oldFrame = frames[0], newFrame = frames[1];
    if (oldFrame?.type !== "pull_request_timeline" || newFrame?.type !== "pull_request_timeline") throw new Error("missing timeline frames");
    const oldActivity = { comments: [], commentCount: 1, commentsTruncated: false, reviewThreads: [], commits: [] };
    const newActivity = { ...oldActivity, commentCount: 2 };
    h.reply(newFrame, { pullRequestTimeline: newActivity });
    await expect(after).resolves.toEqual(newActivity);
    h.reply(oldFrame, { pullRequestTimeline: oldActivity });
    await expect(before).resolves.toEqual(oldActivity);
    await expect(port.getPullRequestTimeline?.(input)).resolves.toEqual(newActivity);
    expect(h.frames("pull_request_timeline")).toHaveLength(2);
    stopPr();
    stop();
  });
  it("gates timeline frames on host advertisement, routes and caches scoped reads", async () => {
    const { h, port, stop } = openForge();
    expect(port.supportsPullRequestTimeline?.()).toBe(false);
    const input = { cwd: "/repo", pullRequest: prRef(7712), threadId: "t1", machine: { nodeId: "remote", name: "Remote" } };
    await expect(port.getPullRequestTimeline?.(input)).rejects.toThrow();
    expect(h.frames("pull_request_timeline")).toHaveLength(0);
    h.advertise({ remotePanels: true, pullRequestMethods: ["pull_request_timeline"] });
    expect(port.supportsPullRequestTimeline?.()).toBe(true);
    const first = port.getPullRequestTimeline?.(input);
    const frame = h.frame("pull_request_timeline");
    expect(frame.machine?.nodeId).toBe("remote");
    expect(frame.threadId).toBe("t1");
    const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] };
    h.reply(frame, { pullRequestTimeline: activity });
    await expect(first).resolves.toEqual(activity);
    await expect(port.getPullRequestTimeline?.(input)).resolves.toEqual(activity);
    expect(h.frames("pull_request_timeline")).toHaveLength(1);
    stop();
  });
  it("gates pull on host status and invalidates workspace after success", async () => {
    const { h, port, stop } = openForge();
    await expect(port.pullGit!({ cwd: "/repo", threadId: "t1" })).rejects.toThrow();
    h.advertise({ gitPull: true });
    const before = getWorkspaceMutationRevision("/repo");
    const result = port.pullGit!({ cwd: "/repo", threadId: "t1" });
    const frame = h.frame("git_pull");
    h.reply(frame, { gitPull: { status: "pulled", refName: "main", upstreamRef: "origin/main" } });
    await expect(result).resolves.toMatchObject({ status: "pulled" });
    expect(getWorkspaceMutationRevision("/repo")).toBeGreaterThan(before);
    stop();
  });
  it("a thread read that was in flight when a link change invalidated the thread neither fills the cache nor is joined", async () => {
    const { h, port, stop } = openForge();
    const answer = (index: number, pullRequest: PullRequestSummary | null) => {
      h.reply(h.frame("thread_pull_request", index), { threadPullRequest: { pullRequest } });
    };

    // A read starts while the PR is still linked; the person unlinks before it answers.
    const before = port.getThreadPullRequest({ threadId: "t1" });
    port.invalidateThreadPullRequest?.({ threadId: "t1" });
    const after = port.getThreadPullRequest({ threadId: "t1" });
    expect(h.frames("thread_pull_request")).toHaveLength(2);
    answer(0, SAMPLE_PR);
    answer(1, null);
    expect((await before).pullRequest?.number).toBe(7712);
    expect((await after).pullRequest).toBeNull();

    // The cache holds the answer given after the unlink.
    expect((await port.getThreadPullRequest({ threadId: "t1" })).pullRequest).toBeNull();
    expect(h.frames("thread_pull_request")).toHaveLength(2);
    stop();
  });

  it("coalesces identical list reads and preserves a structured rate limit", async () => {
    const { h, port, stop } = openForge();
    const input = { cwd: "/repo", state: "all" as const, involvement: "all" as const, limit: 20 };
    const a = port.listPullRequests(input);
    const b = port.listPullRequests({ limit: 20, involvement: "all", state: "all", cwd: "/repo" });
    const frames = h.frames("pull_request_list");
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

    feed.onFrame({ type: "host_status", subId: "sub-forge", forge: true } as unknown as HostFrame);
    expect(values.at(-1)).toBe(true);

    feed.onFrame({ type: "host_status", subId: "sub-forge" } as unknown as HostFrame);
    expect(values.at(-1)).toBe(false);

    feed.onClosed();
    expect(values.at(-1)).toBeNull();
    stop();
  });

  it("never sends forge commands while host_status.forge is absent or false", async () => {
    const { h, port, stop } = openForge(null);
    const beforeCount = h.sent.length;

    expect(port.isEnabled()).toBe(false);
    await expect(port.getGitStatus({ cwd: "/repo" })).rejects.toThrow(/not enabled/i);
    await expect(port.getThreadPullRequest({ threadId: "t1" })).resolves.toEqual({ pullRequest: null });
    await expect(
      port.getPullRequest({ cwd: "/repo", pullRequest: prRef(7712) }),
    ).rejects.toThrow(/not enabled/i);
    expect(h.sent.length).toBe(beforeCount);
    stop();
  });

  it("sends exact @goat2/contracts-rs git_status, git_run_action (prDraft), thread_pull_request, pull_request_get, and subscribe_pull_request frames", async () => {
    const { h, port, stop } = openForge(null);
    expect(h.status).toBeDefined();
    h.advertise();
    expect(port.isEnabled()).toBe(true);

    // 1. git_status sends exact fields (NO unknown `refresh` field!) and parses value.gitStatus.
    const statusPromise = port.getGitStatus({ cwd: "/repo", threadId: "t1", includePr: true });
    const gitStatusFrame = h.frame("git_status");
    expect(gitStatusFrame).toMatchObject({ type: "git_status", cwd: "/repo", threadId: "t1", includePr: true });
    expect("refresh" in (gitStatusFrame ?? {})).toBe(false);
    h.reply(gitStatusFrame, { gitStatus: SAMPLE_GIT_STATUS });
    await expect(statusPromise).resolves.toEqual(SAMPLE_GIT_STATUS);

    // 2. git_run_action sends `prDraft` (NOT `draft`!) and parses value.gitAction.
    const actionPromise = port.runGitAction({
      cwd: "/repo",
      action: "commit_push_pr",
      prDraft: true,
      threadId: "t1",
    });
    const actionFrame = h.frame("git_run_action");
    expect(actionFrame).toMatchObject({ type: "git_run_action", cwd: "/repo", action: "commit_push_pr", prDraft: true, threadId: "t1" });
    expect("draft" in (actionFrame ?? {})).toBe(false);
    h.reply(actionFrame, { gitAction: SAMPLE_GIT_ACTION });
    await expect(actionPromise).resolves.toEqual(SAMPLE_GIT_ACTION);

    // 3. thread_pull_request coalesces concurrent calls and caches for 15s unless refresh: true.
    const p1 = port.getThreadPullRequest({ threadId: "t1" });
    const p2 = port.getThreadPullRequest({ threadId: "t1" });
    const tprFrames = h.frames("thread_pull_request");
    expect(tprFrames).toHaveLength(1);
    h.reply(tprFrames[0], { threadPullRequest: { pullRequest: SAMPLE_PR, detail: SAMPLE_DETAIL } });
    const [r1, r2] = await Promise.all([p1, p2]);
    expect(r1.pullRequest?.number).toBe(7712);
    expect(r2.pullRequest?.number).toBe(7712);

    // Cached hit sends no second frame.
    await port.getThreadPullRequest({ threadId: "t1" });
    expect(h.frames("thread_pull_request")).toHaveLength(1);

    // 4. pull_request_get with refresh: true sends exact frame and parses pullRequest + pullRequestDetail.
    const prPromise = port.getPullRequest({
      cwd: "/repo",
      pullRequest: prRef(7712),
      includeDetail: true,
      refresh: true,
    });
    const prFrame = h.frame("pull_request_get");
    expect(prFrame).toMatchObject({
      type: "pull_request_get",
      cwd: "/repo",
      pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 },
      includeDetail: true,
      refresh: true,
    });
    h.reply(prFrame, { pullRequest: SAMPLE_PR, pullRequestDetail: SAMPLE_DETAIL });
    const got = await prPromise;
    expect(got.summary.number).toBe(7712);
    expect(got.detail?.headSha).toBe("abcdef1234567");

    // 5. subscribe_pull_request sends ClientFrame and receives HostFrame pull_request_changed.
    const updates: PullRequestDetail[] = [];
    const beforeVersion = port.getVersion();
    const stopSub = port.subscribePullRequest(
      { cwd: "/repo", pullRequest: prRef(7712), threadId: "t1" },
      (detail) => updates.push(detail),
    );
    const subFrame = h.frame("subscribe_pull_request");
    expect(subFrame).toBeDefined();
    const updatedDetail: PullRequestDetail = {
      ...SAMPLE_DETAIL,
      summary: { ...SAMPLE_PR, checksState: "failing" },
    };
    h.emit({ type: "pull_request_changed", subId: subFrame.subId, detail: updatedDetail });
    expect(updates).toHaveLength(1);
    expect(updates[0]?.summary.checksState).toBe("failing");
    expect(port.getVersion()).toBeGreaterThan(beforeVersion);
    stopSub();
    expect(h.sent.some((f) => f.type === "unsubscribe")).toBe(true);

    stop();
  });

  it("notifies subscribers and bumps workspace mutation revision on commit git actions", async () => {
    let notifications = 0;
    const { h, port, stop } = openForge({}, () => { notifications += 1; });

    const cwd = "/repo-commit-notify";
    const versionBefore = port.getVersion();
    const notificationsBefore = notifications;
    const mutationBefore = getWorkspaceMutationRevision(cwd);

    const commitPromise = port.runGitAction({ cwd, action: "commit", threadId: "t1" });
    const commitFrame = h.frame("git_run_action");
    expect(commitFrame).toMatchObject({ type: "git_run_action", cwd, action: "commit", threadId: "t1" });
    h.reply(commitFrame, {
      gitAction: {
        action: "commit",
        branch: { status: "skipped_not_requested" },
        commit: { status: "created", commitSha: "def5678", subject: "chore: local commit" },
        push: { status: "skipped_not_requested" },
        pr: { status: "skipped_not_requested" },
      },
    });
    await expect(commitPromise).resolves.toMatchObject({ action: "commit" });
    expect(port.getVersion()).toBeGreaterThan(versionBefore);
    expect(notifications).toBeGreaterThan(notificationsBefore);
    expect(getWorkspaceMutationRevision(cwd)).toBeGreaterThan(mutationBefore);
    stop();
  });

  it("propagates subscribe_pull_request error frames to onError cleanly", () => {
    const { h, port, stop } = openForge();

    const errors: Error[] = [];
    const stopSub = port.subscribePullRequest(
      { cwd: "/repo", pullRequest: prRef(7712) },
      () => {},
      (err) => errors.push(err),
    );
    const subFrame = h.frame("subscribe_pull_request");
    expect(subFrame).toBeDefined();
    h.emit({ type: "error", subId: subFrame.subId, code: "not_available", message: "Forge token expired" });
    expect(errors).toHaveLength(1);
    expect(errors[0]?.message).toBe("Forge token expired");

    const unsubBefore = h.frames("unsubscribe").length;
    stopSub();
    // Refused subscription is already closed on the host; cleanup must not send an orphan unsubscribe.
    expect(h.frames("unsubscribe")).toHaveLength(unsubBefore);
    stop();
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
    const { h, port, stop } = openForge();

    const pr1: PullRequestSummary = { ...SAMPLE_PR, number: 123, headBranch: "feat/one", checksState: "passing" };
    const pr2: PullRequestSummary = { ...SAMPLE_PR, number: 124, headBranch: "feat/two", checksState: "pending" };
    const pr3: PullRequestSummary = { ...SAMPLE_PR, number: 125, headBranch: "feat/three", checksState: "passing" };

    const tprPromise = port.getThreadPullRequest({ threadId: "t-multi" });
    const tprFrame = h.frame("thread_pull_request");
    expect(tprFrame).toBeDefined();
    h.reply(tprFrame, { threadPullRequest: { pullRequest: pr1, pullRequests: [pr1, pr2, pr3] } });
    const initial = await tprPromise;
    expect(initial.pullRequests?.map((pr) => pr.number)).toEqual([123, 124, 125]);

    // Live pull_request_changed for PR #124 updates PR #124 while preserving #123 and #125.
    const stopSub = port.subscribePullRequest(
      { cwd: "/repo", pullRequest: prRef(124), threadId: "t-multi" },
      () => {},
    );
    const subFrame = h.frame("subscribe_pull_request");
    h.emit({
      type: "pull_request_changed",
      subId: subFrame.subId,
      detail: { summary: { ...pr2, checksState: "failing" } },
    });

    const afterLive = await port.getThreadPullRequest({ threadId: "t-multi" });
    expect(afterLive.pullRequest?.number).toBe(123);
    expect(afterLive.pullRequests?.map((pr) => `${pr.number}:${pr.checksState}`)).toEqual([
      "123:passing",
      "124:failing",
      "125:passing",
    ]);

    // pull_request_get refresh for PR #125 updates PR #125 inside cached threadPullRequest too.
    const getPromise = port.getPullRequest({ cwd: "/repo", pullRequest: prRef(125), refresh: true });
    h.reply(h.frame("pull_request_get"), { pullRequest: { ...pr3, state: "merged" } });
    await getPromise;

    const afterGet = await port.getThreadPullRequest({ threadId: "t-multi" });
    expect(afterGet.pullRequests?.map((pr) => `${pr.number}:${pr.state}`)).toEqual([
      "123:open",
      "124:open",
      "125:merged",
    ]);

    stopSub();
    stop();
  });

  it("uses subscribe_vcs_status when host_status.vcsLiveStatus is true, bumps mutations on same-line-count revisions, serves live cache, and routes refreshUpstream through vcs_refresh_upstream", async () => {
    const { h, port, stop } = openForge(null);
    const hostStatusSub = h.status;
    expect(hostStatusSub).toBeDefined();
    h.emit({
      type: "host_status",
      subId: hostStatusSub.subId,
      pressure: { level: "ok", since: "2026-12-04T00:00:00Z", reasons: [], loadPerCore: null, eventLoopDelayMs: null },
      disk: { level: "ok", since: "2026-12-04T00:00:00Z", availableBytes: 100, totalBytes: 200 },
      admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
      forge: true,
      vcsLiveStatus: true,
    });

    const { subscribeWorkspaceMutation, getWorkspaceMutationRevision } = await import("./forgePort.ts");
    let notifications = 0;
    const stopWatch = subscribeWorkspaceMutation("/repo-live", () => {
      notifications += 1;
    }, h.client);

    const vcsSub = h.frame("subscribe_vcs_status");
    expect(vcsSub).toBeDefined();
    expect(h.sent.some((f) => f.type === "subscribe_workspace")).toBe(false);

    const statusBase = {
      isRepo: true,
      hasPrimaryRemote: true,
      isDefaultRef: true,
      refName: "main",
      hasUpstream: true,
      aheadCount: 0,
      behindCount: 0,
      aheadOfDefaultCount: 0,
      hasWorkingTreeChanges: true,
      workingTree: {
        files: [{ path: "src/nested/file.txt", insertions: 1, deletions: 1 }],
        insertions: 1,
        deletions: 1,
      },
      branchChanges: { baseRef: null, insertions: 1, deletions: 1 },
      pr: null,
    };

    function update(revision: number, updateKind: "snapshot" | "local" | "remote", status = statusBase) {
      h.emit({ type: "vcs_status_changed", subId: vcsSub.subId, cwd: "/repo-live", revision, updateKind, status });
    }

    // Initial snapshot caches live status without firing a spurious mutation notification.
    update(1, "snapshot");
    expect(notifications).toBe(0);

    // Same-line-count edit advances revision and immediately bumps workspace mutation revision.
    const revBefore = getWorkspaceMutationRevision("/repo-live");
    update(2, "local");
    expect(notifications).toBe(1);
    expect(getWorkspaceMutationRevision("/repo-live")).toBe(revBefore + 1);

    // Remote push updates the live cache without a git_status RPC.
    update(3, "remote", { ...statusBase, behindCount: 1 });
    expect(notifications).toBe(2);
    const read = { cwd: "/repo-live", includePr: false, includeBranchChanges: true };
    const cached = await port.getGitStatus(read);
    expect(cached.behindCount).toBe(1);
    expect(h.frames("git_status")).toHaveLength(0);

    // Explicit refreshUpstream routes through vcs_refresh_upstream RPC.
    const refreshPromise = port.getGitStatus({ ...read, refreshUpstream: true });
    const refreshReq = h.frame("vcs_refresh_upstream");
    expect(refreshReq).toBeDefined();
    h.reply(refreshReq, { gitStatus: { ...statusBase, behindCount: 2 } });
    const refreshed = await refreshPromise;
    expect(refreshed.behindCount).toBe(2);

    stopWatch();
    expect(h.sent.some((f) => f.type === "unsubscribe" && vcsSub?.type === "subscribe_vcs_status" && f.subId === vcsSub.subId)).toBe(true);
    stop();
  });

  it("reads applied PR labels via listPullRequestLabels without requiring mutation capabilities and caches them", async () => {
    const { h, port, stop } = openForge({ pullRequestMethods: ["pull_request_label_candidates"] });

    expect(port.supportsPullRequestLabels?.()).toBe(true);
    const ref = prRef(418);
    const reqA = port.listPullRequestLabels?.({ cwd: "/repo", pullRequest: ref });
    const reqB = port.listPullRequestLabels?.({ cwd: "/repo", pullRequest: ref });
    const frames = h.frames("pull_request_label_candidates");
    expect(frames).toHaveLength(1);
    h.reply(frames[0], {
      pullRequestLabelCandidates: {
        candidates: [
          { name: "auth", color: "0E8A16", description: null, isApplied: true },
          { name: "unused", color: "CCCCCC", description: null, isApplied: false },
        ],
        truncated: false,
      },
    });
    await expect(reqA).resolves.toEqual([{ name: "auth", color: "0E8A16" }]);
    await expect(reqB).resolves.toEqual([{ name: "auth", color: "0E8A16" }]);

    // Cached second read sends zero extra RPCs.
    await expect(port.listPullRequestLabels?.({ cwd: "/repo", pullRequest: ref })).resolves.toEqual([
      { name: "auth", color: "0E8A16" },
    ]);
    expect(h.frames("pull_request_label_candidates")).toHaveLength(1);
    // Write-gated candidate read still enforces stale_capability without getPrCapabilities.
    await expect(
      port.getPrLabelCandidates?.({ cwd: "/repo", pullRequest: ref, input: {} }),
    ).rejects.toMatchObject({ reason: "stale_capability" });
    stop();
  });

  it("evicts oldest entries from labelCache once the 256-entry LRU cap is exceeded", async () => {
    const { h, port, stop } = openForge({ pullRequestMethods: ["pull_request_label_candidates"] });

    const loadPr = async (num: number) => {
      const p = port.listPullRequestLabels?.({ cwd: "/repo", pullRequest: prRef(num) });
      const frame = h.sent.at(-1);
      if (frame?.type === "pull_request_label_candidates") {
        h.reply(frame, {
          pullRequestLabelCandidates: {
            candidates: [{ name: `lbl-${num}`, color: "0E8A16", description: null, isApplied: true }],
            truncated: false,
          },
        });
      }
      return p;
    };

    for (let n = 1; n <= 260; n += 1) {
      await loadPr(n);
    }
    const countAfter260 = h.frames("pull_request_label_candidates").length;
    expect(countAfter260).toBe(260);

    // Recent PR #260 stays cached (0 extra RPCs).
    await expect(port.listPullRequestLabels?.({ cwd: "/repo", pullRequest: prRef(260) }))
      .resolves.toEqual([{ name: "lbl-260", color: "0E8A16" }]);
    expect(h.frames("pull_request_label_candidates").length).toBe(260);

    // Oldest PR #1 was evicted past 256 cap -> re-reading sends a new RPC.
    await loadPr(1);
    expect(h.frames("pull_request_label_candidates").length).toBe(261);
    stop();
  });
});
