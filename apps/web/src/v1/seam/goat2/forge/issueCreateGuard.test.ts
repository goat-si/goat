import { expect, it } from "vitest";
import { beginIssueCreate, captureUnknownIssueCreate, clearRefreshedIssueCreate, finishIssueCreate, issueCreateState } from "./issueCreateGuard.ts";

it("scopes uncertain creates to a repository and ignores refreshes started while pending", () => {
  const a = { host: "github.com", repository: "guard/a" };
  const b = { host: "github.com", repository: "guard/b" };
  const attempt = beginIssueCreate(a);
  expect(attempt).not.toBeNull();
  if (!attempt) return;
  expect(beginIssueCreate({ host: "GITHUB.COM", repository: "GUARD/A" })).toBeNull();
  expect(issueCreateState(b)).toBeNull();
  const beforeResult = captureUnknownIssueCreate(a);
  finishIssueCreate(a, attempt, true);
  clearRefreshedIssueCreate(a, beforeResult);
  expect(issueCreateState(a)).toBe("unknown");
  const afterResult = captureUnknownIssueCreate(a);
  clearRefreshedIssueCreate(b, afterResult);
  expect(issueCreateState(a)).toBe("unknown");
  clearRefreshedIssueCreate(a, afterResult);
  expect(issueCreateState(a)).toBeNull();
});
