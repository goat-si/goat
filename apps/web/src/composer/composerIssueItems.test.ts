import { describe, expect, it } from "vitest";
import { buildIssueItems } from "./composerIssueItems.ts";

describe("composer issue suggestions", () => {
  const issues = [
    { number: 72, title: "Fix search", url: "https://github.com/a/b/issues/72", state: "closed" as const },
    { number: 73, title: "Search performance", url: "https://github.com/a/b/issues/73", state: "open" as const },
  ];
  it("ranks open matches first and preserves the issue URL", () => {
    const matches = buildIssueItems(issues, "search");
    expect(matches.map((item) => item.id)).toEqual(["issue:73", "issue:72"]);
    expect(matches[0]?.url).toBe("https://github.com/a/b/issues/73");
  });
  it("matches issue numbers independently of pull requests", () => {
    expect(buildIssueItems(issues, "72").map((item) => item.id)).toEqual(["issue:72"]);
  });
});
