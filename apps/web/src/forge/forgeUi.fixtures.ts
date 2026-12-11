// Shared fixtures for the forge UI tests: a sample open PR, its detail, and an in-memory ForgePort.
import type { GitStatusResult, PullRequestDetail, PullRequestSummary } from "@goat2/contracts-rs";
import type { ForgeGitActionInput, ForgePort } from "./forgePort.ts";

export const PR_OPEN: PullRequestSummary = {
  host: "github.com",
  repository: "goat-si/goat",
  number: 7712,
  url: "https://github.com/goat-si/goat/pull/7712",
  state: "open",
  title: "S12 forge UI slice",
  headBranch: "goat2_neon_s12_forge_ui",
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-01T08:00:00Z",
  syncedAt: "2026-12-01T08:00:00Z",
  author: { login: "jun", name: "Jun", avatarUrl: null },
  additions: 340,
  deletions: 12,
  changedFiles: 8,
  checksState: "failing",
  reviewDecision: "approved",
  mergeability: "mergeable",
};

export const PR_DETAIL: PullRequestDetail = {
  summary: PR_OPEN,
  requiredPolicy: { state: "complete", contexts: [], checkApps: [] },
  body: "Lifts GitActionsControl, PR chip, and Pull Requests tab.",
  headSha: "deadbeef1234",
  reviewers: [{ login: "reviewer", name: "Reviewer", avatarUrl: null }],
  checks: [
    { name: "typecheck", status: "success", description: "TypeScript passed", url: "https://ci.example/tc" },
    { name: "unit-tests", status: "failure", description: "1 test failed", url: "https://ci.example/ut" },
  ],
  mergeCapabilities: { merge: true, squash: true, rebase: true },
};

export function createTestForgePort(options: {
  enabled: boolean;
  gitStatus?: GitStatusResult;
  threadPr?: PullRequestSummary | null;
  detail?: PullRequestDetail;
  onGitAction?: (input: ForgeGitActionInput) => void;
}): ForgePort {
  const gitStatus: GitStatusResult = options.gitStatus ?? {
    isRepo: true,
    refName: "goat2_neon_s12_forge_ui",
    isDefaultRef: false,
    hasUpstream: true,
    hasPrimaryRemote: true,
    aheadCount: 1,
    behindCount: 0,
    aheadOfDefaultCount: 1,
    hasWorkingTreeChanges: true,
    workingTree: {
      rootPath: "/repo",
      files: [
        { path: "apps/web/src/App.tsx", insertions: 12, deletions: 2 },
        { path: "apps/web/src/forge.ts", insertions: 88, deletions: 0 },
      ],
      insertions: 100,
      deletions: 2,
    },
    pr: null,
  };
  return {
    isEnabled: () => options.enabled,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus: async () => gitStatus,
    initGit: async (input) => ({ cwd: input.cwd }),
    runGitAction: async (input) => {
      options.onGitAction?.(input);
      const createsPr = input.action === "create_pr" || input.action === "commit_push_pr";
      return {
        action: input.action,
        branch: input.featureBranch ? { status: "created", name: "feat/auto" } : { status: "skipped_not_requested" },
        commit:
          input.action === "commit" || input.action === "commit_push" || input.action === "commit_push_pr"
            ? { status: "created", commitSha: "abc1234", subject: input.commitMessage ?? "Auto commit" }
            : { status: "skipped_not_requested" },
        push:
          input.action === "commit"
            ? { status: "skipped_not_requested" }
            : { status: "pushed", branch: "goat2_neon_s12_forge_ui" },
        pr: createsPr
          ? { status: "created", number: PR_OPEN.number, url: PR_OPEN.url, summary: PR_OPEN }
          : { status: "skipped_not_requested" },
      };
    },
    getThreadPullRequest: async () => {
      const pr = options.threadPr === undefined ? PR_OPEN : options.threadPr;
      return {
        pullRequest: pr,
        ...(pr && options.detail ? { detail: options.detail } : {}),
      };
    },
    getPullRequest: async () => {
      const detail = options.detail ?? PR_DETAIL;
      return { summary: detail.summary, detail };
    },
    subscribePullRequest: () => () => {},
  };
}
