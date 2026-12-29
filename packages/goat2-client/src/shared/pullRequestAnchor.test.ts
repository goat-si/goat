import { expect, it } from "vitest";
import {
  parsePullRequestAnchor,
} from "./pullRequestAnchor.ts";

const url = "https://github.com/owner/repo/pull/7";
it("handles encoded hashes and rejects invalid line numbers and URLs", () => {
  expect(parsePullRequestAnchor(`${url}#%64iscussion_r123`)).toEqual({
    kind: "timeline",
    anchor: "discussion_r123",
  });
  expect(parsePullRequestAnchor(`${url}#diff-abcR0`)).toBeNull();
  expect(parsePullRequestAnchor(`${url}#diff-abcR9999999999999999999`)).toBeNull();
  expect(parsePullRequestAnchor("invalid")).toBeNull();
  expect(parsePullRequestAnchor(url)).toBeNull();
  expect(parsePullRequestAnchor(`${url}#unknown`)).toEqual({ kind: "summary", anchor: "unknown" });
  expect(parsePullRequestAnchor(`${url}/files-not-a-tab`)).toBeNull();
  expect(parsePullRequestAnchor(`${url}/commits/main`)).toBeNull();
  expect(parsePullRequestAnchor(`${url}/checks/extra`)).toBeNull();
});
