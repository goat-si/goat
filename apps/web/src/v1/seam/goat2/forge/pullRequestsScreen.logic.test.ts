import { describe, expect, it } from "vitest";
import type { Project, PullRequestSummary } from "@goat2/contracts-rs";
import {
  buildListedPullRequests,
  classifyListError,
  dedupeWorkspaceProjects,
  DEFAULT_PULL_REQUEST_FILTERS,
  extractPullRequestHosts,
  filterPullRequests,
  groupPullRequests,
  isNoRepositoryError,
  labelFilterValues,
  mergeListedPullRequests,
  partitionPullRequestsByInvolvement,
  PULL_REQUEST_FILTERS_STORAGE_KEY,
  readPullRequestScreenFilters,
  serverAdvancedListFilterArgs,
  serverFilterSnapshot,
  sortPullRequests,
  writePullRequestScreenFilters,
  type WorkspacePullRequestProject,
} from "./pullRequestsScreen.logic.ts";

it("validates multiple labels and sends them only to a capable host", () => {
  const filters = { review: "approved", checks: "pending", label: "bug\nneeds review" } as const;
  expect(labelFilterValues(filters.label)).toEqual(["bug", "needs review"]);
  expect(serverAdvancedListFilterArgs(filters, true)).toEqual({ review: "approved", checks: "pending", labels: ["bug", "needs review"] });
  expect(serverAdvancedListFilterArgs(filters, false)).toEqual({});
  expect(serverFilterSnapshot({ ...DEFAULT_PULL_REQUEST_FILTERS, ...filters }, ["labels"])).toEqual({ labels: ["bug", "needs review"] });
  expect(labelFilterValues('bug" is:open')).toBeNull();
  expect(labelFilterValues(Array(11).fill("bug").join("\n"))).toBeNull();
});

it("requires every selected label when filtering locally", () => {
  const entries = buildListedPullRequests(PROJ_A, [
    makePr({ number: 8, labels: [{ name: "bug", color: null }, { name: "Needs Review", color: null }] }),
    makePr({ number: 9, labels: [{ name: "bug", color: null }] }),
  ]);
  expect(filterPullRequests(entries, { ...DEFAULT_PULL_REQUEST_FILTERS, label: "bug\nneeds review" }).map((entry) => entry.summary.number)).toEqual([8]);
});

it("keeps a server-matched row when the selected label is outside the summary's first 20 labels", () => {
  const entries = buildListedPullRequests(PROJ_A, [makePr({ number: 10, labels: [{ name: "other", color: null }] })], { labels: ["needs review"] });
  expect(filterPullRequests(entries, { ...DEFAULT_PULL_REQUEST_FILTERS, label: "needs review" }).map((entry) => entry.summary.number)).toEqual([10]);
  expect(filterPullRequests(entries, { ...DEFAULT_PULL_REQUEST_FILTERS, label: "another label" })).toEqual([]);
  const unknown = buildListedPullRequests(PROJ_A, [makePr({ number: 11, labels: [] })], { review: "approved", checks: "passing" });
  expect(filterPullRequests(unknown, { ...DEFAULT_PULL_REQUEST_FILTERS, review: "approved", checks: "passing" })).toHaveLength(1);
});

const makeProject = (
  id: string,
  title: string,
  workspaceRoot: string,
  extra: Partial<Pick<Project, "archivedAt" | "deletedAt">> = {},
): Pick<Project, "id" | "title" | "workspaceRoot" | "archivedAt" | "deletedAt"> => ({
  id,
  title,
  workspaceRoot,
  deletedAt: null,
  ...extra,
});

const makePr = (overrides: Partial<PullRequestSummary> & { number: number }): PullRequestSummary => ({
  host: "github.com",
  repository: "goat-si/goat",
  url: `https://github.com/goat-si/goat/pull/${overrides.number}`,
  state: "open",
  title: `PR #${overrides.number}`,
  headBranch: `feat/${overrides.number}`,
  baseBranch: "goat2",
  isDraft: false,
  updatedAt: "2026-12-03T10:00:00Z",
  syncedAt: "2026-12-03T10:00:00Z",
  ...overrides,
});

const PROJ_A: WorkspacePullRequestProject = { id: "p-a", title: "goat", workspaceRoot: "/work/goat" };
const PROJ_B: WorkspacePullRequestProject = { id: "p-b", title: "pen", workspaceRoot: "/work/pen" };

describe("pullRequestsScreen.logic", () => {
  it("deduplicates workspace projects by normalized root and skips deleted/archived projects", () => {
    const out = dedupeWorkspaceProjects([
      makeProject("p1", "goat", "/work/goat/"),
      makeProject("p2", "goat-dup", "/work/goat"),
      makeProject("p3", "deleted", "/work/deleted", { deletedAt: "2026-12-02T00:00:00Z" }),
      makeProject("p4", "archived", "/work/archived", { archivedAt: "2026-12-02T00:00:00Z" }),
      makeProject("p5", "pen", "/work/pen"),
    ]);
    expect(out.map((p) => p.id)).toEqual(["p1", "p5"]);
  });

  it("merges duplicate PR keys across projects by keeping the freshest updatedAt", () => {
    const older = buildListedPullRequests(PROJ_A, [
      makePr({ number: 10, title: "Old title", updatedAt: "2026-12-03T08:00:00Z" }),
    ]);
    const newer = buildListedPullRequests(PROJ_B, [
      makePr({ number: 10, title: "New title", updatedAt: "2026-12-03T09:00:00Z" }),
    ]);
    const merged = mergeListedPullRequests([older, newer]);
    expect(merged).toHaveLength(1);
    expect(merged[0]?.summary.title).toBe("New title");
  });

  it("filters by state, draft, review, checks, host, project, and multi-term query", () => {
    const entries = [
      ...buildListedPullRequests(PROJ_A, [
        makePr({
          number: 1,
          title: "Ready PR",
          author: { login: "alice", name: "Alice", avatarUrl: null },
          checksState: "passing",
          reviewDecision: "approved",
          isDraft: false,
        }),
        makePr({
          number: 2,
          title: "Draft work",
          author: { login: "bob", name: "Bob", avatarUrl: null },
          checksState: "failing",
          reviewDecision: "changes-requested",
          isDraft: true,
        }),
      ]),
      ...buildListedPullRequests(PROJ_B, [
        makePr({
          number: 3,
          host: "gitlab.example.com",
          repository: "goat-si/pen",
          title: "Pen fix",
          state: "merged",
          checksState: "pending",
        }),
      ]),
    ];

    expect(filterPullRequests(entries, { ...DEFAULT_PULL_REQUEST_FILTERS, draft: "only" }).map((e) => e.summary.number)).toEqual([2]);
    expect(filterPullRequests(entries, { ...DEFAULT_PULL_REQUEST_FILTERS, draft: "hide", checks: "passing", review: "approved" }).map((e) => e.summary.number)).toEqual([1]);
    expect(filterPullRequests(entries, { ...DEFAULT_PULL_REQUEST_FILTERS, state: "all", host: "gitlab.example.com" }).map((e) => e.summary.number)).toEqual([3]);
    expect(filterPullRequests(entries, { ...DEFAULT_PULL_REQUEST_FILTERS, state: "all", projectId: "p-b" }).map((e) => e.summary.number)).toEqual([3]);
    expect(filterPullRequests(entries, { ...DEFAULT_PULL_REQUEST_FILTERS, query: "alice #1" }).map((e) => e.summary.number)).toEqual([1]);
    expect(extractPullRequestHosts(entries)).toEqual(["github.com", "gitlab.example.com"]);
  });

  it("sorts by ready, blocked, updated, newest, oldest, largest, and smallest", () => {
    const entries = buildListedPullRequests(PROJ_A, [
      makePr({
        number: 100,
        isDraft: false,
        checksState: "passing",
        reviewDecision: "approved",
        additions: 10,
        deletions: 5,
        updatedAt: "2026-12-03T09:00:00Z",
      }),
      makePr({
        number: 102,
        isDraft: false,
        checksState: "failing",
        reviewDecision: "changes-requested",
        mergeability: "conflicting",
        additions: 500,
        deletions: 200,
        updatedAt: "2026-12-03T11:00:00Z",
      }),
      makePr({
        number: 101,
        isDraft: true,
        updatedAt: "2026-12-03T10:00:00Z",
      }),
    ]);

    // #100 (open, ready, approved, passing) > #101 (draft, no blockers) > #102 (conflicting, failing, changes requested).
    expect(sortPullRequests(entries, "ready").map((e) => e.summary.number)).toEqual([100, 101, 102]);
    expect(sortPullRequests(entries, "blocked").map((e) => e.summary.number)).toEqual([102, 100, 101]);
    expect(sortPullRequests(entries, "updated").map((e) => e.summary.number)).toEqual([102, 101, 100]);
    expect(sortPullRequests(entries, "newest").map((e) => e.summary.number)).toEqual([102, 101, 100]);
    expect(sortPullRequests(entries, "oldest").map((e) => e.summary.number)).toEqual([100, 101, 102]);
    expect(sortPullRequests(entries, "largest").map((e) => e.summary.number)).toEqual([102, 100, 101]);
    expect(sortPullRequests(entries, "smallest").map((e) => e.summary.number)).toEqual([100, 102, 101]);
  });

  it("groups flat for one repository and by repository when multiple repositories appear", () => {
    const single = buildListedPullRequests(PROJ_A, [makePr({ number: 1 }), makePr({ number: 2 })]);
    expect(groupPullRequests(single)).toHaveLength(1);
    expect(groupPullRequests(single)[0]?.label).toBe("");

    const multi = [
      ...buildListedPullRequests(PROJ_A, [makePr({ number: 1, repository: "goat-si/goat" })]),
      ...buildListedPullRequests(PROJ_B, [makePr({ number: 2, repository: "goat-si/pen" })]),
    ];
    const grouped = groupPullRequests(multi);
    expect(grouped.map((g) => g.label)).toEqual(["goat-si/goat", "goat-si/pen"]);
  });

  it("classifies structured errors and distinguishes non-repository projects", () => {
    const noRepo = Object.assign(new Error("Not a git repository"), {
      code: "failed_precondition",
      reason: "no_repository",
    });
    const classified = classifyListError(noRepo);
    expect(classified).toEqual({
      code: "failed_precondition",
      reason: "no_repository",
      message: "Not a git repository",
    });
    expect(isNoRepositoryError(classified)).toBe(true);
    expect(isNoRepositoryError({ code: "unauthenticated", reason: "unauthenticated" })).toBe(false);
  });

  it("puts a PR the viewer authored and also reviews only under Authored", () => {
    const entries = buildListedPullRequests(PROJ_A, [makePr({ number: 1 }), makePr({ number: 2 }), makePr({ number: 3 })]);
    const keyOf = (n: number) => entries.find((entry) => entry.summary.number === n)?.key ?? "";
    const groups = partitionPullRequestsByInvolvement(entries, {
      authored: new Set([keyOf(1)]),
      reviewing: new Set([keyOf(1), keyOf(3)]),
    });
    expect(groups.map((group) => [group.involvement, group.entries.map((entry) => entry.summary.number)])).toEqual([
      ["authored", [1]],
      ["reviewRequested", [3]],
      ["others", [2]],
    ]);
  });

  it("restores saved filters and drops malformed or unknown values", () => {
    const saved = new Map<string, string>();
    const storage = { getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => void saved.set(key, value) };
    writePullRequestScreenFilters({ ...DEFAULT_PULL_REQUEST_FILTERS, state: "merged", author: "mira", checks: "failing" }, storage);
    expect(readPullRequestScreenFilters(storage)).toEqual({ ...DEFAULT_PULL_REQUEST_FILTERS, state: "merged", author: "mira", checks: "failing" });

    saved.set(PULL_REQUEST_FILTERS_STORAGE_KEY, JSON.stringify({ state: "bogus", sort: 3, author: "x".repeat(201), review: "approved" }));
    expect(readPullRequestScreenFilters(storage)).toEqual({ ...DEFAULT_PULL_REQUEST_FILTERS, review: "approved" });
    saved.set(PULL_REQUEST_FILTERS_STORAGE_KEY, "{not json");
    expect(readPullRequestScreenFilters(storage)).toEqual(DEFAULT_PULL_REQUEST_FILTERS);
  });

  it("filters by author login without regard to case", () => {
    const entries = buildListedPullRequests(PROJ_A, [
      makePr({ number: 1, author: { login: "Mira", name: null, avatarUrl: null } }),
      makePr({ number: 2, author: { login: "sam", name: null, avatarUrl: null } }),
      makePr({ number: 3 }),
    ]);
    const out = filterPullRequests(entries, { ...DEFAULT_PULL_REQUEST_FILTERS, author: "mira" });
    expect(out.map((entry) => entry.summary.number)).toEqual([1]);
  });
});
