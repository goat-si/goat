import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort } from "./forgeUi.fixtures.ts";
import { V1PullRequestsScreen } from "./V1PullRequestsScreen.tsx";

let cleanup = () => {};
afterEach(() => { cleanup(); installForgePort(null); });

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
