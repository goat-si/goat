import { strict as assert } from "node:assert";
import { test } from "node:test";
import { boundedClosingIssues, closingIssuesBudgetMs } from "../../src/drivers/github.ts";

test("the optional closing-issues read shares the detail deadline", () => {
  assert.equal(closingIssuesBudgetMs(0), 5_000);
  assert.equal(closingIssuesBudgetMs(16_000), 4_000);
  // A slow core read (the review's 26 s case) leaves no time: the core detail returns at once.
  assert.equal(closingIssuesBudgetMs(19_900), 0);
  assert.equal(closingIssuesBudgetMs(26_000), 0);
  assert.equal(closingIssuesBudgetMs(-5), 5_000);
});

test("closing issues with a malformed or credentialed URL are dropped", () => {
  const issue = { number: 1, title: "t", state: "open" as const, url: "https://github.com/o/r/issues/1", repository: "o/r" };
  assert.ok(boundedClosingIssues({ totalCount: 1, issues: [issue] }, "github.com"));
  for (const url of ["not a url", "javascript:alert(1)", "https://user:pw@github.com/o/r/issues/1"]) {
    assert.equal(boundedClosingIssues({ totalCount: 1, issues: [{ ...issue, url }] }, "github.com"), undefined, url);
  }
});

test("closing issue links must use HTTPS on the pull request host", () => {
  const issue = { number: 1, title: "t", state: "open" as const, url: "https://github.com/o/r/issues/1", repository: "o/r" };
  assert.ok(boundedClosingIssues({ totalCount: 1, issues: [issue] }, "github.com"));
  for (const url of ["http://github.com/o/r/issues/1", "https://evil.example/o/r/issues/1", "https://github.com.evil.example/o/r/issues/1", "https://github.com:8443/o/r/issues/1"]) {
    assert.equal(boundedClosingIssues({ totalCount: 1, issues: [{ ...issue, url }] }, "github.com"), undefined, url);
  }
  assert.ok(boundedClosingIssues({ totalCount: 1, issues: [{ ...issue, url: "https://git.example:8443/o/r/issues/1" }] }, "git.example:8443"));
});
