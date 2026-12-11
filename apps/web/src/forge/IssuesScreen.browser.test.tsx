import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { V1Boundary } from "../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort } from "./forgeUi.fixtures.ts";
import { V1PullRequestsScreen } from "./V1PullRequestsScreen.tsx";
import { V1IssueDetailSurface } from "./V1IssueDetailSurface.tsx";
import { V1IssuesScreen } from "./V1IssuesScreen.tsx";
import type { CommandBody } from "../host/wire.ts";

let cleanup = () => {};
afterEach(() => { cleanup(); installForgePort(null); });

it("creates an issue from the issue list and refreshes the list", async () => {
  const calls: Array<Omit<CommandBody<"issue_write">, "type">> = [];
  let searches = 0;
  const port = { ...createTestForgePort({ enabled: true }), supportsIssueSearch: () => true, searchIssues: async () => { searches++; return { items: [], hasMore: false, incomplete: false }; }, supportsIssueWrite: () => true, issueWrite: async (input: Omit<CommandBody<"issue_write">, "type">) => {
    calls.push(input);
    if (input.input.kind === "capabilities") return { kind: "capabilities" as const, accountId: "viewer-1", create: true, comment: true, update: true, close: true, reopen: true, metadata: true };
    if (input.input.kind === "candidates") return { kind: "candidates" as const, labels: ["bug"], assignees: [], truncated: false };
    return { kind: "created" as const, number: 24, url: "https://github.com/goat-si/goat/issues/24" };
  } };
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1IssuesScreen port={port} projects={[{ id: "p", title: "goat", workspaceRoot: "/repo" }]} repositories={[{ title: "goat", cwd: "/repo", host: "github.com", repository: "goat-si/goat" }]} version={1} onBack={() => {}} /></V1Boundary>);
  await expect.poll(() => searches).toBeGreaterThan(0);
  await page.getByRole("button", { name: "New issue" }).click();
  await page.getByRole("textbox", { name: "Issue title" }).fill("New issue title");
  await page.getByRole("checkbox", { name: "bug" }).click();
  await page.getByRole("button", { name: "Create issue" }).click();
  await expect.element(page.getByRole("link", { name: "Open issue" })).toHaveAttribute("href", "https://github.com/goat-si/goat/issues/24");
  // The notice sits below the toolbar so the top row keeps one line.
  expect(document.querySelector("[data-issues-toolbar-top] [role=status]")).toBeNull();
  await expect.poll(() => searches).toBeGreaterThan(1);
  expect(calls.find((call) => call.input.kind === "create")).toMatchObject({ cwd: "/repo", expectedAccountId: "viewer-1", input: { kind: "create", title: "New issue title", labels: ["bug"] } });
});

it("keeps an uncertain create locked across navigation until a successful explicit refresh", async () => {
  let calls = 0, searches = 0, failRefresh = false, failIdentity = false;
  const repo = { title: "goat", cwd: "/repo", host: "github.com", repository: "uncertain/navigation" };
  const port = { ...createTestForgePort({ enabled: true }), supportsIssueSearch: () => true, searchIssues: async () => { searches++; if (failRefresh) throw new Error("offline"); return { items: [], hasMore: false, incomplete: false }; }, supportsIssueWrite: () => true, issueWrite: async (input: Omit<CommandBody<"issue_write">, "type">) => {
    if (input.input.kind === "capabilities") { if (failIdentity) throw new Error("origin changed"); return { kind: "capabilities" as const, accountId: "viewer-1", create: true, comment: false, update: false, close: false, reopen: false, metadata: false }; }
    calls++; throw Object.assign(new Error("lost"), { code: "unknown_outcome" });
  } };
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  const screen = () => <V1Boundary><V1IssuesScreen port={port} projects={[{ id: "p", title: "goat", workspaceRoot: "/repo" }]} repositories={[repo]} version={1} onBack={() => {}} /></V1Boundary>;
  root.render(screen());
  await expect.poll(() => searches).toBe(1);
  await page.getByRole("button", { name: "New issue" }).click();
  await page.getByRole("textbox", { name: "Issue title" }).fill("Bug");
  await page.getByRole("button", { name: "Create issue" }).click();
  await expect.element(page.getByRole("alert")).toBeVisible();
  root.render(<V1Boundary><div>Other screen</div></V1Boundary>);
  await expect.element(page.getByText("Other screen")).toBeVisible();
  root.render(screen());
  await expect.poll(() => searches).toBe(2);
  await page.getByRole("button", { name: "New issue" }).click();
  await page.getByRole("textbox", { name: "Issue title" }).fill("Bug");
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeDisabled();
  await page.getByRole("button", { name: "Cancel" }).click();
  failRefresh = true;
  await page.getByRole("button", { name: "Refresh issues" }).click();
  await expect.element(page.getByRole("button", { name: "Retry" })).toBeVisible();
  await page.getByRole("button", { name: "New issue" }).click();
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeDisabled();
  await page.getByRole("button", { name: "Cancel" }).click();
  failRefresh = false;
  failIdentity = true;
  await page.getByRole("button", { name: "Refresh issues" }).click();
  await expect.poll(() => searches).toBe(4);
  await expect.element(page.getByRole("button", { name: "Refresh issues" })).toBeEnabled();
  failIdentity = false;
  await page.getByRole("button", { name: "New issue" }).click();
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeDisabled();
  await page.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Refresh issues" }).click();
  await expect.poll(() => searches).toBe(6);
  await page.getByRole("button", { name: "New issue" }).click();
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeEnabled();
  expect(calls).toBe(1);
});

it("shows a found issue and releases the lock only after a successful targeted re-check", async () => {
  let writes = 0, failRecheck = true, targeted = 0;
  const repo = { title: "web", cwd: "/repo", host: "github.com", repository: "uncertain/found" };
  const item = { host: repo.host, repository: repo.repository, number: 31, url: "https://github.com/uncertain/found/issues/31", title: "Bug", state: "closed" as const, stateReason: null, commentCount: 0, author: null, labels: [], assignees: [], updatedAt: "2026-12-01T00:00:00Z" };
  const port = { ...createTestForgePort({ enabled: true }), supportsIssueSearch: () => true, searchIssues: async ({ input }: { input: { createdSince?: string } }) => {
    if (!input.createdSince) return { items: [], hasMore: true, nextPage: 2, incomplete: false };
    targeted++; if (failRecheck) throw new Error("offline");
    return { items: [item], hasMore: true, nextPage: 2, incomplete: false };
  }, supportsIssueWrite: () => true, issueWrite: async (input: Omit<CommandBody<"issue_write">, "type">) => {
    if (input.input.kind === "capabilities") return { kind: "capabilities" as const, accountId: "viewer-1", create: true, comment: false, update: false, close: false, reopen: false, metadata: false };
    writes++; throw Object.assign(new Error("lost"), { code: "unknown_outcome" });
  } };
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1IssuesScreen port={port} projects={[{ id: "p", title: "web", workspaceRoot: "/repo" }]} repositories={[repo]} version={1} onBack={() => {}} /></V1Boundary>);
  await page.getByRole("button", { name: "New issue" }).click();
  await page.getByRole("textbox", { name: "Issue title" }).fill("Bug");
  await page.getByRole("button", { name: "Create issue" }).click();
  await expect.element(page.getByRole("alert")).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Refresh issues" }).click();
  await expect.element(page.getByText("Could not verify whether the issue was created. Check GitHub and try again.")).toBeVisible();
  await page.getByRole("button", { name: "New issue" }).click();
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeDisabled();
  await page.getByRole("button", { name: "Cancel" }).click();
  failRecheck = false;
  await page.getByRole("button", { name: "Refresh issues" }).click();
  await expect.element(page.getByRole("link", { name: "Open issue" })).toHaveAttribute("href", item.url);
  await page.getByRole("button", { name: "New issue" }).click();
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeEnabled();
  expect(targeted).toBe(2);
  expect(writes).toBe(1);
});

it("does not unlock from a paginated ordinary list when the targeted re-check is incomplete", async () => {
  let calls = 0;
  const requests: Array<{ createdSince?: string }> = [];
  const repo = { title: "goat", cwd: "/repo", host: "github.com", repository: "uncertain/paginated" };
  const port = { ...createTestForgePort({ enabled: true }), supportsIssueSearch: () => true, searchIssues: async ({ input }: { input: { createdSince?: string } }) => {
    requests.push(input);
    return input.createdSince ? { items: [], hasMore: false, incomplete: true } : { items: [], hasMore: true, nextPage: 2, incomplete: false };
  }, supportsIssueWrite: () => true, issueWrite: async (input: Omit<CommandBody<"issue_write">, "type">) => {
    if (input.input.kind === "capabilities") return { kind: "capabilities" as const, accountId: "viewer-1", create: true, comment: false, update: false, close: false, reopen: false, metadata: false };
    calls++; throw Object.assign(new Error("lost"), { code: "unknown_outcome" });
  } };
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1IssuesScreen port={port} projects={[{ id: "p", title: "goat", workspaceRoot: "/repo" }]} repositories={[repo]} version={1} onBack={() => {}} /></V1Boundary>);
  await page.getByRole("button", { name: "New issue" }).click();
  await page.getByRole("textbox", { name: "Issue title" }).fill("Bug");
  await page.getByRole("button", { name: "Create issue" }).click();
  await expect.element(page.getByRole("alert")).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Refresh issues" }).click();
  await expect.poll(() => requests.some((request) => typeof request.createdSince === "string")).toBe(true);
  await page.getByRole("button", { name: "New issue" }).click();
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeDisabled();
  expect(calls).toBe(1);
});

it("posts a comment and closes the issue from the detail surface", async () => {
  const calls: Array<Omit<CommandBody<"issue_write">, "type">> = [];
  let closed = false, commented = false, commentsReads = 0;
  const issue = { host: "github.com", repository: "goat-si/goat", number: 23 };
  const port = { ...createTestForgePort({ enabled: true }), supportsIssueGet: () => true, getIssue: async () => ({ ...issue, url: "https://github.com/goat-si/goat/issues/23", title: "Repair cache", state: closed ? "closed" as const : "open" as const, stateReason: closed ? "completed" : null, body: "Details", commentCount: commented ? 1 : 0, author: null, labels: [], assignees: [] }), supportsIssueComments: () => true, getIssueComments: async () => { commentsReads++; return { page: 1, hasOlder: false, items: commented ? [{ id: 12, url: "https://github.com/goat-si/goat/issues/23#issuecomment-12", body: "New comment", createdAt: "2026-12-01T00:00:00Z", author: null }] : [] }; }, supportsIssueWrite: () => true, issueWrite: async (input: Omit<CommandBody<"issue_write">, "type">) => {
    calls.push(input);
    if (input.input.kind === "capabilities") return { kind: "capabilities" as const, accountId: "viewer-1", create: true, comment: true, update: true, close: true, reopen: true, metadata: false };
    if (input.input.kind === "comment") commented = true;
    if (input.input.kind === "state") closed = true;
    return { kind: "applied" as const };
  } };
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1IssueDetailSurface port={port} cwd="/repo" issue={issue} threadId="t1" machine={{ nodeId: "owner", name: "Owner" }} onBack={() => {}} /></V1Boundary>);
  await page.getByRole("textbox", { name: "Issue comment" }).fill("New comment");
  await page.getByRole("button", { name: "Post comment" }).click();
  await expect.element(page.getByText("New comment", { exact: true })).toBeVisible();
  expect(commentsReads).toBeGreaterThan(1);
  await page.getByRole("button", { name: "Close issue" }).click();
  (page.getByRole("button", { name: "Confirm close" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => closed).toBe(true);
  expect(calls.find((call) => call.input.kind === "comment")).toMatchObject({ expectedAccountId: "viewer-1", machine: { nodeId: "owner" }, threadId: "t1" });
  expect(calls.find((call) => call.input.kind === "state")).toMatchObject({ input: { kind: "state", state: "closed", stateReason: "completed" } });
});

it("does not offer editing for a truncated issue body", async () => {
  const issue = { host: "github.com", repository: "goat-si/goat", number: 23 };
  const port = { ...createTestForgePort({ enabled: true }), supportsIssueGet: () => true, getIssue: async () => ({ ...issue, url: "https://github.com/goat-si/goat/issues/23", title: "Long issue", state: "open" as const, stateReason: null, body: "prefix", bodyTruncated: true, commentCount: 0, author: null, labels: [], assignees: [] }), supportsIssueWrite: () => true, issueWrite: async () => ({ kind: "capabilities" as const, accountId: "viewer-1", create: true, comment: true, update: true, close: true, reopen: true, metadata: true }) };
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1IssueDetailSurface port={port} cwd="/repo" issue={issue} threadId={null} onBack={() => {}} /></V1Boundary>);
  await expect.element(page.getByRole("button", { name: "Close issue" })).toBeVisible();
  expect(Array.from(document.querySelectorAll("button")).some((button) => button.textContent === "Edit issue")).toBe(false);
});

it("opens a repository issue list and submits its filters to the host", async () => {
  const requests: unknown[] = [];
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsIssueSearch: () => true, searchIssues: async (input) => {
    requests.push(input); return { items: [{ host: "github.com", repository: "goat-si/goat", number: 23, url: "https://github.com/goat-si/goat/issues/23", title: "Repair cache", state: input.input.state, stateReason: null, commentCount: 0, author: null, labels: [], assignees: [], updatedAt: "2026-12-01T00:00:00Z" }], hasMore: false, incomplete: false };
  }, supportsIssueGet: () => true, getIssue: async () => ({ host: "github.com", repository: "goat-si/goat", number: 23, url: "https://github.com/goat-si/goat/issues/23", title: "Repair cache", state: "open", stateReason: null, body: "Details", commentCount: 0, author: null, labels: [], assignees: [] }) });
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1PullRequestsScreen projects={[{ id: "p", title: "goat", workspaceRoot: "/repo", archivedAt: null, deletedAt: null }]} projectsUnavailable={null} /></V1Boundary>);
  await page.getByRole("button", { name: "Issues", exact: true }).click();
  await page.getByRole("textbox", { name: "Search issues" }).fill("cache");
  await page.getByRole("textbox", { name: "Labels" }).fill("bug");
  await page.getByRole("checkbox", { name: "Assigned to me" }).click();
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect.element(page.getByRole("button", { name: /#23.*Repair cache/ })).toBeVisible();
  expect(requests.at(-1)).toMatchObject({ cwd: "/repo", input: { state: "open", query: "cache", labels: ["bug"], assignedToMe: true, page: 1 } });
  await page.getByRole("combobox", { name: "Status" }).selectOptions("closed");
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await expect.poll(() => (requests.at(-1) as { input: { state: string } }).input.state).toBe("closed");
  await page.getByRole("button", { name: /#23.*Repair cache/ }).click();
  await expect.element(page.getByRole("heading", { name: "Repair cache" })).toBeVisible();
});

it("disables issue search when the host has not advertised it", async () => {
  installForgePort(createTestForgePort({ enabled: true }));
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1PullRequestsScreen projects={[{ id: "p", title: "goat", workspaceRoot: "/repo", archivedAt: null, deletedAt: null }]} projectsUnavailable={null} /></V1Boundary>);
  await page.getByRole("button", { name: "Issues", exact: true }).click();
  await expect.element(page.getByText("Issue search is unavailable.")).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Search", exact: true })).toBeDisabled();
});

it("continues a size-limited search response within the same page", async () => {
  const requests: Array<{ page: number; offset?: number }> = [];
  const item = (number: number) => ({ host: "github.com", repository: "goat-si/goat", number, url: `https://github.com/goat-si/goat/issues/${number}`, title: `Issue ${number}`, state: "open" as const, stateReason: null, commentCount: 0, author: null, labels: [], assignees: [], updatedAt: "2026-12-01T00:00:00Z" });
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsIssueSearch: () => true, searchIssues: async ({ input }) => {
    requests.push({ page: input.page, ...(input.offset === undefined ? {} : { offset: input.offset }) });
    return input.offset === undefined ? { items: [item(1)], hasMore: true, incomplete: false, nextPage: 1, nextOffset: 1 } : { items: [item(2)], hasMore: false, incomplete: false };
  } });
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el); cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><V1PullRequestsScreen projects={[{ id: "p", title: "goat", workspaceRoot: "/repo", archivedAt: null, deletedAt: null }]} projectsUnavailable={null} /></V1Boundary>);
  await page.getByRole("button", { name: "Issues", exact: true }).click();
  await expect.element(page.getByRole("button", { name: /#1 Issue 1/ })).toBeVisible();
  await page.getByRole("button", { name: "More issues" }).click();
  await expect.element(page.getByRole("button", { name: /#2 Issue 2/ })).toBeVisible();
  await expect.element(page.getByRole("button", { name: /#1 Issue 1/ })).toBeVisible();
  expect(requests).toEqual([{ page: 1 }, { page: 1, offset: 1 }]);
});
