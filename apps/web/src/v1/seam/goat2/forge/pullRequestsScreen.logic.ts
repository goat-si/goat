import { webT } from "../../../../i18n/index";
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
export type PullRequestRowDensity = "detailed" | "compact";

export interface PullRequestLabel {
  readonly name: string;
  readonly color: string | null;
}

export interface PullRequestRowEnrichment {
  readonly bodyExcerpt?: string | undefined;
  readonly labels?: ReadonlyArray<PullRequestLabel> | undefined;
}

export interface PullRequestScreenFilters {
  readonly state: PullRequestListState;
  readonly involvement: PullRequestInvolvement;
  readonly sort: PullRequestSortOption;
  readonly query: string;
  readonly projectId: string;
  readonly host: string;
  /** Author login, or "" for every author (v1 PullRequestsPage.tsx:1244-1248). */
  readonly author: string;
  readonly draft: PullRequestDraftFilter;
  readonly review: PullRequestReviewFilter;
  readonly checks: PullRequestChecksFilter;
  readonly label: string;
  readonly density: PullRequestRowDensity;
}

export interface PullRequestExternalFilterPatch {
  readonly query?: string | undefined;
  readonly projectId?: string | undefined;
  readonly state?: PullRequestListState | undefined;
  readonly involvement?: PullRequestInvolvement | undefined;
  readonly draft?: PullRequestDraftFilter | undefined;
  readonly review?: PullRequestReviewFilter | undefined;
  readonly checks?: PullRequestChecksFilter | undefined;
}

export function mergeExternalPullRequestFilters(
  current: PullRequestScreenFilters,
  patch: PullRequestExternalFilterPatch,
): PullRequestScreenFilters {
  return {
    ...current,
    ...(patch.query !== undefined ? { query: patch.query } : {}),
    ...(patch.projectId !== undefined ? { projectId: patch.projectId } : {}),
    ...(patch.state !== undefined ? { state: patch.state } : {}),
    ...(patch.involvement !== undefined ? { involvement: patch.involvement } : {}),
    ...(patch.draft !== undefined ? { draft: patch.draft } : {}),
    ...(patch.review !== undefined ? { review: patch.review } : {}),
    ...(patch.checks !== undefined ? { checks: patch.checks } : {}),
  };
}

const GITHUB_LOGIN = /^(?=.{1,39}$)[a-z\d]+(?:-[a-z\d]+)*$/i;

/** Author/draft list arguments for the server, sent only when the target host supports them. */
export function serverListFilterArgs(
  filters: Pick<PullRequestScreenFilters, "author" | "draft">,
  supported: boolean,
): { author?: string; draft?: boolean } {
  if (!supported) return {};
  const author = filters.author.trim();
  return {
    ...(GITHUB_LOGIN.test(author) ? { author } : {}),
    ...(filters.draft !== "all" ? { draft: filters.draft === "only" } : {}),
  };
}

/** Each line is one label; GitHub requires every selected label. */
export function labelFilterValues(text: string): string[] | null {
  const labels = text.split("\n").map((value) => value.trim()).filter(Boolean);
  if (labels.length > 10 || labels.some((value) => value.length > 100 || /["\\\x00-\x1f\x7f-\x9f\u2028\u2029]/u.test(value))) return null;
  return labels;
}

/** Advanced search arguments are optional and never sent to an older host. */
export function serverAdvancedListFilterArgs(filters: Pick<PullRequestScreenFilters, "review" | "checks" | "label">, supported: boolean): { review?: string; checks?: string; labels?: string[] } {
  if (!supported) return {};
  const labels = labelFilterValues(filters.label);
  return {
    ...(filters.review === "all" ? {} : { review: filters.review }),
    ...(filters.checks === "all" ? {} : { checks: filters.checks }),
    ...(labels && labels.length > 0 ? { labels } : {}),
  };
}

/** Keep the values the provider actually applied with each result page. */
export function serverFilterSnapshot(filters: PullRequestScreenFilters, fields: ReadonlyArray<string> | undefined): { review?: string; checks?: string; labels?: string[] } {
  const requested = serverAdvancedListFilterArgs(filters, true);
  return {
    ...(fields?.includes("review") && requested.review !== undefined ? { review: requested.review } : {}),
    ...(fields?.includes("checks") && requested.checks !== undefined ? { checks: requested.checks } : {}),
    ...(fields?.includes("labels") && requested.labels !== undefined ? { labels: requested.labels } : {}),
  };
}

export const DEFAULT_PULL_REQUEST_FILTERS: PullRequestScreenFilters = {
  state: "open",
  involvement: "all",
  sort: "ready",
  query: "",
  projectId: "",
  host: "",
  author: "",
  draft: "all",
  review: "all",
  checks: "all",
  label: "",
  density: "detailed",
};

const SORT_VALUES: ReadonlyArray<PullRequestSortOption> = ["ready", "blocked", "updated", "newest", "oldest", "largest", "smallest"];
const STATE_VALUES: ReadonlyArray<PullRequestListState> = ["all", "open", "closed", "merged"];
const INVOLVEMENT_VALUES: ReadonlyArray<PullRequestInvolvement> = ["all", "reviewing", "authored", "assigned", "mentions"];

/** Assigned and mentions are repository-scoped and require advertised host support. */
export function availablePullRequestInvolvement(value: PullRequestInvolvement, supported: boolean, githubScope: boolean): PullRequestInvolvement {
  return (value === "assigned" || value === "mentions") && (!supported || githubScope) ? "all" : value;
}
const DRAFT_VALUES: ReadonlyArray<PullRequestDraftFilter> = ["all", "only", "hide"];
const REVIEW_VALUES: ReadonlyArray<PullRequestReviewFilter> = ["all", "approved", "changes-requested", "review-required", "none"];
const CHECKS_VALUES: ReadonlyArray<PullRequestChecksFilter> = ["all", "passing", "failing", "pending"];
const DENSITY_VALUES: ReadonlyArray<PullRequestRowDensity> = ["detailed", "compact"];

/** localStorage key for the person's last Pulls filters (v1 "t3.pullRequests.preferences", pullRequestListPreferences.ts:89). */
export const PULL_REQUEST_FILTERS_STORAGE_KEY = "goat2.pullRequests.preferences";
const MAX_STORED_TEXT = 200;

type FilterStorage = Pick<Storage, "getItem" | "setItem">;

function resolveFilterStorage(storage: FilterStorage | undefined): FilterStorage | undefined {
  return storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
}

function pickValue<T extends string>(raw: unknown, allowed: ReadonlyArray<T>, fallback: T): T {
  return typeof raw === "string" && (allowed as ReadonlyArray<string>).includes(raw) ? (raw as T) : fallback;
}

function pickText(raw: unknown): string {
  return typeof raw === "string" && raw.length <= MAX_STORED_TEXT ? raw : "";
}

/** Restores the last filters; unknown or malformed fields fall back to their defaults (v1 pullRequestListPreferences.ts:95-112). */
export function readPullRequestScreenFilters(storage?: FilterStorage): PullRequestScreenFilters {
  let parsed: unknown;
  try {
    const raw = resolveFilterStorage(storage)?.getItem(PULL_REQUEST_FILTERS_STORAGE_KEY);
    if (!raw) return DEFAULT_PULL_REQUEST_FILTERS;
    parsed = JSON.parse(raw);
  } catch {
    return DEFAULT_PULL_REQUEST_FILTERS;
  }
  if (typeof parsed !== "object" || parsed === null) return DEFAULT_PULL_REQUEST_FILTERS;
  const stored = parsed as Record<string, unknown>;
  const d = DEFAULT_PULL_REQUEST_FILTERS;
  return {
    state: pickValue(stored.state, STATE_VALUES, d.state),
    involvement: pickValue(stored.involvement, INVOLVEMENT_VALUES, d.involvement),
    sort: pickValue(stored.sort, SORT_VALUES, d.sort),
    query: pickText(stored.query),
    projectId: pickText(stored.projectId),
    host: pickText(stored.host),
    author: pickText(stored.author),
    draft: pickValue(stored.draft, DRAFT_VALUES, d.draft),
    review: pickValue(stored.review, REVIEW_VALUES, d.review),
    checks: pickValue(stored.checks, CHECKS_VALUES, d.checks),
    label: typeof stored.label === "string" && stored.label.length <= 1009 ? stored.label : "",
    density: pickValue(stored.density, DENSITY_VALUES, d.density),
  };
}

export function writePullRequestScreenFilters(filters: PullRequestScreenFilters, storage?: FilterStorage): void {
  try {
    resolveFilterStorage(storage)?.setItem(PULL_REQUEST_FILTERS_STORAGE_KEY, JSON.stringify(filters));
  } catch {
    // Storage full or blocked (private mode): the filters still apply for this visit.
  }
}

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
  readonly bodyExcerpt?: string | undefined;
  readonly labels?: ReadonlyArray<PullRequestLabel> | undefined;
  readonly serverFilters?: { readonly review?: string; readonly checks?: string; readonly labels?: ReadonlyArray<string> } | undefined;
}

/** Strips Markdown syntax, HTML comments/tags, fenced blocks, and badges into a clean 1-line ~160 char excerpt. */
export function extractPullRequestExcerpt(
  body: string | null | undefined,
  maxLength = 160,
): string | undefined {
  if (!body) return undefined;
  const cleaned = body
    .replace(/<!--[\s\S]*?-->/gu, " ")
    .replace(/```[\s\S]*?```/gu, " ")
    .replace(/<[^>]+>/gu, " ")
    .replace(/!\[[^\]]*\]\([^)]*\)/gu, " ")
    .replace(/\[([^\]]+)\]\([^)]*\)/gu, "$1")
    .split(/\r?\n/u)
    .map((line) =>
      line
        .trim()
        .replace(/^#{1,6}\s+/u, "")
        .replace(/^>\s*/u, "")
        .replace(/^[-*+]\s+(?:\[[ xX]\]\s+)?/u, "")
        .replace(/^\d+\.\s+/u, "")
        .replace(/[*_~`]/gu, "")
        .trim(),
    )
    .filter((line) => line.length > 0 && !/^[-=_*]{3,}$/u.test(line))
    .join(" · ")
    .replace(/\s+/gu, " ")
    .trim();
  if (!cleaned) return undefined;
  if (cleaned.length <= maxLength) return cleaned;
  const slice = cleaned.slice(0, maxLength - 1);
  const lastSpace = slice.lastIndexOf(" ");
  const clipped = lastSpace > Math.floor(maxLength * 0.6) ? slice.slice(0, lastSpace) : slice;
  return `${clipped.trimEnd()}…`;
}

/** Reads optional forward-compatible `bodyExcerpt` and `labels` fields if carried on a wire summary. */
export function readSummaryOptionalFields(summary: PullRequestSummary): PullRequestRowEnrichment {
  const raw = summary as PullRequestSummary & {
    readonly bodyExcerpt?: unknown;
    readonly labels?: unknown;
  };
  const bodyExcerpt =
    typeof raw.bodyExcerpt === "string" && raw.bodyExcerpt.trim().length > 0
      ? extractPullRequestExcerpt(raw.bodyExcerpt)
      : undefined;
  let labels: PullRequestLabel[] | undefined;
  if (Array.isArray(raw.labels)) {
    const parsed: PullRequestLabel[] = [];
    for (const item of raw.labels) {
      if (item && typeof item === "object" && "name" in item && typeof item.name === "string" && item.name.trim()) {
        const color = "color" in item && typeof item.color === "string" ? item.color : null;
        parsed.push({ name: item.name.trim(), color });
      }
    }
    labels = parsed;
  }
  return {
    ...(bodyExcerpt ? { bodyExcerpt } : {}),
    ...(labels ? { labels } : {}),
  };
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
  /** Set when the group is one of v1's involvement groups (pullRequestList.logic.ts:45, :490-531). */
  readonly involvement?: PullRequestInvolvementGroupKey;
  readonly entries: ReadonlyArray<ListedPullRequest>;
}

export type PullRequestInvolvementGroupKey = "authored" | "reviewRequested" | "others";

/** Keys of the PRs the viewer authored and was asked to review, from involvement "authored" / "reviewing" lists. */
export interface PullRequestInvolvementKeys {
  readonly authored: ReadonlySet<string>;
  readonly reviewing: ReadonlySet<string>;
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
  serverFilters?: ListedPullRequest["serverFilters"],
): ReadonlyArray<ListedPullRequest> {
  return items.map((summary) => {
    const optional = readSummaryOptionalFields(summary);
    return {
      key: pullRequestKey(summaryToRef(summary)),
      summary,
      projectId: project.id,
      projectTitle: project.title,
      cwd: project.workspaceRoot,
      ...(serverFilters ? { serverFilters } : {}),
      ...(optional.bodyExcerpt ? { bodyExcerpt: optional.bodyExcerpt } : {}),
      ...(optional.labels ? { labels: optional.labels } : {}),
    };
  });
}

export function hasSecondaryFilters(filters: PullRequestScreenFilters): boolean {
  return (
    filters.projectId !== "" ||
    filters.host !== "" ||
    filters.author !== "" ||
    filters.draft !== "all" ||
    filters.review !== "all" ||
    filters.checks !== "all" ||
    filters.label.trim() !== ""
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
      (entry.bodyExcerpt?.toLowerCase().includes(term) ?? false) ||
      (entry.labels?.some((label) => label.name.toLowerCase().includes(term)) ?? false) ||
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
    if (filters.author && summary.author?.login.toLowerCase() !== filters.author.toLowerCase()) return false;
    if (filters.draft === "only" && !summary.isDraft) return false;
    if (filters.draft === "hide" && summary.isDraft) return false;
    if (filters.review !== "all" && entry.serverFilters?.review !== filters.review) {
      if (filters.review === "none") {
        if (summary.reviewDecision !== undefined) return false;
      } else if (summary.reviewDecision !== filters.review) {
        return false;
      }
    }
    if (filters.checks !== "all" && entry.serverFilters?.checks !== filters.checks && summary.checksState !== filters.checks) return false;
    const labels = labelFilterValues(filters.label);
    if (labels === null || (JSON.stringify(labels) !== JSON.stringify(entry.serverFilters?.labels) && !labels.every((name) => entry.labels?.some((label) => label.name.toLowerCase() === name.toLowerCase())))) return false;
    return matchesPullRequestQuery(entry, filters.query);
  });
}

/** Missing label data cannot prove a non-match unless the provider applied this filter. */
export function hasUnavailableLabelFilter(entries: ReadonlyArray<ListedPullRequest>, filters: PullRequestScreenFilters): boolean {
  const labels = labelFilterValues(filters.label);
  if (!labels?.length) return false;
  const requested = JSON.stringify(labels);
  return filterPullRequests(entries, { ...filters, label: "" }).some((entry) =>
    entry.labels === undefined && JSON.stringify(entry.serverFilters?.labels) !== requested,
  );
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

/**
 * v1 partitionPullRequestsWithPriority (pullRequestList.logic.ts:490-531): authored first, then review
 * requested (an authored PR never repeats there), then everything else. Keeps the order of entries
 * inside each group and drops empty groups.
 */
export function partitionPullRequestsByInvolvement(
  entries: ReadonlyArray<ListedPullRequest>,
  keys: PullRequestInvolvementKeys,
): ReadonlyArray<PullRequestGroup> {
  const buckets: Record<PullRequestInvolvementGroupKey, ListedPullRequest[]> = {
    authored: [],
    reviewRequested: [],
    others: [],
  };
  for (const entry of entries) {
    if (keys.authored.has(entry.key)) buckets.authored.push(entry);
    else if (keys.reviewing.has(entry.key)) buckets.reviewRequested.push(entry);
    else buckets.others.push(entry);
  }
  return (["authored", "reviewRequested", "others"] as const)
    .filter((key) => buckets[key].length > 0)
    .map((key) => ({ key, label: "", involvement: key, entries: buckets[key] }));
}

/** Author logins present in the loaded rows, for the author filter (v1 pullRequestList.logic.ts:142-169). */
export function extractPullRequestAuthors(entries: ReadonlyArray<ListedPullRequest>): ReadonlyArray<string> {
  const byLower = new Map<string, string>();
  for (const entry of entries) {
    const login = entry.summary.author?.login;
    if (login && !byLower.has(login.toLowerCase())) byLower.set(login.toLowerCase(), login);
  }
  return [...byLower.values()].sort((a, b) => a.localeCompare(b));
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
      message: error.message || webT("pullRequest.loadFailed"),
    };
  }
  return {
    code: "internal",
    reason: "internal",
    message: webT("pullRequest.loadFailed"),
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
export function isWideSplitViewport(): boolean {
  return typeof window !== "undefined" && typeof window.matchMedia === "function" && window.matchMedia("(min-width: 1024px)").matches;
}
