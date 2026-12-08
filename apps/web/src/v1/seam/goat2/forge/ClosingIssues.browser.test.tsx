import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_DETAIL } from "./forgeUi.fixtures.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";

let cleanup = () => {};
afterEach(() => { cleanup(); installForgePort(null); });
it("shows closing issues with state, cross-repository identity and safe links", async () => {
  const detail = { ...PR_DETAIL, closingIssues: { totalCount: 12, issues: [
    { number: 23, title: "Repair cache", state: "open", url: "https://github.com/other/repo/issues/23", repository: "other/repo" },
    { number: 24, title: "Unsafe", state: "closed", url: "javascript:alert(1)", repository: "goat-si/goat" },
  ] } };
  installForgePort(createTestForgePort({ enabled: true, detail }));
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
  const link = page.getByRole("link", { name: /#23.*Repair cache/ });
  await expect.element(link).toHaveAttribute("href", "https://github.com/other/repo/issues/23");
  expect(document.querySelector("[data-closing-issues]")?.textContent).toContain("other/repo");
  expect(document.querySelector("[data-closing-issues]")?.textContent).toContain("open");
  expect(document.querySelector("[data-closing-issues]")?.textContent).toContain("closed");
  expect(document.querySelector("[data-closing-issues]")?.textContent).toContain("+10 more");
  expect(document.querySelector('a[href^="javascript:"]')).toBeNull();
});

it("opens a closing issue in a detail panel using the scoped issue read", async () => {
  const detail = { ...PR_DETAIL, closingIssues: { totalCount: 1, issues: [
    { number: 23, title: "Repair cache", state: "open", url: "https://github.com/other/repo/issues/23", repository: "other/repo" },
  ] } };
  const calls: unknown[] = [];
  installForgePort({ ...createTestForgePort({ enabled: true, detail }), supportsIssueGet: () => true, getIssue: async (input) => {
    calls.push(input);
    return { host: "github.com", repository: "other/repo", number: 23, url: "https://github.com/other/repo/issues/23", title: "Repair cache", state: "open", stateReason: null, body: "**Cache** needs repair\n\n[unsafe](javascript:alert(1))\n\n<script>alert(1)</script>", bodyTruncated: true, commentCount: 0, author: { login: "author", name: null, avatarUrl: null }, labels: [{ name: "bug", color: "ff0000" }], assignees: [{ login: "alice", name: null, avatarUrl: null }] };
  } });
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  await page.getByRole("button", { name: /#23.*Repair cache/ }).click();
  await expect.element(page.getByRole("heading", { name: "Repair cache" })).toBeVisible();
  expect(document.querySelector("[data-issue-detail]")?.textContent).toContain("alice");
  expect(document.querySelector("[data-issue-detail]")?.textContent).toContain("bug");
  expect(document.querySelector("[data-issue-detail] strong")?.textContent).toBe("Cache");
  expect(document.querySelector('[data-issue-detail] a[href^="javascript:"]')).toBeNull();
  expect(document.querySelector("[data-issue-detail] script")).toBeNull();
  await expect.element(page.getByRole("link", { name: "Open on GitHub" })).toHaveAttribute("href", "https://github.com/other/repo/issues/23");
  expect(calls).toEqual([{ cwd: "/repo", issue: { host: "github.com", repository: "other/repo", number: 23 }, threadId: "t1" }]);
  await page.getByRole("button", { name: "Back to pull request" }).click();
  await expect.element(page.getByRole("button", { name: /#23.*Repair cache/ })).toBeVisible();
});

it("loads the latest comments and retrieves one older page", async () => {
  const detail = { ...PR_DETAIL, closingIssues: { totalCount: 1, issues: [{ number: 23, title: "Repair cache", state: "open", url: "https://github.com/other/repo/issues/23", repository: "other/repo" }] } };
  const pages: number[] = [];
  installForgePort({ ...createTestForgePort({ enabled: true, detail }), supportsIssueGet: () => true, getIssue: async () => ({ host: "github.com", repository: "other/repo", number: 23, url: "https://github.com/other/repo/issues/23", title: "Repair cache", state: "open", stateReason: null, body: "Details", commentCount: 31, author: null, labels: [], assignees: [] }), supportsIssueComments: () => true, getIssueComments: async (input) => {
    pages.push(input.page); const n = input.page === 0 ? 2 : input.page; return { page: n, items: [{ id: n, url: `https://github.com/other/repo/issues/23#issuecomment-${n}`, body: n === 2 ? "Newest comment" : "Older comment", ...(n === 2 ? { truncated: true } : {}), createdAt: "2026-12-01T00:00:00Z", author: null }], hasOlder: n > 1 };
  } });
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  await page.getByRole("button", { name: /#23.*Repair cache/ }).click();
  await expect.element(page.getByText("Newest comment")).toBeVisible();
  await expect.element(page.getByRole("link", { name: "Open on GitHub" })).toHaveAttribute("href", "https://github.com/other/repo/issues/23#issuecomment-2");
  await page.getByRole("button", { name: "Load older comments" }).click();
  await expect.element(page.getByText("Older comment")).toBeVisible();
  expect(pages).toEqual([0, 1]);
});

it("loads the server's newest page even when detail reported zero comments", async () => {
  const detail = { ...PR_DETAIL, closingIssues: { totalCount: 1, issues: [{ number: 23, title: "Repair cache", state: "open", url: "https://github.com/other/repo/issues/23", repository: "other/repo" }] } };
  const pages: number[] = [];
  installForgePort({ ...createTestForgePort({ enabled: true, detail }), supportsIssueGet: () => true, getIssue: async () => ({ host: "github.com", repository: "other/repo", number: 23, url: "https://github.com/other/repo/issues/23", title: "Repair cache", state: "open", stateReason: null, body: "Details", commentCount: 0, author: null, labels: [], assignees: [] }), supportsIssueComments: () => true, getIssueComments: async (input) => {
    pages.push(input.page); return { page: 1, items: [{ id: 1, url: "https://github.com/other/repo/issues/23#issuecomment-1", body: "Arrived after detail", createdAt: "2026-12-01T00:00:00Z", author: null }], hasOlder: false };
  } });
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  await page.getByRole("button", { name: /#23.*Repair cache/ }).click();
  await expect.element(page.getByText("Arrived after detail")).toBeVisible();
  expect(pages).toEqual([0]);
});

it("does not infer the latest page when an older host omits it", async () => {
  const detail = { ...PR_DETAIL, closingIssues: { totalCount: 1, issues: [{ number: 23, title: "Repair cache", state: "open", url: "https://github.com/other/repo/issues/23", repository: "other/repo" }] } };
  installForgePort({ ...createTestForgePort({ enabled: true, detail }), supportsIssueGet: () => true, getIssue: async () => ({ host: "github.com", repository: "other/repo", number: 23, url: "https://github.com/other/repo/issues/23", title: "Repair cache", state: "open", stateReason: null, body: "Details", commentCount: 31, author: null, labels: [], assignees: [] }), supportsIssueComments: () => true, getIssueComments: async () => ({ items: [], hasOlder: true }) });
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  await page.getByRole("button", { name: /#23.*Repair cache/ }).click();
  await expect.element(page.getByRole("alert")).toBeVisible();
  expect(document.querySelector('[data-issue-detail] [role="alert"]')?.textContent).toContain("Comments are unavailable");
});

it("bounds retained comment pages and can reload newer pages", async () => {
  const detail = { ...PR_DETAIL, closingIssues: { totalCount: 1, issues: [{ number: 23, title: "Repair cache", state: "open", url: "https://github.com/other/repo/issues/23", repository: "other/repo" }] } };
  installForgePort({ ...createTestForgePort({ enabled: true, detail }), supportsIssueGet: () => true, getIssue: async () => ({ host: "github.com", repository: "other/repo", number: 23, url: "https://github.com/other/repo/issues/23", title: "Repair cache", state: "open", stateReason: null, body: "Details", commentCount: 12, author: null, labels: [], assignees: [] }), supportsIssueComments: () => true, getIssueComments: async (input) => {
    const n = input.page === 0 ? 6 : input.page; return { page: n, items: [{ id: n, url: `https://github.com/other/repo/issues/23#issuecomment-${n}`, body: `Page ${n} comment`, createdAt: "2026-12-01T00:00:00Z", author: null }], hasOlder: n > 1 };
  } });
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  await page.getByRole("button", { name: /#23.*Repair cache/ }).click();
  await expect.element(page.getByText("Page 6 comment")).toBeVisible();
  for (const n of [5, 4, 3]) { await page.getByRole("button", { name: "Load older comments" }).click(); await expect.element(page.getByText(`Page ${n} comment`)).toBeVisible(); }
  expect(document.querySelector("[data-issue-detail]")?.textContent).not.toContain("Page 6 comment");
  await page.getByRole("button", { name: "Load newer comments" }).click();
  await expect.element(page.getByText("Page 6 comment")).toBeVisible();
  expect(document.querySelector("[data-issue-detail]")?.textContent).not.toContain("Page 3 comment");
  await page.getByRole("button", { name: "Load older comments" }).click();
  await expect.element(page.getByText("Page 3 comment")).toBeVisible();
});

it("hides the closing-issues row for empty data", async () => {
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  const render = () => root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  installForgePort(createTestForgePort({ enabled: true, detail: { ...PR_DETAIL, closingIssues: { totalCount: 0, issues: [] } } }));
  render();
  await expect.element(page.getByText("S12 forge UI slice")).toBeVisible();
  expect(document.querySelector("[data-closing-issues]")).toBeNull();
});

it("hides closing issues for a non-GitHub provider", async () => {
  const detail = { ...PR_DETAIL, summary: { ...PR_DETAIL.summary, url: "https://gitlab.com/team/repo/-/merge_requests/7" }, closingIssues: { totalCount: 1, issues: [{ number: 5, title: "Issue", state: "open", url: "https://gitlab.com/team/repo/-/issues/5", repository: "team/repo" }] } };
  installForgePort(createTestForgePort({ enabled: true, detail }));
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
  await expect.element(page.getByText("S12 forge UI slice")).toBeVisible();
  expect(document.querySelector("[data-closing-issues]")).toBeNull();
});
