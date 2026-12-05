import "../../../../app.css";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { HostProvider } from "../../../../host/HostProvider";
import { HostClient } from "../../../../host/client";
import { memoryStorage } from "../../../../host/outbox";
import { FakeHost } from "../../../../host/fakeHost";
import { demoWorld } from "../../../../host/demoWorld";
import { ThreadMode } from "../../../../threads/ThreadMode";
import { DEFAULT_UI } from "../../../../ui-state/uiState";
import { useRightPanelStore } from "../../../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures";
import { installForgePort } from "./forgePort";

let root: Root | undefined, mount: HTMLDivElement | undefined, client: HostClient | undefined;
const threadRef = rightPanelThreadRef("t-billing");
const other = { ...PR_OPEN, number: PR_OPEN.number + 1, title: "Other pull request", url: "https://github.com/goat-si/goat/pull/7713" };
afterEach(() => { root?.unmount(); client?.close(); mount?.remove(); root = undefined; client = undefined; mount = undefined; installForgePort(null); useRightPanelStore.getState().close(threadRef); });
function setup(comment: ReturnType<typeof vi.fn>) {
  const base = createTestForgePort({ enabled: true });
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: true, resolve: false, verdicts: [], requestReviewers: false } };
  installForgePort({ ...base, getPullRequest: async ({ pullRequest }) => { const summary = pullRequest.number === other.number ? other : PR_OPEN; return { summary, detail: { ...PR_DETAIL, summary } }; }, supportsPrMethod: () => true, getPrCapabilities: async () => permissions, commentPr: comment });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(threadRef, { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
}
const switchOther = () => useRightPanelStore.getState().openPullRequest(threadRef, { projectId: "forge", host: other.host, repository: other.repository, number: other.number, url: other.url });
async function openComposer() { await page.getByRole("button", { name: "Comment on pull request" }).click(); }
async function switchBack() { await page.getByRole("tab", { name: "#7712" }).click(); }

it("keeps unsent composer text across an A to B to A switch", async () => {
  await page.viewport(1440, 900); setup(vi.fn());
  await openComposer(); await page.getByLabelText("Comment on this pull request").fill("A unsent draft");
  switchOther(); await expect.element(page.getByText("Other pull request")).toBeVisible();
  await switchBack(); await openComposer();
  await expect.element(page.getByLabelText("Comment on this pull request")).toHaveValue("A unsent draft");
});

it.each(["success", "unknown"])("settles A's pending %s result after switching to B", async (result) => {
  await page.viewport(1440, 900);
  let settle: ((result: "success" | "unknown") => void) | undefined;
  const comment = vi.fn(() => new Promise<void>((resolve, reject) => { settle = (value) => value === "success" ? resolve() : reject(Object.assign(new Error("lost"), { code: "unknown_outcome" })); }));
  setup(comment); await openComposer(); await page.getByLabelText("Comment on this pull request").fill("A pending draft");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect.poll(() => comment.mock.calls.length).toBe(1);
  switchOther(); await expect.element(page.getByText("Other pull request")).toBeVisible();
  await switchBack(); await openComposer();
  await expect.element(page.getByLabelText("Comment on this pull request")).toHaveValue("A pending draft");
  await expect.element(page.getByRole("button", { name: "Comment", exact: true })).toBeDisabled();
  switchOther(); await expect.element(page.getByText("Other pull request")).toBeVisible();
  settle?.(result as "success" | "unknown");
  await switchBack(); await openComposer();
  if (result === "unknown") {
    await expect.element(page.getByText(/may have applied.*Check the PR/i)).toBeVisible();
    await expect.element(page.getByLabelText("Comment on this pull request")).toHaveValue("A pending draft");
    await expect.element(page.getByRole("button", { name: "Comment", exact: true })).toBeDisabled();
    switchOther(); await expect.element(page.getByText("Other pull request")).toBeVisible(); await switchBack(); await openComposer();
    await expect.element(page.getByText(/may have applied.*Check the PR/i)).toBeVisible();
    await expect.element(page.getByLabelText("Comment on this pull request")).toHaveValue("A pending draft");
  } else await expect.element(page.getByLabelText("Comment on this pull request")).toHaveValue("");
  expect(comment).toHaveBeenCalledTimes(1);
});

it("adds a timeline comment to the active chat composer", async () => {
  await page.viewport(1440, 900);
  const base = createTestForgePort({ enabled: true });
  const activity = { comments: [{ id: "c1", kind: "issue-comment" as const, author: { login: "alice", name: "Alice", avatarUrl: null }, body: "Please inspect this", createdAt: "2026-12-04T12:00:00Z", url: "https://github.com/goat-si/goat/pull/7712#issuecomment-1", path: null, reviewState: null }], commentCount: 1, commentsTruncated: false, reviewThreads: [], commits: [] };
  installForgePort({ ...base, supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(threadRef, { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("button", { name: /1 comment/ }).click();
  await page.getByRole("button", { name: "Add to chat" }).click({ timeout: 3000 });
  await expect.poll(() => document.querySelector('[aria-label="Message"]')?.textContent).toContain("Please inspect this");
});

it("locks edit and reply text while their writes are pending", async () => {
  await page.viewport(1440, 900);
  const base = createTestForgePort({ enabled: true });
  const author = { login: "alice", name: null, avatarUrl: null };
  const activity = { comments: [{ id: "c1", kind: "issue-comment" as const, author, body: "Editable comment", createdAt: "2026-12-04T12:00:00Z", url: null, path: null, reviewState: null, canEdit: true }], commentCount: 1, commentsTruncated: false, reviewThreads: [{ id: "r1", path: "src/a.ts", line: 1, side: "right" as const, isResolved: false, isOutdated: false, canResolve: true, comments: [{ id: "root", author, body: "Thread root", createdAt: "2026-12-04T12:01:00Z", url: null }] }], commits: [] };
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: true, resolve: true, verdicts: [] }, reviewers: { request: false, listCandidates: false }, edit: { changeRequest: false, comment: true } }, viewerPermissions: { actions: [], comment: true, resolve: true, verdicts: [], requestReviewers: false } };
  let rejectEdit: (() => void) | undefined, rejectReply: (() => void) | undefined;
  const edit = vi.fn(() => new Promise<void>((_resolve, reject) => { rejectEdit = () => reject(new Error("Edit refused")); }));
  const reply = vi.fn(() => new Promise<void>((_resolve, reject) => { rejectReply = () => reject(new Error("Reply refused")); }));
  installForgePort({ ...base, getPullRequest: async ({ pullRequest }) => { const summary = pullRequest.number === other.number ? other : PR_OPEN; return { summary, detail: { ...PR_DETAIL, summary } }; }, supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity, supportsPrMethod: () => true, getPrCapabilities: async () => permissions, updatePrComment: edit, replyPrThread: reply });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(threadRef, { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Timeline" }).click(); await page.getByRole("button", { name: /1 comment/ }).click();
  await page.getByRole("button", { name: "Edit comment" }).click();
  await page.getByRole("textbox", { name: "Edit comment" }).fill("Keep edit");
  await page.getByRole("button", { name: "Save comment" }).click();
  await expect.element(page.getByRole("textbox", { name: "Edit comment" })).toBeDisabled();
  rejectEdit?.(); await expect.element(page.getByText("Edit refused")).toBeVisible();
  await expect.element(page.getByRole("textbox", { name: "Edit comment" })).toHaveValue("Keep edit");
  await page.getByRole("button", { name: "Reply to thread" }).click();
  await page.getByLabelText("Reply to review thread").fill("Keep reply");
  await page.getByRole("button", { name: "Send reply" }).click();
  await expect.element(page.getByLabelText("Reply to review thread")).toBeDisabled();
  rejectReply?.(); await expect.element(page.getByText("Reply refused")).toBeVisible();
  await expect.element(page.getByLabelText("Reply to review thread")).toHaveValue("Keep reply");
  switchOther(); await expect.element(page.getByText("Other pull request")).toBeVisible(); await switchBack();
  await page.getByRole("tab", { name: "Timeline" }).click(); await page.getByRole("button", { name: /1 comment/ }).click();
  await page.getByRole("button", { name: "Edit comment" }).click();
  await expect.element(page.getByRole("textbox", { name: "Edit comment" })).toHaveValue("Keep edit");
  await page.getByRole("button", { name: "Reply to thread" }).click();
  await expect.element(page.getByLabelText("Reply to review thread")).toHaveValue("Keep reply");
});
