import { describe, expect, it } from "vitest";

import {
  hostReviewerQuery,
  mergeReviewerCandidates,
  reviewerCandidateView,
} from "./pullRequestReviewers.ts";

const reviewer = (login: string, kind: "user" | "team" = "user", isRequested = false) =>
  ({ login, name: null, avatarUrl: null, id: login, kind, isRequested });

describe("mergeReviewerCandidates", () => {
  it("keeps a host match on a field absent from the loaded row", () => {
    const loaded = [reviewer("ada", "user", true)];
    expect(mergeReviewerCandidates(loaded, [reviewer("ada")], "ada@example.com")).toEqual(loaded);
  });

  it("tells a team from a person sharing its id", () => {
    const loaded = [reviewer("core", "team", true)];
    expect(
      mergeReviewerCandidates(loaded, [reviewer("core")], "core").map((entry) => entry.kind),
    ).toEqual(["team", "user"]);
  });
});

describe("reviewerCandidateView", () => {
  const firstPage = { candidates: [reviewer("ada"), reviewer("grace")], truncated: true };
  const idle = { data: null, isPending: false, error: null };

  it.each([
    {
      name: "older host", searchable: false, query: "zed", debouncedQuery: "zed", search: idle,
      expected: { hostQuery: null, logins: [], searchPending: false, truncation: "unsearchable" },
    },
    {
      name: "stale search result", searchable: true, query: "zed", debouncedQuery: "ze",
      search: { ...idle, data: { candidates: [reviewer("zelda")], truncated: false } },
      expected: { hostQuery: "ze", logins: [], searchPending: true, truncation: null },
    },
    {
      name: "failed search", searchable: true, query: "gr", debouncedQuery: "gr",
      search: { ...idle, error: "rate limited" },
      expected: { hostQuery: "gr", logins: ["grace"], searchPending: false, truncation: "search-failed" },
    },
  ])("$name", ({ searchable, query, debouncedQuery, search, expected }) => {
    const input = { loaded: firstPage, searchable, query, debouncedQuery };
    const view = reviewerCandidateView({ ...input, search });
    expect({
      hostQuery: hostReviewerQuery(input),
      logins: view.candidates.map((entry) => entry.login),
      searchPending: view.searchPending,
      truncation: view.truncation,
    }).toEqual(expected);
  });
});
