import "../../../../app.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { NewIssueButton, IssuePreviewActions, type IssueInput, type IssueResult, type IssueTarget } from "./IssueWriteControls.tsx";
import { V1Boundary } from "../../V1Boundary.tsx";

let root: ReturnType<typeof createRoot> | undefined;
let container: HTMLDivElement | undefined;
afterEach(() => { root?.unmount(); container?.remove(); });

it("creates an issue from the selected repository with bounded candidates", async () => {
  const execute = vi.fn(async (_target: IssueTarget, input: IssueInput): Promise<IssueResult> => input.kind === "capabilities" ? { kind: "capabilities", accountId: "viewer-1", create: true, comment: true, update: true, close: true, reopen: true, metadata: true } : input.kind === "candidates" ? { kind: "candidates", labels: ["bug"], assignees: ["alice"], truncated: false } : { kind: "created", number: 8, url: "https://github.com/acme/web/issues/8" });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<V1Boundary><NewIssueButton repositories={[{ title: "Web", cwd: "/repo", host: "github.com", repository: "acme/web" }]} execute={execute} /></V1Boundary>);
  await page.getByRole("button", { name: "New issue" }).click();
  await page.getByRole("textbox", { name: "Issue title" }).fill("Bug");
  await page.getByRole("textbox", { name: "Description" }).fill("Details");
  await page.getByRole("checkbox", { name: "bug" }).click();
  await page.getByRole("checkbox", { name: "alice" }).click();
  await page.getByRole("button", { name: "Create issue" }).click();
  await expect.poll(() => execute.mock.calls.some(([, input]) => input.kind === "create")).toBe(true);
  expect(execute.mock.calls.find(([, input]) => input.kind === "create")?.[1]).toEqual({ kind: "create", title: "Bug", body: "Details", labels: ["bug"], assignees: ["alice"] });
  expect(execute.mock.calls.find(([, input]) => input.kind === "create")?.[0].expectedAccountId).toBe("viewer-1");
  await expect.element(page.getByRole("link", { name: "Open issue" })).toHaveAttribute("href", "https://github.com/acme/web/issues/8");
});

it("does not resubmit an issue after an uncertain create outcome", async () => {
  const execute = vi.fn(async (_target: IssueTarget, input: IssueInput): Promise<IssueResult> => {
    if (input.kind === "capabilities") return { kind: "capabilities", accountId: "viewer-1", create: true, comment: false, update: false, close: false, reopen: false, metadata: false };
    throw Object.assign(new Error("lost"), { code: "unknown_outcome" });
  });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<V1Boundary><NewIssueButton repositories={[{ title: "Web", cwd: "/repo", host: "github.com", repository: "acme/web" }]} execute={execute} /></V1Boundary>);
  await page.getByRole("button", { name: "New issue" }).click();
  await page.getByRole("textbox", { name: "Issue title" }).fill("Bug");
  await page.getByRole("button", { name: "Create issue" }).click();
  await expect.element(page.getByRole("alert")).toHaveTextContent("The issue may have changed. Check GitHub before trying again.");
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeDisabled();
  expect(execute.mock.calls.filter(([, input]) => input.kind === "create")).toHaveLength(1);
});

it("keeps creation disabled when fresh permissions refuse it", async () => {
  const execute = vi.fn(async (_target: IssueTarget, _input: IssueInput): Promise<IssueResult> => ({ kind: "capabilities", accountId: "viewer-1", create: false, comment: false, update: false, close: false, reopen: false, metadata: false }));
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<V1Boundary><NewIssueButton repositories={[{ title: "Web", cwd: "/repo", host: "github.com", repository: "acme/web" }]} execute={execute} /></V1Boundary>);
  await page.getByRole("button", { name: "New issue" }).click();
  await page.getByRole("textbox", { name: "Issue title" }).fill("Bug");
  await expect.element(page.getByRole("button", { name: "Create issue" })).toBeDisabled();
  expect(execute.mock.calls.filter(([, input]) => input.kind === "create")).toHaveLength(0);
});

it("edits an issue and sends only changed metadata", async () => {
  const execute = vi.fn(async (_target: IssueTarget, input: IssueInput): Promise<IssueResult> => input.kind === "capabilities" ? { kind: "capabilities", accountId: "viewer-1", create: true, comment: true, update: true, close: true, reopen: true, metadata: true } : input.kind === "candidates" ? { kind: "candidates", labels: ["bug", "docs"], assignees: ["alice"], truncated: false } : { kind: "applied" });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<V1Boundary><IssuePreviewActions target={{ cwd: "/repo", host: "github.com", repository: "acme/web", number: 7 }} state="open" issue={{ title: "Old", body: "Details", labels: ["bug"], assignees: [] }} execute={execute} onChanged={() => {}} /></V1Boundary>);
  await page.getByRole("button", { name: "Edit issue" }).click();
  await page.getByRole("textbox", { name: "Issue title" }).fill("New");
  await page.getByRole("checkbox", { name: "docs" }).click();
  await page.getByRole("button", { name: "Save changes" }).click();
  await expect.poll(() => execute.mock.calls.some(([, input]) => input.kind === "update")).toBe(true);
  expect(execute.mock.calls.find(([, input]) => input.kind === "update")?.[1]).toEqual({ kind: "update", title: "New", body: "Details", labels: ["bug", "docs"] });
});

it("allows a title edit when optional candidate loading fails", async () => {
  const execute = vi.fn(async (_target: IssueTarget, input: IssueInput): Promise<IssueResult> => {
    if (input.kind === "capabilities") return { kind: "capabilities", accountId: "viewer-1", create: true, comment: true, update: true, close: true, reopen: true, metadata: true };
    if (input.kind === "candidates") throw new Error("offline");
    return { kind: "applied" };
  });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<V1Boundary><IssuePreviewActions target={{ cwd: "/repo", host: "github.com", repository: "acme/web", number: 7 }} state="open" issue={{ title: "Old", body: "Details", labels: ["bug"], assignees: [] }} execute={execute} onChanged={() => {}} /></V1Boundary>);
  await page.getByRole("button", { name: "Edit issue" }).click();
  await expect.element(page.getByRole("alert")).toHaveTextContent("Could not load issue permissions or options.");
  await page.getByRole("textbox", { name: "Issue title" }).fill("New");
  await page.getByRole("button", { name: "Save changes" }).click();
  await expect.poll(() => execute.mock.calls.some(([, input]) => input.kind === "update")).toBe(true);
  expect(execute.mock.calls.find(([, input]) => input.kind === "update")?.[1]).toEqual({ kind: "update", title: "New", body: "Details" });
});

it("confirms a close with its reason and sends one comment", async () => {
  const execute = vi.fn(async (_target: IssueTarget, input: IssueInput): Promise<IssueResult> => input.kind === "capabilities" ? { kind: "capabilities", accountId: "viewer-1", create: true, comment: true, update: true, close: true, reopen: true, metadata: true } : { kind: "applied" });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<V1Boundary><IssuePreviewActions target={{ cwd: "/repo", host: "github.com", repository: "acme/web", number: 7 }} state="open" execute={execute} onChanged={() => {}} /></V1Boundary>);
  await page.getByRole("textbox", { name: "Issue comment" }).fill("hello");
  await page.getByRole("button", { name: "Post comment" }).click();
  await expect.poll(() => execute.mock.calls.some(([, input]) => input.kind === "comment")).toBe(true);
  await page.getByRole("button", { name: "Close issue" }).click();
  expect(execute.mock.calls.some(([, input]) => input.kind === "state")).toBe(false);
  (page.getByRole("button", { name: "Confirm close" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => execute.mock.calls.some(([, input]) => input.kind === "state")).toBe(true);
});
