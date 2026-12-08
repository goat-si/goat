// Rich demo Pull Requests fixtures for browser demo scenes (?fake=1NEM-1 / ?fake=demo / prototype).
// Provides 4 realistic PRs with distinct authors, crisp circular avatars, Markdown bodies, labels,
// checks, reviewers, diff stats, and timeline comments so Pulls renders a complete inbox + reader.
import type {
  PullRequestActivity,
  PullRequestActor,
  PullRequestDetail,
  PullRequestLabelCandidate,
  PullRequestSummary,
} from "@goat2/contracts-rs";

function avatarSvg(initials: string, bg: string, fg: string): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 40 40"><rect width="40" height="40" rx="20" fill="${bg}"/><text x="20" y="25" text-anchor="middle" font-family="-apple-system,system-ui,sans-serif" font-size="14" font-weight="600" fill="${fg}">${initials}</text></svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

const AUTHOR_JUN: PullRequestActor = {
  login: "jun",
  name: "Jun Park",
  avatarUrl: avatarSvg("JP", "#1F2937", "#F9FAFB"),
};
const AUTHOR_MIRA: PullRequestActor = {
  login: "mira",
  name: "Mira Chen",
  avatarUrl: avatarSvg("MC", "#3730A3", "#EEF2FF"),
};
const AUTHOR_SAM: PullRequestActor = {
  login: "sam",
  name: "Sam Rivera",
  avatarUrl: avatarSvg("SR", "#065F46", "#ECFDF5"),
};
const AUTHOR_ALEX: PullRequestActor = {
  login: "alexk",
  name: "Alex Kim",
  avatarUrl: null,
};

export interface DemoForgePullRequestsScene {
  readonly cwd?: string;
  readonly host: string;
  readonly repository: string;
  readonly items: PullRequestSummary[];
  readonly issues: import("@goat2/contracts-rs").IssueDetail[];
  readonly details: Record<number, PullRequestDetail>;
  readonly issueComments?: Record<number, import("@goat2/contracts-rs").IssueCommentPage>;
  readonly baseBranches: Record<number, string[]>;
  readonly labels: Record<number, ReadonlyArray<PullRequestLabelCandidate>>;
  readonly assignees: Record<number, import("@goat2/contracts-rs").PullRequestAssigneeCandidate[]>;
  readonly milestones: Record<number, import("../v1/seam/goat2/forge/forgePrActionsPort.ts").MilestoneCandidates>;
  readonly timelines: Record<number, PullRequestActivity>;
  readonly viewedFiles: Record<number, import("@goat2/contracts-rs").PullRequestViewedFiles>;
  readonly diffs: Record<number, import("@goat2/contracts-rs").PullRequestDiffResult>;
  readonly authoredNumbers: ReadonlyArray<number>;
  readonly reviewingNumbers: ReadonlyArray<number>;
}

function minusMinutes(nowMs: number, minutes: number): string {
  return new Date(nowMs - minutes * 60_000).toISOString();
}

export function demoForgePullRequests(nowIso: string): DemoForgePullRequestsScene {
  const nowMs = Number.isFinite(Date.parse(nowIso)) ? Date.parse(nowIso) : Date.parse("2026-11-28T15:41:00Z");
  const host = "github.com";
  const repository = "goat-si/goat";

  const pr7712: PullRequestSummary = {
    host,
    repository,
    number: 7712,
    url: `https://${host}/${repository}/pull/7712`,
    state: "open",
    title: "Isolate per-account provider model lists with resilient cache fallback",
    headBranch: "feat/provider-account-model-cache",
    baseBranch: "main",
    isDraft: false,
    updatedAt: minusMinutes(nowMs, 18),
    syncedAt: nowIso,
    author: AUTHOR_JUN,
    additions: 342,
    deletions: 68,
    changedFiles: 8,
    reviewDecision: "approved",
    checksState: "passing",
    mergeability: "mergeable",
    labels: [{ name: "providers", color: "0E8A16" }, { name: "ux", color: "1D76DB" }, { name: "high-priority", color: "D93F0B" }],
  };

  const pr7709: PullRequestSummary = {
    host,
    repository,
    number: 7709,
    url: `https://${host}/${repository}/pull/7709`,
    state: "open",
    title: "Eliminate right-panel vertical shift during background PR status checks",
    headBranch: "fix/right-panel-pr-loading-shift",
    baseBranch: "main",
    isDraft: false,
    updatedAt: minusMinutes(nowMs, 52),
    syncedAt: nowIso,
    author: AUTHOR_MIRA,
    additions: 48,
    deletions: 19,
    changedFiles: 3,
    reviewDecision: "review-required",
    checksState: "pending",
    mergeability: "mergeable",
    viewerReviewRequested: true,
  };

  const pr7704: PullRequestSummary = {
    host,
    repository,
    number: 7704,
    url: `https://${host}/${repository}/pull/7704`,
    state: "open",
    title: "Add keyboard triage and density switcher to Pull Requests inbox",
    headBranch: "feat/pulls-inbox-keyboard-density",
    baseBranch: "main",
    isDraft: false,
    updatedAt: minusMinutes(nowMs, 165),
    syncedAt: nowIso,
    author: AUTHOR_SAM,
    additions: 518,
    deletions: 142,
    changedFiles: 12,
    reviewDecision: "changes-requested",
    checksState: "failing",
    mergeability: "mergeable",
    viewerReviewRequested: true,
  };

  const pr7698: PullRequestSummary = {
    host,
    repository,
    number: 7698,
    url: `https://${host}/${repository}/pull/7698`,
    state: "open",
    title: "Streamline worktree cleanup preview copy and snapshot retention notes",
    headBranch: "chore/worktree-cleanup-copy",
    baseBranch: "main",
    isDraft: true,
    updatedAt: minusMinutes(nowMs, 420),
    syncedAt: nowIso,
    author: AUTHOR_ALEX,
    additions: 94,
    deletions: 31,
    changedFiles: 4,
    checksState: "passing",
    mergeability: "mergeable",
  };

  const details: Record<number, PullRequestDetail> = {
    7712: {
      summary: pr7712,
      mergeQueue: { enabled: true, autoMergeAllowed: false, entryState: null },
      requiredContexts: ["web / typecheck", "release / publish"],
      requiredPolicy: { state: "complete", contexts: [{ name: "web / typecheck", appId: null }, { name: "release / publish", appId: null }], checkApps: [] },
      maintainerCanModify: true,
      canEditMaintainerEdits: true,
      mergeStateStatus: "BEHIND",
      behindBy: 2,
      closingIssues: { totalCount: 1, issues: [{ number: 7688, title: "Keep provider caches isolated", state: "open", url: "https://github.com/goat-si/goat/issues/7688", repository: "goat-si/goat" }] },
      headSha: "c9f84b2a19d4e7a203b8c1f40f91a82a10d3e4f2",
      body: [
        "## Summary",
        "Keeps per-account provider model lists isolated across multiple configured instances and preserves the last known good catalog when an account refresh transiently fails.",
        "",
        "### Key Changes",
        "- Scoped cached model descriptors by `instanceId` rather than driver kind so Personal and Work accounts never overwrite one another.",
        "- Retained the previous non-empty model list on transient probe errors while surfacing a non-blocking status warning.",
        "- Added unit coverage for multi-account refresh races and offline fallback recovery.",
        "",
        "### Verification",
        "- `pnpm --filter @goat2/web exec vitest run src/providers/` — 81 passed",
        "- Verified rapid switching across accounts in Settings > Providers.",
      ].join("\n"),
      reviewers: [AUTHOR_MIRA, AUTHOR_SAM],
      checks: [
        { name: "web / typecheck", status: "success", description: "TypeScript passed", url: "https://github.com/goat-si/goat/actions/runs/91001", required: true },
        { name: "web / unit tests", status: "success", description: "81 tests passed", url: "https://github.com/goat-si/goat/actions/runs/91002", required: true },
        { name: "ratchets & i18n", status: "success", description: "All ratchets within budget", url: "https://github.com/goat-si/goat/actions/runs/91003", required: true },
        { name: "bundle build", status: "success", description: "Production Vite bundle built", url: "https://github.com/goat-si/goat/actions/runs/91004", required: false },
      ],
      mergeCapabilities: { merge: true, squash: true, rebase: true },
    },
    7709: {
      summary: pr7709,
      headSha: "8d12a7e041f0b8c9d4e3a210f6e5c4b3a2d1e0f9",
      body: [
        "## Root Cause",
        "Rendering a separate `Loading pull request…` row between `Changes (Uncommitted)` and the resource bar shifted the right inspector height on every background `git_status` poll.",
        "",
        "## Fix",
        "- `GitBranchPrRow` returns `null` while loading without an existing PR (0.0px vertical height shift).",
        "- Moves a quiet `12px` inline spinner inside the existing `Changes (Uncommitted)` row right beside the diff counts.",
      ].join("\n"),
      reviewers: [AUTHOR_JUN],
      checks: [
        { name: "web / typecheck", status: "success", description: "TypeScript passed", url: "https://github.com/goat-si/goat/actions/runs/91011", required: true },
        { name: "forge / unit tests", status: "success", description: "27 tests passed", url: "https://github.com/goat-si/goat/actions/runs/91012", required: true },
        { name: "browser / visual layout", status: "pending", description: "Running Chromium check", url: "https://github.com/goat-si/goat/actions/runs/91013", required: true },
      ],
      mergeCapabilities: { merge: true, squash: true, rebase: false },
    },
    7704: {
      summary: pr7704,
      headSha: "3a71c5f9e2b4d6a8c0e1f2a3b4c5d6e7f8a9b0c1",
      body: [
        "## Overview",
        "Upgrades the Pull Requests view into a high-density inbox with split reader, `J`/`K` keyboard triage, author avatars, description excerpts, and a persisted Detailed / Compact density switcher.",
        "",
        "### Open Follow-up",
        "- One snapshot assertion in `PullsScreen.browser.test.tsx` needs updating after the Summary tab description-first reorder.",
      ].join("\n"),
      reviewers: [AUTHOR_JUN, AUTHOR_MIRA],
      checks: [
        { name: "web / unit tests", status: "failure", description: "1 test failed in PullsScreen", url: "https://github.com/goat-si/goat/actions/runs/91021/job/42", required: true },
        { name: "web / typecheck", status: "success", description: "TypeScript passed", url: "https://github.com/goat-si/goat/actions/runs/91022", required: true },
        { name: "ratchets & i18n", status: "success", description: "All 9 locales synced", url: "https://github.com/goat-si/goat/actions/runs/91023", required: true },
      ],
      mergeCapabilities: { merge: true, squash: true, rebase: true },
    },
    7698: {
      summary: pr7698,
      headSha: "1f4e8b2c7d9a3e5f6a1b2c3d4e5f6a7b8c9d0e1f",
      body: [
        "## Summary",
        "Clarifies the 24-hour preview window and manual confirmation copy for worktree cleanup so users understand which snapshots are preserved before archiving.",
      ].join("\n"),
      reviewers: [],
      checks: [
        { name: "web / typecheck", status: "success", description: "TypeScript passed", url: "https://github.com/goat-si/goat/actions/runs/91031", required: true },
        { name: "i18n completeness", status: "success", description: "9 locales verified", url: "https://github.com/goat-si/goat/actions/runs/91032", required: true },
      ],
      mergeCapabilities: { merge: false, squash: true, rebase: false },
    },
  };

  const labels: Record<number, ReadonlyArray<PullRequestLabelCandidate>> = {
    7712: [
      { name: "providers", color: "0E8A16", description: "Provider runtime and accounts", isApplied: true },
      { name: "ux", color: "1D76DB", description: "User experience improvements", isApplied: true },
      { name: "high-priority", color: "D93F0B", description: "Priority fix for upcoming release", isApplied: true },
    ],
    7709: [
      { name: "forge", color: "5319E7", description: "Git and pull request controls", isApplied: true },
      { name: "bug", color: "D73A4A", description: "Something is not working", isApplied: true },
    ],
    7704: [
      { name: "pulls", color: "0075CA", description: "Pull requests workspace", isApplied: true },
      { name: "feature", color: "0E8A16", description: "New capability", isApplied: true },
      { name: "needs-fixes", color: "FBCA04", description: "Waiting on review follow-ups", isApplied: true },
      { name: "keyboard", color: "6E7781", description: "Keyboard navigation", isApplied: true },
    ],
    7698: [
      { name: "worktrees", color: "0E8A16", description: "Worktree lifecycle", isApplied: true },
      { name: "copy", color: "6E7781", description: "UI copy and localization", isApplied: true },
    ],
  };

  const timelines: Record<number, PullRequestActivity> = {
    7712: {
      author: AUTHOR_JUN,
      reviewers: [AUTHOR_MIRA, AUTHOR_SAM],
      comments: [
        {
          id: "demo-c-7712-1",
          kind: "review",
          author: AUTHOR_MIRA,
          body: "Tested switching between Personal and Work accounts offline — cached model lists stayed completely intact. LGTM!",
          createdAt: minusMinutes(nowMs, 24),
          url: `https://${host}/${repository}/pull/7712#pullrequestreview-101`,
          path: null,
          reviewState: "APPROVED",
          canEdit: false,
          reactions: [{ content: "thumbs-up", count: 2, actors: ["jun", "sam"], viewerHasReacted: true }],
        },
      ],
      commentCount: 1,
      commentsTruncated: false,
      reviewThreads: [],
      commits: [
        { oid: "c9f84b2a19d4e7a203b8c1f40f91a82a10d3e4f2", messageHeadline: "feat(providers): key model catalog cache by instanceId", committedDate: minusMinutes(nowMs, 45) },
      ],
    },
    7709: {
      author: AUTHOR_MIRA,
      reviewers: [AUTHOR_JUN],
      comments: [
        {
          id: "demo-c-7709-1",
          kind: "issue-comment",
          author: AUTHOR_JUN,
          body: "Confirmed 0.0px height delta while `git_status` retries. Waiting on the visual layout job to finish.",
          createdAt: minusMinutes(nowMs, 15),
          url: `https://${host}/${repository}/pull/7709#issuecomment-201`,
          path: null,
          reviewState: null,
          canEdit: true,
        },
      ],
      commentCount: 1,
      commentsTruncated: false,
      reviewThreads: [],
      commits: [
        { oid: "8d12a7e041f0b8c9d4e3a210f6e5c4b3a2d1e0f9", messageHeadline: "fix(forge): inline PR loading spinner in Changes row", committedDate: minusMinutes(nowMs, 60) },
      ],
    },
    7704: {
      author: AUTHOR_SAM,
      reviewers: [AUTHOR_JUN, AUTHOR_MIRA],
      comments: [
        {
          id: "demo-c-7704-1",
          kind: "review",
          author: AUTHOR_MIRA,
          body: "Love the split reader and description-first summary. Please update the browser test expectation for the new section order.",
          createdAt: minusMinutes(nowMs, 90),
          url: `https://${host}/${repository}/pull/7704#pullrequestreview-301`,
          path: null,
          reviewState: "CHANGES_REQUESTED",
          canEdit: false,
        },
      ],
      commentCount: 1,
      commentsTruncated: false,
      reviewThreads: [
        {
          id: "demo-t-7704-1", path: "apps/web/src/v1/seam/goat2/forge/PullsScreen.browser.test.tsx", line: 42, side: "right", isResolved: false, isOutdated: false,
          comments: [{ id: "demo-tc-7704-1", author: AUTHOR_MIRA, body: "The snapshot now reads the description first:\n\n```suggestion\n  expect(summary.firstChild).toHaveTextContent(\"Description\");\n```", createdAt: minusMinutes(nowMs, 30), url: `https://${host}/${repository}/pull/7704#discussion_r301` }],
        },
      ],
      commits: [
        { oid: "3a71c5f9e2b4d6a8c0e1f2a3b4c5d6e7f8a9b0c1", messageHeadline: "feat(pulls): density toggle, avatars, and keyboard triage", committedDate: minusMinutes(nowMs, 180) },
      ],
    },
    7698: {
      author: AUTHOR_ALEX,
      reviewers: [],
      comments: [],
      commentCount: 0,
      commentsTruncated: false,
      reviewThreads: [],
      commits: [
        { oid: "1f4e8b2c7d9a3e5f6a1b2c3d4e5f6a7b8c9d0e1f", messageHeadline: "chore(worktrees): clarify cleanup preview retention copy", committedDate: minusMinutes(nowMs, 430) },
      ],
    },
  };

  return {
    cwd: "/Users/jun/code/goat",
    host,
    repository,
    items: [pr7712, pr7709, pr7704, pr7698],
    issues: [{ host, repository, number: 7688, url: `https://${host}/${repository}/issues/7688`, title: "Keep provider caches isolated", state: "open", stateReason: null, body: "Provider caches should remain scoped to the selected account.\n\n**Acceptance:** changing accounts must not reuse stale models.", commentCount: 1, author: { ...AUTHOR_JUN, name: AUTHOR_JUN.name ?? null, avatarUrl: null }, labels: [{ name: "providers", color: "0E8A16" }, { name: "bug", color: "D93F0B" }], assignees: [{ ...AUTHOR_MIRA, name: AUTHOR_MIRA.name ?? null, avatarUrl: null }] }],
    issueComments: { 7688: { items: [{ id: 1, url: `https://${host}/${repository}/issues/7688#issuecomment-1`, body: "I can reproduce this when switching accounts. The cache key needs the account identity.", createdAt: "2026-12-07T10:00:00Z", author: { ...AUTHOR_MIRA, name: AUTHOR_MIRA.name ?? null, avatarUrl: null } }], hasOlder: false, page: 1 } },
    details: Object.fromEntries(Object.entries(details).map(([number, detail]) => [number, { ...detail, assignees: number === "7712" ? [AUTHOR_MIRA] : [AUTHOR_JUN], milestone: { current: number === "7712" ? { number: 1, title: "Winter release", description: "Finish the release", dueOn: null } : null } }])),
    baseBranches: { 7712: ["main", "release", "goat2"] },
    labels,
    assignees: Object.fromEntries([7712, 7709, 7704, 7698].map((number) => [number, [AUTHOR_JUN, AUTHOR_MIRA, AUTHOR_SAM].map((actor, index) => ({ id: actor.login, login: actor.login, name: actor.name ?? null, avatarUrl: null, isAssigned: index === (number === 7712 ? 1 : 0) }))])),
    milestones: Object.fromEntries([7712, 7709, 7704, 7698].map((number) => [number, { candidates: [{ number: 1, title: "Winter release", description: "Finish the release", dueOn: null, isCurrent: number === 7712 }, { number: 2, title: "Next release", description: null, dueOn: null, isCurrent: false }], truncated: false }])),
    timelines,
    viewedFiles: { 7712: { files: [{ path: "src/review.ts", state: "viewed" }, { path: "src/panel.tsx", state: "dismissed" }], truncated: false } },
    diffs: { 7712: { patch: "diff --git a/src/review.ts b/src/review.ts\n--- a/src/review.ts\n+++ b/src/review.ts\n@@ -1 +1 @@\n-export const ready = false;\n+export const ready = true;\ndiff --git a/src/panel.tsx b/src/panel.tsx\n--- a/src/panel.tsx\n+++ b/src/panel.tsx\n@@ -1 +1 @@\n-return null;\n+return <Panel />;\n", truncated: false, nextCursor: null } },
    authoredNumbers: [7712],
    reviewingNumbers: [7709, 7704],
  };
}
