import { describe, expect, it } from "vitest";
import { parsePullRequestSearchText, searchRelationForInvolvement } from "./pullRequestSearch.logic.ts";

describe("parsePullRequestSearchText", () => {
  it("takes repo: and org: filters out of the text and keeps the rest as the phrase", () => {
    expect(parsePullRequestSearchText("  fix login repo:acme/web org:tools Repo:ACME/WEB owner:octo ")).toEqual({
      query: "fix login", repositories: ["acme/web"], organizations: ["tools", "octo"],
    });
  });
  it("leaves malformed filters in the phrase instead of sending them as qualifiers", () => {
    expect(parsePullRequestSearchText('repo:acme org:-bad "quoted" repo:a/b/c')).toEqual({ query: 'repo:acme org:-bad "quoted" repo:a/b/c' });
    expect(parsePullRequestSearchText("   ")).toEqual({});
  });
  it("maps the involvement control to a bounded relation", () => {
    expect(searchRelationForInvolvement("all")).toBe("involved");
    expect(searchRelationForInvolvement("reviewing")).toBe("review-requested");
    expect(searchRelationForInvolvement("authored")).toBe("authored");
    expect(searchRelationForInvolvement("all", true)).toBe("all");
    expect(searchRelationForInvolvement("reviewing", true)).toBe("review-requested");
  });
});
