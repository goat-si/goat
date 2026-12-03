// Pure list, filter, sort, grouping, and error-classification logic for the GOAT 2 Pulls screen.
// Adapted from GOAT 1 `apps/web/src/components/pullRequest/{pullRequestList.logic,pullRequestListOptions}.ts`
// (T3 Code / goat-si, MIT) to `@goat2/contracts-rs` `PullRequestSummary` / `PullRequestListResult`.
import type {
  Project,
  PullRequestInvolvement,
  PullRequestListCursor,
  PullRequestListState,
  PullRequestSummary,
} from "@goat2/contracts-rs";
import { pullRequestKey, summaryToRef } from "./forgePort.ts";

export type PullRequestSortOption =
  | "ready"
  | "blocked"
  | "updated"
  | "newest"
  | "oldest"
  | "largest"
  | "smallest";

export type PullRequestDraftFilter = "all" | "only" | "hide";
export type PullRequestReviewFilter =
  | "all"
  | "approved"
  | "changes-requested"
  | "review-required"
  | "none";
export type PullRequestChecksFilter = "all" | "passing" | "failing" | "pending";

export interface PullRequestScreenFilters {
  readonly state: PullRequestListState;
  readonly involvement: PullRequestInvolvement;
  readonly sort: PullRequestSortOption;
  readonly query: string;
  readonly projectId: string;
  readonly host: string;
  readonly draft: PullRequestDraftFilter;
  readonly review: PullRequestReviewFilter;
  readonly checks: PullRequestChecksFilter;
}

export const DEFAULT_PULL_REQUEST_FILTERS: PullRequestScreenFilters = {
  state: "open",
  involvement: "all",
  sort: "ready",
  query: "",
  projectId: "",
  host: "",
  draft: "all",
  review: "all",
  checks: "all",
};

export interface WorkspacePullRequestProject {
  readonly id: string;
  readonly title: string;
  readonly workspaceRoot: string;
}

export interface ListedPullRequest {
  readonly key: string;
  readonly summary: PullRequestSummary;
  readonly projectId: string;
  readonly projectTitle: string;
  readonly cwd: string;
}

export interface ProjectPullRequestError {
  readonly projectId: string;
  readonly projectTitle: string;
  readonly cwd: string;
  readonly message: string;
  readonly code: string;
  readonly reason: string;
}

export interface ProjectPullRequestPageState {
  readonly projectId: string;
  readonly projectTitle: string;
  readonly cwd: string;
  readonly host: string;
  readonly repository: string;
  readonly continues: boolean;
  readonly truncated: boolean;
  readonly nextCursor?: PullRequestListCursor | undefined;
}

export interface PullRequestGroup {
  readonly key: string;
  readonly label: string;
  readonly entries: ReadonlyArray<ListedPullRequest>;
}

/** Max page size permitted by `crates/goat2-contracts/src/subscribe.rs` (`limit: 1..=50`). */
export const PULL_REQUEST_LIST_PAGE_LIMIT = 50;

function normalizeRoot(root: string): string {
  const trimmed = root.trim();
  return trimmed.length > 1 ? trimmed.replace(/\/+$/, "") : trimmed;
}

/** Deduplicates active registered workspace projects by normalized `workspaceRoot` so each folder is queried once. */
export function dedupeWorkspaceProjects(
  projects: ReadonlyArray<Pick<Project, "id" | "title" | "workspaceRoot" | "archivedAt" | "deletedAt">>,
): ReadonlyArray<WorkspacePullRequestProject> {
  const seen = new Set<string>();
  const result: WorkspacePullRequestProject[] = [];
  for (const project of projects) {
    if (project.deletedAt != null || project.archivedAt != null) continue;
    const normalized = normalizeRoot(project.workspaceRoot);
    if (!normalized || seen.has(normalized)) continue;
    seen.add(normalized);
    result.push({
      id: project.id,
      title: project.title,
      workspaceRoot: project.workspaceRoot,
    });
  }
  return result;
}

function parseTimestamp(iso: string | null | undefined): number {
  if (!iso) return 0;
  const parsed = Date.parse(iso);
  return Number.isFinite(parsed) ? parsed : 0;
}

function entryUpdatedTimestamp(summary: PullRequestSummary): number {
  return parseTimestamp(summary.updatedAt ?? summary.syncedAt);
}

/** Merges PR entries across projects, keeping the freshest copy when two projects share a repository. */
export function mergeListedPullRequests(
  batches: ReadonlyArray<ReadonlyArray<ListedPullRequest>>,
): ReadonlyArray<ListedPullRequest> {
  const byKey = new Map<string, ListedPullRequest>();
  for (const batch of batches) {
    for (const entry of batch) {
      const existing = byKey.get(entry.key);
      if (!existing || entryUpdatedTimestamp(entry.summary) > entryUpdatedTimestamp(existing.summary)) {
        byKey.set(entry.key, entry);
      }
    }
  }
  return [...byKey.values()];
}

export function buildListedPullRequests(
  project: WorkspacePullRequestProject,
  items: ReadonlyArray<PullRequestSummary>,
): ReadonlyArray<ListedPullRequest> {
  return items.map((summary) => ({
    key: pullRequestKey(summaryToRef(summary)),
    summary,
    projectId: project.id,
    projectTitle: project.title,
    cwd: project.workspaceRoot,
  }));
}

export function hasSecondaryFilters(filters: PullRequestScreenFilters): boolean {
  return (
    filters.projectId !== "" ||
    filters.host !== "" ||
    filters.draft !== "all" ||
    filters.review !== "all" ||
    filters.checks !== "all"
  );
}

export function hasAnyNonDefaultFilter(filters: PullRequestScreenFilters): boolean {
  return (
    filters.state !== "open" ||
    filters.involvement !== "all" ||
    filters.query.trim().length > 0 ||
    hasSecondaryFilters(filters)
  );
}

function matchesPullRequestQuery(entry: ListedPullRequest, rawQuery: string): boolean {
  const needle = rawQuery.trim().toLowerCase();
  if (!needle) return true;
  const { summary } = entry;
  const terms = needle.split(/\s+/u).filter(Boolean);
  return terms.every((term) => {
    if (term.startsWith("#")) {
      return `#${summary.number}`.includes(term);
    }
    return (
      `#${summary.number}`.includes(term) ||
      String(summary.number).includes(term) ||
      summary.title.toLowerCase().includes(term) ||
      summary.repository.toLowerCase().includes(term) ||
      summary.headBranch.toLowerCase().includes(term) ||
      summary.baseBranch.toLowerCase().includes(term) ||
      (summary.author?.login.toLowerCase().includes(term) ?? false) ||
      (summary.author?.name?.toLowerCase().includes(term) ?? false) ||
      entry.projectTitle.toLowerCase().includes(term)
    );
  });
}

export function filterPullRequests(
  entries: ReadonlyArray<ListedPullRequest>,
  filters: PullRequestScreenFilters,
): ReadonlyArray<ListedPullRequest> {
  return entries.filter((entry) => {
    const { summary } = entry;
    if (filters.state !== "all" && summary.state !== filters.state) return false;
    if (filters.projectId && entry.projectId !== filters.projectId) return false;
    if (filters.host && summary.host.toLowerCase() !== filters.host.toLowerCase()) return false;
    if (filters.draft === "only" && !summary.isDraft) return false;
    if (filters.draft === "hide" && summary.isDraft) return false;
    if (filters.review !== "all") {
      if (filters.review === "none") {
        if (summary.reviewDecision !== undefined) return false;
      } else if (summary.reviewDecision !== filters.review) {
        return false;
      }
    }
    if (filters.checks !== "all" && summary.checksState !== filters.checks) return false;
    return matchesPullRequestQuery(entry, filters.query);
  });
}

function readinessScore(summary: PullRequestSummary): number {
  let score = 0;
  if (summary.state === "open") score += 100;
  if (!summary.isDraft) score += 40;
  if (summary.mergeability === "conflicting") score -= 35;
  if (summary.checksState === "passing") score += 25;
  else if (summary.checksState === "pending") score += 5;
  else if (summary.checksState === "failing") score -= 25;
  if (summary.reviewDecision === "approved") score += 25;
  else if (summary.reviewDecision === "changes-requested") score -= 25;
  return score;
}

function blockedScore(summary: PullRequestSummary): number {
  let score = 0;
  if (summary.state === "open" && !summary.isDraft) score += 20;
  if (summary.checksState === "failing") score += 45;
  if (summary.mergeability === "conflicting") score += 40;
  if (summary.reviewDecision === "changes-requested") score += 35;
  if (summary.reviewDecision === "review-required") score += 25;
  if (summary.checksState === "pending") score += 15;
  return score;
}

function diffSize(summary: PullRequestSummary): number | null {
  if (summary.additions === undefined && summary.deletions === undefined) return null;
  return (summary.additions ?? 0) + (summary.deletions ?? 0);
}

function compareRecencyDesc(a: ListedPullRequest, b: ListedPullRequest): number {
  return (
    entryUpdatedTimestamp(b.summary) - entryUpdatedTimestamp(a.summary) ||
    b.summary.number - a.summary.number ||
    a.key.localeCompare(b.key)
  );
}

export function sortPullRequests(
  entries: ReadonlyArray<ListedPullRequest>,
  sort: PullRequestSortOption,
): ReadonlyArray<ListedPullRequest> {
  const copy = [...entries];
  copy.sort((a, b) => {
    switch (sort) {
      case "ready":
        return readinessScore(b.summary) - readinessScore(a.summary) || compareRecencyDesc(a, b);
      case "blocked":
        return blockedScore(b.summary) - blockedScore(a.summary) || compareRecencyDesc(a, b);
      case "updated":
        return compareRecencyDesc(a, b);
      case "newest":
        return (
          b.summary.number - a.summary.number ||
          entryUpdatedTimestamp(b.summary) - entryUpdatedTimestamp(a.summary) ||
          a.key.localeCompare(b.key)
        );
      case "oldest":
        return (
          a.summary.number - b.summary.number ||
          entryUpdatedTimestamp(a.summary) - entryUpdatedTimestamp(b.summary) ||
          a.key.localeCompare(b.key)
        );
      case "largest": {
        const sizeA = diffSize(a.summary);
        const sizeB = diffSize(b.summary);
        if (sizeA === null && sizeB === null) return compareRecencyDesc(a, b);
        if (sizeA === null) return 1;
        if (sizeB === null) return -1;
        return sizeB - sizeA || compareRecencyDesc(a, b);
      }
      case "smallest": {
        const sizeA = diffSize(a.summary);
        const sizeB = diffSize(b.summary);
        if (sizeA === null && sizeB === null) return compareRecencyDesc(a, b);
        if (sizeA === null) return 1;
        if (sizeB === null) return -1;
        return sizeA - sizeB || compareRecencyDesc(a, b);
      }
    }
  });
  return copy;
}

/** Groups entries by repository when more than one repository is visible; otherwise returns a single flat group. */
export function groupPullRequests(entries: ReadonlyArray<ListedPullRequest>): ReadonlyArray<PullRequestGroup> {
  if (entries.length === 0) return [];
  const byRepo = new Map<string, ListedPullRequest[]>();
  for (const entry of entries) {
    const repoKey = `${entry.summary.host.toLowerCase()}/${entry.summary.repository.toLowerCase()}`;
    const bucket = byRepo.get(repoKey);
    if (bucket) bucket.push(entry);
    else byRepo.set(repoKey, [entry]);
  }
  if (byRepo.size <= 1) {
    return [{ key: "all", label: "", entries }];
  }
  return [...byRepo.entries()].map(([key, repoEntries]) => ({
    key,
    label: repoEntries[0]?.summary.repository ?? key,
    entries: repoEntries,
  }));
}

export function extractPullRequestHosts(entries: ReadonlyArray<ListedPullRequest>): ReadonlyArray<string> {
  const hosts = new Set<string>();
  for (const entry of entries) {
    if (entry.summary.host) hosts.add(entry.summary.host);
  }
  return [...hosts].sort((a, b) => a.localeCompare(b));
}

export function classifyListError(error: unknown): {
  readonly code: string;
  readonly reason: string;
  readonly message: string;
} {
  if (error instanceof Error) {
    const structured = error as Error & { readonly code?: unknown; readonly reason?: unknown };
    return {
      code: typeof structured.code === "string" ? structured.code : "internal",
      reason: typeof structured.reason === "string" ? structured.reason : "internal",
      message: error.message || "Could not load pull requests.",
    };
  }
  return {
    code: "internal",
    reason: "internal",
    message: "Could not load pull requests.",
  };
}

/** True when a project folder has no git remote / forge repository configured (not a forge failure). */
export function isNoRepositoryError(error: Pick<ProjectPullRequestError, "code" | "reason">): boolean {
  return (
    error.reason === "no_repository" ||
    error.reason === "not_a_repository" ||
    error.code === "no_repository"
  );
}
