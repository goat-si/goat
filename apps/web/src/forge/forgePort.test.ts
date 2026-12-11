import { describe, expect, it, vi } from "vitest";
import type {
  ClientFrame,
  GitActionResult,
  GitStatusResult,
  HostFrame,
  PullRequestDetail,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import { HostCapabilityFeed } from "../host/computerUsePermissions.ts";
import { createHostForgePort, resolveThreadPullRequests } from "./forgePort.ts";
import { makeHarness } from "./forgePortTestHarness.ts";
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


describe("HostCapabilityFeed forge gating and real @goat2/contracts-rs forge wire frames", () => {
  it("gates issue reads and routes the issue identity to the host", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client); const stop = port.subscribe(() => {});
    const status = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (status?.type !== "subscribe_host_status") throw new Error("missing status");
    const issue = { host: "github.com", repository: "acme/web", number: 7 };
    await expect(port.getIssue!({ cwd: "/repo", issue })).rejects.toThrow();
    expect(h.sent.filter((entry) => entry.type === "issue_get")).toHaveLength(0);
    h.emit({ type: "host_status", subId: status.subId, forge: true, pullRequestMethods: ["issue_get"] } as unknown as HostFrame);
    expect(port.supportsIssueGet?.()).toBe(true);
    const pending = port.getIssue!({ cwd: "/repo", issue });
    const frame = h.sent.find((entry) => entry.type === "issue_get");
    if (frame?.type !== "issue_get") throw new Error("missing issue frame");
    expect(frame.issue).toEqual(issue);
    const detail = { ...issue, url: "https://github.com/acme/web/issues/7", title: "Example", state: "open" as const, stateReason: null, body: "", commentCount: 0, author: null, labels: [], assignees: [] };
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { issue: detail } });
    await expect(pending).resolves.toEqual(detail); stop();
  });
  it("requests the repository parent only from a supporting host", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const status = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (status?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: status.subId, forge: true, pullRequestMethods: [] } as unknown as HostFrame);
    await expect(port.getRepositoryParent!({ cwd: "/repo", threadId: "t1" })).rejects.toThrow();
    expect(h.sent.some((frame) => frame.type === "git_status")).toBe(false);
    h.emit({ type: "host_status", subId: status.subId, forge: true, pullRequestMethods: ["git_repository_parent"] } as unknown as HostFrame);
    const pending = port.getRepositoryParent!({ cwd: "/repo", threadId: "t1" });
    const frame = h.sent.find((entry) => entry.type === "git_status");
    if (frame?.type !== "git_status") throw new Error("missing parent request");
    expect(frame.includeRepositoryParent).toBe(true);
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitStatus: { ...SAMPLE_GIT_STATUS, repositoryParent: ["fork/project", "upstream/project"] } } });
    await expect(pending).resolves.toEqual({ repository: "fork/project", parent: "upstream/project" });
    stop();
  });
  it("never sends new involvement values to an unknown peer or older host", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const status = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (status?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: status.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_list_involvement"] } as unknown as HostFrame);
    await expect(port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "assigned", limit: 20, machine: { nodeId: "peer", name: "Peer" } })).rejects.toThrow();
    expect(h.sent.filter((entry) => entry.type === "pull_request_list")).toHaveLength(0);
    const local = port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "assigned", limit: 20 });
    const frame = h.sent.find((entry) => entry.type === "pull_request_list");
    if (frame?.type !== "pull_request_list") throw new Error("missing list frame");
    expect(frame.involvement).toBe("assigned");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestList: { scopeId: "s", host: "github.com", repository: "a/b", items: [], truncated: false, continues: false } } });
    await local;
    h.emit({ type: "host_status", subId: status.subId, forge: true, remotePanels: true, pullRequestMethods: [] } as unknown as HostFrame);
    await expect(port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "mentions", limit: 20 })).rejects.toThrow();
    expect(h.sent.filter((entry) => entry.type === "pull_request_list")).toHaveLength(1);
    stop();
  });
  it("omits list filters for a peer whose capability is unknown", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const status = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (status?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: status.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_list_filters", "pull_request_list_advanced_filters_v2"] } as unknown as HostFrame);
    const pending = port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "all", limit: 20, author: "alice", draft: false, review: "approved", checks: "passing", labels: ["bug", "needs review"], machine: { nodeId: "peer", name: "Peer" } });
    const frame = h.sent.find((entry) => entry.type === "pull_request_list");
    if (frame?.type !== "pull_request_list") throw new Error("missing list frame");
    expect(frame.machine?.nodeId).toBe("peer");
    expect(frame).not.toHaveProperty("author");
    expect(frame).not.toHaveProperty("draft");
    expect(frame).not.toHaveProperty("review");
    expect(frame).not.toHaveProperty("checks");
    expect(frame).not.toHaveProperty("labels");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestList: { scopeId: "s", host: "github.com", repository: "a/b", items: [], truncated: false, continues: false } } });
    await pending;
    // Host status may advertise GH-20 without advertising the newer filter fields.
    h.emit({ type: "host_status", subId: status.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_list_filters", "pull_request_list_advanced_filters"] } as unknown as HostFrame);
    const older = port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "all", limit: 20, review: "approved", checks: "passing", labels: ["bug", "needs review"] });
    const olderFrame = h.sent.filter((entry) => entry.type === "pull_request_list").at(-1);
    if (olderFrame?.type !== "pull_request_list") throw new Error("missing list frame");
    expect(olderFrame).not.toHaveProperty("review");
    expect(olderFrame).not.toHaveProperty("checks");
    expect(olderFrame).not.toHaveProperty("labels");
    h.emit({ type: "command_result", reqId: olderFrame.reqId, ok: true, value: { pullRequestList: { scopeId: "s", host: "github.com", repository: "a/b", items: [], truncated: false, continues: false } } });
    await older;
    h.emit({ type: "host_status", subId: status.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_list_filters", "pull_request_list_advanced_filters_v2"] } as unknown as HostFrame);
    const local = port.listPullRequests!({ cwd: "/repo", state: "all", involvement: "all", limit: 20, author: "alice", draft: false, review: "approved", checks: "passing", labels: ["bug", "needs review"] });
    const localFrame = h.sent.filter((entry) => entry.type === "pull_request_list").at(-1);
    if (localFrame?.type !== "pull_request_list") throw new Error("missing local list frame");
    expect(localFrame).toMatchObject({ author: "alice", draft: false, review: "approved", checks: "passing", labels: ["bug", "needs review"] });
    h.emit({ type: "command_result", reqId: localFrame.reqId, ok: true, value: { pullRequestList: { scopeId: "s", host: "github.com", repository: "a/b", items: [], truncated: false, continues: false } } });
    await local;
    stop();
  });
  it("requests template choices only when the host advertises the capability", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
    expect(port.supportsPrTemplates?.()).toBe(false);
    await expect(port.getPrTemplates?.({ cwd: "/repo", threadId: "t1" })).rejects.toThrow();
    expect(h.sent.some((frame) => frame.type === "git_status")).toBe(false);
    h.emit({ type: "host_status", subId: sub.subId, forge: true, pullRequestMethods: ["git_create_pr_templates"] } as unknown as HostFrame);
    expect(port.supportsPrTemplates?.()).toBe(true);
    const pending = port.getPrTemplates?.({ cwd: "/repo", threadId: "t1", baseBranch: "main" });
    const frame = h.sent.find((entry) => entry.type === "git_status");
    if (frame?.type !== "git_status") throw new Error("missing template read");
    expect(frame.prTemplatesBase).toBe("main");
    expect(frame.prTemplatesTargetParent).toBeUndefined();
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitStatus: { ...SAMPLE_GIT_STATUS, prTemplates: [[".github/pull_request_template.md", "Body"]] } } });
    await expect(pending).resolves.toEqual([{ path: ".github/pull_request_template.md", body: "Body" }]);
    await expect(port.getPrTemplates?.({ cwd: "/repo", targetParent: true })).rejects.toThrow();
    expect(h.sent.filter((entry) => entry.type === "git_status")).toHaveLength(1);
    h.emit({ type: "host_status", subId: sub.subId, forge: true, pullRequestMethods: ["git_create_pr_templates", "git_create_pr_fork"] } as unknown as HostFrame);
    const parent = port.getPrTemplates?.({ cwd: "/repo", targetParent: true });
    const parentFrame = h.sent.filter((entry) => entry.type === "git_status").at(-1);
    if (parentFrame?.type !== "git_status") throw new Error("missing parent template read");
    expect(parentFrame).toMatchObject({ prTemplatesBase: "", prTemplatesTargetParent: true });
    h.emit({ type: "command_result", reqId: parentFrame.reqId, ok: true, value: { gitStatus: { ...SAMPLE_GIT_STATUS, prTemplates: [] } } });
    await expect(parent).resolves.toEqual([]);
    stop();
  });
  it("does not let an old PR detail read overwrite a live update", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const hostSub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (hostSub?.type !== "subscribe_host_status") throw new Error("missing host status");
    h.emit({ type: "host_status", subId: hostSub.subId, forge: true } as unknown as HostFrame);
    const input = { cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 }, threadId: "t1", includeDetail: true };
    const stopPr = port.subscribePullRequest(input, () => {});
    const sub = h.sent.find((frame) => frame.type === "subscribe_pull_request");
    if (sub?.type !== "subscribe_pull_request") throw new Error("missing PR subscription");
    const old = port.getPullRequest(input);
    const frame = h.sent.find((entry) => entry.type === "pull_request_get");
    if (frame?.type !== "pull_request_get") throw new Error("missing PR read");
    const fresh = { ...SAMPLE_DETAIL, summary: { ...SAMPLE_PR, title: "Fresh title" } };
    h.emit({ type: "pull_request_changed", subId: sub.subId, detail: fresh });
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDetail: SAMPLE_DETAIL } });
    await expect(old).rejects.toThrow("changed while loading");
    await expect(port.getPullRequest(input)).resolves.toMatchObject({ summary: { title: "Fresh title" } });
    stopPr(); stop();
  });
  it("bounds diff and file-content caches and keeps recently used entries", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: true, pullRequestMethods: ["pull_request_diff", "pull_request_diff_file_contents"] } as unknown as HostFrame);
    const base = { cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 }, threadId: "t1" };
    const diff = async (path: string, answer: boolean) => {
      const before = h.sent.length;
      const pending = port.getPullRequestDiff?.({ ...base, pullRequest: { ...base.pullRequest, number: 1000 + Number(path.slice(5)) }, path });
      const frame = h.sent.at(-1);
      expect(h.sent.length > before).toBe(answer);
      if (answer && frame?.type === "pull_request_diff") h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDiff: { patch: path, truncated: false, nextCursor: null } } });
      await expect(pending).resolves.toMatchObject({ patch: path });
    };
    for (let i = 0; i < 64; i++) await diff(`file-${i}`, true);
    await diff("file-0", false);
    await diff("file-64", true);
    await diff("file-0", false);
    await diff("file-1", true);
    const contents = async (path: string, answer: boolean) => {
      const before = h.sent.length;
      const pending = port.getPullRequestDiffFileContents?.({ ...base, pullRequest: { ...base.pullRequest, number: 1000 + Number(path.slice(5)) }, commit: "abc", changeType: "change", oldPath: path, newPath: path });
      const frame = h.sent.at(-1);
      expect(h.sent.length > before).toBe(answer);
      if (answer && frame?.type === "pull_request_diff_file_contents") h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDiffFileContents: { oldContents: path, newContents: path } } });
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
    } finally { clock.mockRestore(); stop(); }
  });
  // Older hosts decode the diff frame with closed fields and refuse an unknown mergeProof, which would fail the whole
  // diff; the web asks for the hazard report only where the host says it understands it.
  it("asks for the merge hazard report only from a local host that advertises it", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    const sentDiff = async (input: { readonly number: number; readonly machine?: { readonly nodeId: string; readonly name: string } }) => {
      const pending = port.getPullRequestDiff?.({ cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: input.number }, mergeProof: true, ...(input.machine ? { machine: input.machine } : {}) });
      const frame = h.sent.at(-1);
      if (frame?.type !== "pull_request_diff") throw new Error("missing diff frame");
      h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDiff: { patch: "", truncated: false, nextCursor: null } } });
      await pending;
      return frame as { readonly mergeProof?: boolean };
    };
    h.emit({ type: "host_status", subId: sub.subId, forge: true, pullRequestMethods: ["pull_request_diff"] } as unknown as HostFrame);
    expect((await sentDiff({ number: 1 })).mergeProof).toBeUndefined();
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_diff", "pull_request_diff_merge_proof"] } as unknown as HostFrame);
    expect((await sentDiff({ number: 2 })).mergeProof).toBe(true);
    // Another machine's host may be older than this one: its diff is read without the report.
    expect((await sentDiff({ number: 3, machine: { nodeId: "peer-a", name: "Peer A" } })).mergeProof).toBeUndefined();
    stop();
  });
  it("does not send diff frames without the advertised capability", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
    expect(port.supportsPullRequestDiff?.()).toBe(false);
    await expect(port.getPullRequestDiff?.({ cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 } })).rejects.toThrow();
    expect(h.sent.filter((entry) => entry.type === "pull_request_diff")).toHaveLength(0);
    stop();
  });
  it("gates and scopes PR file contents reads", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing status");
    h.emit({ type: "host_status", subId: sub.subId, forge: true, pullRequestMethods: ["pull_request_diff"] } as unknown as HostFrame);
    const input = { cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 }, threadId: "t1", changeType: "change" as const, oldPath: "a", newPath: "a", commit: "abc" };
    await expect(port.getPullRequestDiffFileContents?.(input)).rejects.toThrow();
    expect(h.sent.filter((frame) => frame.type === "pull_request_diff_file_contents")).toHaveLength(0);
    h.emit({ type: "host_status", subId: sub.subId, forge: true, pullRequestMethods: ["pull_request_diff", "pull_request_diff_file_contents"] } as unknown as HostFrame);
    const pending = port.getPullRequestDiffFileContents?.(input);
    const frame = h.sent.find((entry) => entry.type === "pull_request_diff_file_contents");
    if (frame?.type !== "pull_request_diff_file_contents") throw new Error("missing contents frame");
    expect(frame).toMatchObject({ threadId: "t1", commit: "abc", oldPath: "a", newPath: "a" });
    const value = { oldContents: "old", newContents: "new" };
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDiffFileContents: value } });
    await expect(pending).resolves.toEqual(value);
    await expect(port.getPullRequestDiffFileContents?.(input)).resolves.toEqual(value);
    expect(h.sent.filter((entry) => entry.type === "pull_request_diff_file_contents")).toHaveLength(1);
    const next = port.getPullRequestDiffFileContents?.({ ...input, cacheRevision: { baseSha: "base", headSha: "new-head" } });
    const frames = h.sent.filter((entry) => entry.type === "pull_request_diff_file_contents");
    expect(frames).toHaveLength(2);
    const nextFrame = frames[1];
    if (nextFrame?.type !== "pull_request_diff_file_contents") throw new Error("missing second contents frame");
    expect(nextFrame).not.toHaveProperty("cacheRevision");
    h.emit({ type: "command_result", reqId: nextFrame.reqId, ok: true, value: { pullRequestDiffFileContents: value } });
    await expect(next).resolves.toEqual(value);
    stop();
  });
  it("scopes PR diff paging, revision and stale requests", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const status = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (status?.type !== "subscribe_host_status") throw new Error("missing status subscription");
    h.emit({ type: "host_status", subId: status.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_diff"] } as unknown as HostFrame);
    const input = { cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 }, threadId: "t1", machine: { nodeId: "peer", name: "Peer" } };
    const stopPr = port.subscribePullRequest(input, () => {});
    const sub = h.sent.find((frame) => frame.type === "subscribe_pull_request");
    if (sub?.type !== "subscribe_pull_request") throw new Error("missing PR subscription");
    const read = (args: Record<string, unknown> = {}) => (port as unknown as { getPullRequestDiff: (args: unknown) => Promise<unknown> }).getPullRequestDiff({ ...input, ...args });
    const old = read();
    h.emit({ type: "pull_request_changed", subId: sub.subId, detail: SAMPLE_DETAIL });
    const fresh = read();
    const revision = { baseSha: "base", headSha: "head" };
    const page = read({ cursor: "p2", revision });
    const commit = read({ commit: "abc", path: "a.ts" });
    const frames = h.sent.filter((frame) => frame.type === "pull_request_diff");
    expect(frames).toHaveLength(4);
    expect(frames[2]).toMatchObject({ cursor: "p2", revision, threadId: "t1", machine: { nodeId: "peer" } });
    expect(frames[3]).toMatchObject({ commit: "abc", path: "a.ts" });
    for (const index of [1, 2, 3, 0]) {
      const frame = frames[index];
      if (frame?.type === "pull_request_diff") h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDiff: { patch: String(index), truncated: false, nextCursor: null } } });
    }
    await Promise.all([old, fresh, page, commit]);
    await expect(read()).resolves.toMatchObject({ patch: "1" });
    stopPr(); stop();
  });
  it("does not join or cache a timeline read invalidated by a PR update", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const statusSub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (statusSub?.type !== "subscribe_host_status") throw new Error("missing host status subscription");
    h.emit({ type: "host_status", subId: statusSub.subId, forge: true, pullRequestMethods: ["pull_request_timeline"] } as unknown as HostFrame);
    const input = { cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 }, threadId: "t1" };
    const stopPr = port.subscribePullRequest(input, () => {});
    const sub = h.sent.find((frame) => frame.type === "subscribe_pull_request");
    if (sub?.type !== "subscribe_pull_request") throw new Error("missing PR subscription");
    const before = port.getPullRequestTimeline?.(input);
    h.emit({ type: "pull_request_changed", subId: sub.subId, detail: SAMPLE_DETAIL });
    const after = port.getPullRequestTimeline?.(input);
    const frames = h.sent.filter((frame) => frame.type === "pull_request_timeline");
    expect(frames).toHaveLength(2);
    const oldFrame = frames[0], newFrame = frames[1];
    if (oldFrame?.type !== "pull_request_timeline" || newFrame?.type !== "pull_request_timeline") throw new Error("missing timeline frames");
    const oldActivity = { comments: [], commentCount: 1, commentsTruncated: false, reviewThreads: [], commits: [] };
    const newActivity = { ...oldActivity, commentCount: 2 };
    h.emit({ type: "command_result", reqId: newFrame.reqId, ok: true, value: { pullRequestTimeline: newActivity } });
    await expect(after).resolves.toEqual(newActivity);
    h.emit({ type: "command_result", reqId: oldFrame.reqId, ok: true, value: { pullRequestTimeline: oldActivity } });
    await expect(before).resolves.toEqual(oldActivity);
    await expect(port.getPullRequestTimeline?.(input)).resolves.toEqual(newActivity);
    expect(h.sent.filter((frame) => frame.type === "pull_request_timeline")).toHaveLength(2);
    stopPr(); stop();
  });
  it("gates timeline frames on host advertisement, routes and caches scoped reads", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((frame) => frame.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing subscription");
    h.emit({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
    expect(port.supportsPullRequestTimeline?.()).toBe(false);
    const input = { cwd: "/repo", pullRequest: { host: "github.com", repository: "goat-si/goat", number: 7712 }, threadId: "t1", machine: { nodeId: "remote", name: "Remote" } };
    await expect(port.getPullRequestTimeline?.(input)).rejects.toThrow();
    expect(h.sent.filter((frame) => frame.type === "pull_request_timeline")).toHaveLength(0);
    h.emit({ type: "host_status", subId: sub.subId, forge: true, remotePanels: true, pullRequestMethods: ["pull_request_timeline"] } as unknown as HostFrame);
    expect(port.supportsPullRequestTimeline?.()).toBe(true);
    const first = port.getPullRequestTimeline?.(input);
    const frame = h.sent.find((entry) => entry.type === "pull_request_timeline");
    if (frame?.type !== "pull_request_timeline") throw new Error("missing timeline frame");
    expect(frame.machine?.nodeId).toBe("remote");
    expect(frame.threadId).toBe("t1");
    const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] };
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestTimeline: activity } });
    await expect(first).resolves.toEqual(activity);
    await expect(port.getPullRequestTimeline?.(input)).resolves.toEqual(activity);
    expect(h.sent.filter((entry) => entry.type === "pull_request_timeline")).toHaveLength(1);
    stop();
  });
  it("gates pull on host status and invalidates workspace after success", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (sub?.type !== "subscribe_host_status") throw new Error("missing host status subscription");
    h.emit({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
    await expect(port.pullGit!({ cwd: "/repo", threadId: "t1" })).rejects.toThrow();
    h.emit({ type: "host_status", subId: sub.subId, forge: true, gitPull: true } as unknown as HostFrame);
    const before = getWorkspaceMutationRevision("/repo");
    const result = port.pullGit!({ cwd: "/repo", threadId: "t1" });
    const frame = h.sent.find((f) => f.type === "git_pull");
    if (frame?.type !== "git_pull") throw new Error("missing git_pull frame");
    h.emit({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitPull: { status: "pulled", refName: "main", upstreamRef: "origin/main" } } });
    await expect(result).resolves.toMatchObject({ status: "pulled" });
    expect(getWorkspaceMutationRevision("/repo")).toBeGreaterThan(before);
    stop();
  });
  it("a thread read that was in flight when a link change invalidated the thread neither fills the cache nor is joined", async () => {
    const h = makeHarness(); h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (sub?.type === "subscribe_host_status") h.emit({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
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
    if (sub?.type === "subscribe_host_status") h.emit({ type: "host_status", subId: sub.subId, forge: true } as unknown as HostFrame);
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

    feed.onFrame({ type: "host_status", subId: "sub-forge", forge: true } as unknown as HostFrame);
    expect(values.at(-1)).toBe(true);

    feed.onFrame({ type: "host_status", subId: "sub-forge" } as unknown as HostFrame);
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
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as unknown as HostFrame);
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
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as unknown as HostFrame);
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
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as unknown as HostFrame);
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
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as unknown as HostFrame);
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

  it("uses subscribe_vcs_status when host_status.vcsLiveStatus is true, bumps mutations on same-line-count revisions, serves live cache, and routes refreshUpstream through vcs_refresh_upstream", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    const unsubPort = port.subscribe(() => {});
    const hostStatusSub = h.sent.find((f) => f.type === "subscribe_host_status");
    expect(hostStatusSub).toBeDefined();
    if (hostStatusSub?.type === "subscribe_host_status") {
      h.emit({
        type: "host_status",
        subId: hostStatusSub.subId,
        pressure: { level: "ok", since: "2026-12-04T00:00:00Z", reasons: [], loadPerCore: null, eventLoopDelayMs: null },
        disk: { level: "ok", since: "2026-12-04T00:00:00Z", availableBytes: 100, totalBytes: 200 },
        admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
        forge: true,
        vcsLiveStatus: true,
      });
    }

    const { subscribeWorkspaceMutation, getWorkspaceMutationRevision } = await import("./forgePort.ts");
    let notifications = 0;
    const stopWatch = subscribeWorkspaceMutation("/repo-live", () => {
      notifications += 1;
    }, h.client);

    const vcsSub = h.sent.find((f) => f.type === "subscribe_vcs_status");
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

    if (vcsSub?.type === "subscribe_vcs_status") {
      // Initial snapshot caches live status without firing a spurious mutation notification.
      h.emit({
        type: "vcs_status_changed",
        subId: vcsSub.subId,
        cwd: "/repo-live",
        revision: 1,
        updateKind: "snapshot",
        status: statusBase,
      });
      expect(notifications).toBe(0);

      // Same-line-count edit advances revision (1 -> 2) and immediately bumps workspace mutation revision.
      const revBefore = getWorkspaceMutationRevision("/repo-live");
      h.emit({
        type: "vcs_status_changed",
        subId: vcsSub.subId,
        cwd: "/repo-live",
        revision: 2,
        updateKind: "local",
        status: statusBase,
      });
      expect(notifications).toBe(1);
      expect(getWorkspaceMutationRevision("/repo-live")).toBe(revBefore + 1);

      // Remote push advances revision (2 -> 3) with behindCount: 1; getGitStatus hits live cache with 0 git_status RPCs!
      h.emit({
        type: "vcs_status_changed",
        subId: vcsSub.subId,
        cwd: "/repo-live",
        revision: 3,
        updateKind: "remote",
        status: { ...statusBase, behindCount: 1 },
      });
      expect(notifications).toBe(2);
      const cached = await port.getGitStatus({ cwd: "/repo-live", includePr: false, includeBranchChanges: true });
      expect(cached.behindCount).toBe(1);
      expect(h.sent.filter((f) => f.type === "git_status")).toHaveLength(0);
    }

    // Explicit refreshUpstream routes through vcs_refresh_upstream RPC.
    const refreshPromise = port.getGitStatus({
      cwd: "/repo-live",
      includePr: false,
      includeBranchChanges: true,
      refreshUpstream: true,
    });
    const refreshReq = h.sent.find((f) => f.type === "vcs_refresh_upstream");
    expect(refreshReq).toBeDefined();
    if (refreshReq?.type === "vcs_refresh_upstream") {
      h.emit({
        type: "command_result",
        reqId: refreshReq.reqId,
        ok: true,
        value: { gitStatus: { ...statusBase, behindCount: 2 } },
      });
    }
    const refreshed = await refreshPromise;
    expect(refreshed.behindCount).toBe(2);

    stopWatch();
    expect(h.sent.some((f) => f.type === "unsubscribe" && vcsSub?.type === "subscribe_vcs_status" && f.subId === vcsSub.subId)).toBe(true);
    unsubPort();
  });

  it("reads applied PR labels via listPullRequestLabels without requiring mutation capabilities and caches them", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (sub?.type === "subscribe_host_status") {
      h.emit({
        type: "host_status",
        subId: sub.subId,
        forge: true,
        pullRequestMethods: ["pull_request_label_candidates"],
      } as unknown as HostFrame);
    }

    expect(port.supportsPullRequestLabels?.()).toBe(true);
    const ref = { host: "github.com", repository: "goat-si/goat", number: 418 };
    const reqA = port.listPullRequestLabels?.({ cwd: "/repo", pullRequest: ref });
    const reqB = port.listPullRequestLabels?.({ cwd: "/repo", pullRequest: ref });
    const frames = h.sent.filter((f) => f.type === "pull_request_label_candidates");
    expect(frames).toHaveLength(1);
    if (frames[0]?.type === "pull_request_label_candidates") {
      h.emit({
        type: "command_result",
        reqId: frames[0].reqId,
        ok: true,
        value: {
          pullRequestLabelCandidates: {
            candidates: [
              { name: "auth", color: "0E8A16", description: null, isApplied: true },
              { name: "unused", color: "CCCCCC", description: null, isApplied: false },
            ],
            truncated: false,
          },
        },
      });
    }
    await expect(reqA).resolves.toEqual([{ name: "auth", color: "0E8A16" }]);
    await expect(reqB).resolves.toEqual([{ name: "auth", color: "0E8A16" }]);

    // Cached second read sends zero extra RPCs.
    await expect(port.listPullRequestLabels?.({ cwd: "/repo", pullRequest: ref })).resolves.toEqual([
      { name: "auth", color: "0E8A16" },
    ]);
    expect(h.sent.filter((f) => f.type === "pull_request_label_candidates")).toHaveLength(1);
    // Write-gated candidate read still enforces stale_capability without getPrCapabilities.
    await expect(
      port.getPrLabelCandidates?.({ cwd: "/repo", pullRequest: ref, input: {} }),
    ).rejects.toMatchObject({ reason: "stale_capability" });
    stop();
  });

  it("evicts oldest entries from labelCache once the 256-entry LRU cap is exceeded", async () => {
    const h = makeHarness();
    h.open();
    const port = createHostForgePort(h.client);
    const stop = port.subscribe(() => {});
    const sub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (sub?.type === "subscribe_host_status") {
      h.emit({
        type: "host_status",
        subId: sub.subId,
        forge: true,
        pullRequestMethods: ["pull_request_label_candidates"],
      } as unknown as HostFrame);
    }

    const loadPr = async (num: number) => {
      const p = port.listPullRequestLabels?.({
        cwd: "/repo",
        pullRequest: { host: "github.com", repository: "goat-si/goat", number: num },
      });
      const frame = h.sent.at(-1);
      if (frame?.type === "pull_request_label_candidates") {
        h.emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: {
            pullRequestLabelCandidates: {
              candidates: [{ name: `lbl-${num}`, color: "0E8A16", description: null, isApplied: true }],
              truncated: false,
            },
          },
        });
      }
      return p;
    };

    for (let n = 1; n <= 260; n += 1) {
      await loadPr(n);
    }
    const countAfter260 = h.sent.filter((f) => f.type === "pull_request_label_candidates").length;
    expect(countAfter260).toBe(260);

    // Recent PR #260 stays cached (0 extra RPCs).
    await expect(
      port.listPullRequestLabels?.({
        cwd: "/repo",
        pullRequest: { host: "github.com", repository: "goat-si/goat", number: 260 },
      }),
    ).resolves.toEqual([{ name: "lbl-260", color: "0E8A16" }]);
    expect(h.sent.filter((f) => f.type === "pull_request_label_candidates").length).toBe(260);

    // Oldest PR #1 was evicted past 256 cap -> re-reading sends a new RPC.
    await loadPr(1);
    expect(h.sent.filter((f) => f.type === "pull_request_label_candidates").length).toBe(261);
    stop();
  });
});
