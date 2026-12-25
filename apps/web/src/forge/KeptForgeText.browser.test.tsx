// Text typed into pull requests and issues stays when its form goes away: another row, Back, or a lost connection.
import type { ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { PullRequestPermissionsResult } from "@goat2/contracts-rs";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { installForgePort, type ForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures.ts";
import { IssueDetailActions, type IssueExecute, type IssueInput, type IssueResult } from "./IssueWriteControls.tsx";
import { V1PullRequestsScreen } from "./V1PullRequestsScreen.tsx";

let end = () => {};
afterEach(() => { end(); installForgePort(null); localStorage.clear(); });

function mount() {
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const row = document.createElement("div");
  row.style.cssText = "display:flex;width:1400px;height:800px";
  document.body.append(row);
  const root = createRoot(row);
  end = () => { root.unmount(); client.close(); row.remove(); };
  return (node: ReactNode) => root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary style={{ display: "flex", flex: 1 }}>{node}</V1Boundary></HostProvider>,
  );
}

const PROJECTS = [{ id: "p", title: "goat", workspaceRoot: "/repo", archivedAt: null, deletedAt: null }];
const OTHER = { ...PR_OPEN, number: 7713, title: "Other pull request", url: "https://github.com/goat-si/goat/pull/7713" };
const permissions = { capabilities: { diff: false, comment: false, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false }, edit: { changeRequest: true, comment: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false, editChangeRequest: true } } as unknown as PullRequestPermissionsResult;

it("keeps a description over Escape and another pull request, and never replaces a newer one silently", async () => {
  await page.viewport(1440, 900);
  let body = "First version.";
  const updatePr = vi.fn(async () => ({}));
  installForgePort({
    ...createTestForgePort({ enabled: true }),
    listPullRequests: async () => ({ scopeId: "s", host: "github.com", repository: "goat-si/goat", items: [PR_OPEN, OTHER], truncated: false, continues: false }),
    getPullRequest: async ({ pullRequest }) => { const summary = pullRequest.number === OTHER.number ? OTHER : PR_OPEN; return { summary, detail: { ...PR_DETAIL, summary, body } }; },
    supportsPrMethod: (name) => name === "pull_request_capabilities" || name === "pull_request_update",
    getPrCapabilities: async () => permissions, updatePr,
  } as ForgePort);
  mount()(<V1PullRequestsScreen projects={PROJECTS} projectsUnavailable={null} />);
  const row = (number: number) => page.elementLocator(document.querySelector(`[data-pulls-row="github.com/goat-si/goat#${number}"]`)!);
  await expect.poll(() => document.querySelectorAll("[data-pulls-row]").length).toBe(2);
  await row(7712).click();
  await page.getByRole("button", { name: "Edit description" }).click();
  const field = page.getByRole("textbox", { name: "Pull request description" });
  await field.fill("What I was writing");
  await userEvent.keyboard("{Escape}");
  await expect.element(field).toHaveValue("What I was writing");
  await expect.poll(() => document.activeElement?.tagName).not.toBe("TEXTAREA");

  await row(7713).click();
  await expect.element(page.getByRole("button", { name: "Edit description" })).toBeVisible();
  expect(document.querySelector("[data-pulls-detail-pane] textarea")).toBeNull();
  // The next Escape, outside any field, closes the pane.
  await userEvent.keyboard("{Escape}");
  await expect.poll(() => document.querySelector("[data-pulls-detail-pane]")).toBeNull();
  body = "Second version, saved elsewhere.";
  await row(7712).click();
  await expect.element(field).toHaveValue("What I was writing");
  await expect.element(page.getByText("This changed while you were writing. Saving replaces the new version.")).toBeVisible();
  expect(updatePr).not.toHaveBeenCalled();
  await page.getByRole("button", { name: "Replace with mine" }).click();
  await expect.poll(() => updatePr.mock.calls.length).toBe(1);
  await expect.element(page.getByRole("button", { name: "Edit description" })).toBeVisible();
});

const target = (number: number) => ({ cwd: "/repo", host: "github.com", repository: "acme/web", number });
const executor = (answer: (input: IssueInput) => Promise<IssueResult> = async () => ({ kind: "applied" })) => vi.fn<IssueExecute>(async (_target, input) =>
  input.kind === "capabilities" ? { kind: "capabilities", accountId: "me", create: true, comment: true, update: true, close: true, reopen: true, metadata: false } : answer(input));

it("keeps an issue comment for its issue until it is posted", async () => {
  const show = mount();
  let fail = true;
  const execute = executor(async (input) => { if (input.kind === "comment" && fail) throw new Error("no"); return { kind: "applied" }; });
  const issue = (number: number) => <IssueDetailActions key={number} target={target(number)} state="open" execute={execute} onChanged={() => {}} />;
  const field = page.getByRole("textbox", { name: "Issue comment" });
  show(issue(1));
  await field.fill("Half a thought");
  show(<p>list</p>);
  await expect.element(page.getByText("list")).toBeVisible();
  show(issue(2));
  await expect.element(field).toHaveValue("");
  show(issue(1));
  await expect.element(field).toHaveValue("Half a thought");
  // Closing the issue posts no comment, so it drops none.
  await page.getByRole("button", { name: "Close issue" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Confirm close" }).click();
  await expect.poll(() => execute.mock.calls.some(([, input]) => input.kind === "state")).toBe(true);
  await expect.element(page.getByRole("alertdialog")).not.toBeInTheDocument();
  await expect.element(field).toHaveValue("Half a thought");
  await page.getByRole("button", { name: "Post comment" }).click();
  await expect.element(page.getByRole("alert")).toBeVisible();
  await expect.element(field).toHaveValue("Half a thought");
  fail = false;
  await page.getByRole("button", { name: "Post comment" }).click();
  await expect.element(field).toHaveValue("");
});

it("keeps an issue edit, follows what was not touched and names a newer version", async () => {
  const show = mount();
  const execute = executor();
  const issue = (title: string, body: string) => <IssueDetailActions key={title + body} target={target(3)} state="open" issue={{ title, body, labels: [], assignees: [] }} execute={execute} onChanged={() => {}} />;
  show(issue("Old title", "Old body"));
  await page.getByRole("button", { name: "Edit issue" }).click();
  await page.getByRole("textbox", { name: "Description" }).fill("My body");
  show(<p>list</p>);
  show(issue("New title", "Old body"));
  await page.getByRole("button", { name: "Edit issue" }).click();
  await expect.element(page.getByRole("textbox", { name: "Issue title" })).toHaveValue("New title");
  await expect.element(page.getByRole("textbox", { name: "Description" })).toHaveValue("My body");
  await expect.element(page.getByRole("button", { name: "Save changes" })).toBeEnabled();
  show(issue("New title", "Their body"));
  await page.getByRole("button", { name: "Edit issue" }).click();
  await expect.element(page.getByRole("button", { name: "Use the new version" })).toBeVisible();
  await page.getByRole("button", { name: "Replace with mine" }).click();
  await expect.poll(() => execute.mock.calls.find(([, input]) => input.kind === "update")?.[1]).toEqual({ kind: "update", body: "My body" });
});

it("keeps the new issue dialog open over a short drop, and its text over a long one", async () => {
  const listeners = new Set<() => void>();
  let connection: "open" | "back soon" | "gone" = "open", version = 1;
  const go = (next: typeof connection) => { connection = next; version += 1; for (const listener of [...listeners]) listener(); };
  installForgePort({
    ...createTestForgePort({ enabled: true }),
    isEnabled: () => connection === "open", isReconnecting: () => connection === "back soon", getVersion: () => version,
    subscribe: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    listPullRequests: async () => ({ scopeId: "s", host: "github.com", repository: "goat-si/goat", items: [], truncated: false, continues: false }),
    supportsIssueWrite: () => connection === "open",
    issueWrite: async ({ input }) => input.kind === "capabilities"
      ? { kind: "capabilities", accountId: "me", create: true, comment: true, update: true, close: true, reopen: true, metadata: false }
      : { kind: "created", number: 9, url: "https://github.com/goat-si/goat/issues/9" },
  } as ForgePort);
  mount()(<V1PullRequestsScreen projects={PROJECTS} projectsUnavailable={null} />);
  const open = page.getByRole("button", { name: "New issue" }), title = page.getByRole("textbox", { name: "Issue title" });
  await expect.element(open).toBeEnabled();
  await open.click();
  await title.fill("It breaks");
  await page.getByRole("textbox", { name: "Description" }).fill("Every time");
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeEnabled();
  go("back soon");
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeDisabled();
  await expect.element(title).toHaveValue("It breaks");
  go("gone");
  await expect.element(title).not.toBeInTheDocument();
  go("open");
  await expect.element(open).toBeEnabled();
  await open.click();
  await expect.element(title).toHaveValue("It breaks");
  await expect.element(page.getByRole("textbox", { name: "Description" })).toHaveValue("Every time");
  await page.getByRole("button", { name: "Create issue" }).click();
  await expect.element(page.getByRole("link", { name: "Open issue" })).toBeVisible();
  await open.click();
  await expect.element(title).toHaveValue("");
});
