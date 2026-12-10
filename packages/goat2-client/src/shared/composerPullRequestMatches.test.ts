import { describe, expect, it } from "vitest";

import {
  composerPullRequestRepository,
  composerPullRequestsFromLinks,
  filterComposerPullRequestMatches,
  withLinkedComposerPullRequestsFirst,
  type ComposerPullRequestLinkFields,
  type PullRequestKeyFields,
} from "./composerPullRequestMatches.ts";

// A v1 ThreadPullRequestLink fixture: the fields the helpers read plus ones they ignore.
type ThreadPullRequestLink = Omit<ComposerPullRequestLinkFields, "snapshot"> & {
  readonly snapshot:
    | (NonNullable<ComposerPullRequestLinkFields["snapshot"]> & { readonly syncedAt: string })
    | null;
  readonly stack: null;
};

const keyOf = (entry: PullRequestKeyFields) =>
  `${entry.host.trim().toLowerCase()}/${entry.repository.trim().toLowerCase()}#${entry.number}`;

const entry = (number: number, updatedAt: string) => ({
  number,
  host: "github.com",
  projectId: "p1",
  repository: "owner/repo",
  updatedAt,
});

describe("filterComposerPullRequestMatches", () => {
  it("ranks the exact number above newer substring matches", () => {
    const result = filterComposerPullRequestMatches({
      keyOf,
      entries: [entry(1234, "2026-01-03"), entry(123, "2026-01-01"), entry(1230, "2026-01-02")],
      projectId: "p1",
      repository: "owner/repo",
      query: "123",
      limit: 10,
    });
    expect(result.map((match) => match.number)).toEqual([123, 1234, 1230]);
  });

  it("orders by update instant when timestamps carry different UTC offsets", () => {
    const result = filterComposerPullRequestMatches({
      keyOf,
      entries: [entry(401, "2026-10-25T02:50:00+02:00"), entry(499, "2026-10-25T02:10:00+01:00")],
      projectId: "p1",
      repository: "owner/repo",
      query: "4",
      limit: 1,
    });
    expect(result.map((match) => match.number)).toEqual([499]);
  });

  it("matches a zero-padded numeric query to its exact pull request ahead of substring matches", () => {
    const result = filterComposerPullRequestMatches({
      keyOf,
      entries: [entry(10042, "2026-01-03"), entry(42, "2026-01-01"), entry(420, "2026-01-04")],
      projectId: "p1",
      repository: "owner/repo",
      query: "0042",
      limit: 10,
    });
    expect(result.map((match) => match.number)).toEqual([42, 10042]);
  });
});

describe("linked pull requests", () => {
  const link = (
    repository: string,
    number: number,
    overrides: Partial<ThreadPullRequestLink> = {},
  ): ThreadPullRequestLink => ({
    host: "github.com",
    repository,
    number,
    url: `https://github.com/${repository}/pull/${number}`,
    source: "agent",
    linkedAt: "2026-01-01T00:00:00.000Z",
    snapshot: {
      state: "open",
      title: `${repository} ${number}`,
      headBranch: "feature",
      baseBranch: "main",
      isDraft: false,
      updatedAt: "2026-01-02T00:00:00.000Z",
      syncedAt: "2026-01-02T00:00:00.000Z",
    },
    stack: null,
    ...overrides,
  });

  it("offers a linked pull request from another repository above the project's own", () => {
    const result = filterComposerPullRequestMatches({
      keyOf,
      entries: [entry(4, "2026-01-03"), { ...entry(4, "2026-01-04"), repository: "owner/other" }],
      linked: composerPullRequestsFromLinks([link("owner/repo-b", 4)], "p1"),
      projectId: "p1",
      repository: "owner/repo",
      query: "4",
      limit: 10,
    });
    expect(result.map((match) => `${match.repository}#${match.number}`)).toEqual([
      "owner/repo-b#4",
      "owner/repo#4",
    ]);
  });

  it("matches linked pull requests for zero-padded numeric queries", () => {
    const result = filterComposerPullRequestMatches({
      keyOf,
      entries: [entry(42, "2026-01-03")],
      linked: composerPullRequestsFromLinks([link("owner/repo-b", 42)], "p1"),
      projectId: "p1",
      repository: "owner/repo",
      query: "0042",
      limit: 10,
    });
    expect(result.map((match) => `${match.repository}#${match.number}`)).toEqual([
      "owner/repo-b#42",
      "owner/repo#42",
    ]);
  });

  it("keeps linked reviews with the same repository and number on different hosts", () => {
    const github = link("wireshark/wireshark", 1);
    const gitlab = link("wireshark/wireshark", 1, {
      host: "gitlab.com",
      url: "https://gitlab.com/wireshark/wireshark/-/merge_requests/1",
    });
    const result = filterComposerPullRequestMatches({
      keyOf,
      entries: [],
      linked: composerPullRequestsFromLinks([github, gitlab], "p1"),
      projectId: "p1",
      repository: "wireshark/wireshark",
      query: "1",
      limit: 10,
    });
    expect(result.map((match) => match.url)).toEqual([github.url, gitlab.url]);
  });

  it("keeps one row for a linked pull request the project listing already has", () => {
    const result = filterComposerPullRequestMatches({
      keyOf,
      entries: [entry(4, "2026-01-03")],
      linked: composerPullRequestsFromLinks([link("Owner/Repo", 4)], "p1"),
      projectId: "p1",
      repository: "owner/repo",
      query: "",
      limit: 10,
    });
    expect(result).toEqual([entry(4, "2026-01-03")]);
  });

  it("prioritizes linked pull requests matching text before and after search", () => {
    const linked = composerPullRequestsFromLinks(
      [
        link("owner/repo", 7, {
          snapshot: { ...link("owner/repo", 7).snapshot!, title: "Fix login" },
        }),
        link("owner/repo", 8),
        link("owner/repo", 8, {
          host: "gitlab.com",
          url: "https://gitlab.com/owner/repo/-/merge_requests/8",
          snapshot: { ...link("owner/repo", 8).snapshot!, title: "Fix CI" },
        }),
      ],
      "p1",
    );
    const searching = withLinkedComposerPullRequestsFirst({
      keyOf,
      matches: [],
      linked,
      query: "fix",
      limit: 10,
    });
    expect(searching).toEqual([linked[0], linked[2]]);
    const searched = withLinkedComposerPullRequestsFirst({
      keyOf,
      matches: [entry(9, "2026-01-05"), entry(8, "2026-01-03")],
      linked,
      query: "fix",
      limit: 10,
    });
    expect(searched).toEqual([
      linked[0],
      entry(8, "2026-01-03"),
      linked[2],
      entry(9, "2026-01-05"),
    ]);
  });
});

describe("composerPullRequestRepository", () => {
  const choose = (listed: ReadonlyArray<{ projectId: string; repository: string }>) =>
    composerPullRequestRepository({
      own: "goat-si/goat",
      selected: "sample-tools/upstream",
      projectId: "p1",
      listed,
    });

  it("searches a fork's own repository, or the upstream a server from before forks listed", () => {
    expect(choose([])).toBe("goat-si/goat");
    expect(choose([{ projectId: "p1", repository: "goat-si/goat" }])).toBe("goat-si/goat");
    expect(choose([{ projectId: "p1", repository: "sample-tools/upstream" }])).toBe(
      "sample-tools/upstream",
    );
    expect(choose([{ projectId: "p2", repository: "sample-tools/upstream" }])).toBe("goat-si/goat");
  });
});
