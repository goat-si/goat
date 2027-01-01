import "../app.css";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { HostProvider } from "../host/HostProvider";
import { HostClient } from "../host/client";
import { memoryStorage } from "../host/outbox";
import { FakeHost } from "../host/fakeHost";
import { demoWorld } from "../host/demoWorld";
import type { Transport } from "../host/transport";
import type { ClientFrame, HostFrame } from "../host/wire";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI } from "../ui-state/uiState";
import { useRightPanelStore } from "../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures";
import { createTestForgePort } from "./forgeUi.fixtures";
import { installForgePort } from "./forgePort";

let root: Root | undefined, mount: HTMLDivElement | undefined, client: HostClient | undefined;
afterEach(() => { root?.unmount(); client?.close(); mount?.remove(); root = undefined; client = undefined; mount = undefined; installForgePort(null); useRightPanelStore.getState().close(rightPanelThreadRef("t-billing")); });

it("requires a reason before dismissing a submitted review", async () => {
  await page.viewport(1440, 900);
  const activity = { comments: [{ id: "review-1", kind: "review" as const, author: { login: "alice", name: null, avatarUrl: null }, body: "Approved", createdAt: "2026-12-04T12:00:00Z", url: null, path: null, reviewState: "APPROVED" }], commentCount: 1, commentsTruncated: false, reviewThreads: [], commits: [] };
  const permissions = { capabilities: { diff: true, comment: true, actions: ["dismiss-review"], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: true, listCandidates: true } }, viewerPermissions: { actions: ["dismiss-review"], comment: true, resolve: true, verdicts: [], requestReviewers: true } };
  const dismiss = vi.fn(async (..._args: unknown[]) => {});
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity, supportsPrMethod: () => true, getPrCapabilities: async () => permissions, runPrAction: dismiss });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("button", { name: "Dismiss review", exact: true }).click();
  await expect.element(page.getByRole("button", { name: "Confirm dismissal" })).toBeDisabled();
  await page.getByRole("textbox", { name: "Dismissal reason" }).fill("Review is outdated");
  // Another tab and back: the reason waits.
  await page.getByRole("tab", { name: "Summary" }).click();
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("button", { name: "Dismiss review", exact: true }).click();
  await expect.element(page.getByRole("textbox", { name: "Dismissal reason" })).toHaveValue("Review is outdated");
  await page.getByRole("button", { name: "Confirm dismissal" }).click();
  await expect.poll(() => dismiss.mock.calls.length).toBe(1);
  expect(dismiss.mock.calls[0]?.[0]).toMatchObject({ input: { action: "dismiss-review", reviewId: "review-1", message: "Review is outdated" } });
});

it("exposes permitted comment edits, reactions and review-thread controls on the timeline", async () => {
  await page.viewport(1440, 900);
  const author = { login: "alice", name: "Alice", avatarUrl: null };
  const activity = { comments: [{ id: "issue-1", kind: "issue-comment" as const, author, body: "Issue discussion", createdAt: "2026-12-04T12:00:00Z", url: null, path: null, reviewState: null, canEdit: true }], commentCount: 1, commentsTruncated: false, reviewThreads: [{ id: "review-1", path: "src/a.ts", line: 1, side: "right" as const, isResolved: false, isOutdated: false, canResolve: true, comments: [{ id: "r1", author, body: "Review discussion", createdAt: "2026-12-04T12:01:00Z", url: null, canEdit: true }] }], commits: [] };
  const base = createTestForgePort({ enabled: true });
  const edit = vi.fn(async (..._args: unknown[]) => {}), reply = vi.fn(async () => {}), resolve = vi.fn(async () => {}), react = vi.fn(async () => {});
  const permissions = { capabilities: { diff: true, comment: true, deleteComment: true, reactions: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: true, resolve: true, verdicts: [] }, reviewers: { request: false, listCandidates: false }, edit: { changeRequest: false, comment: true } }, viewerPermissions: { actions: [], comment: true, resolve: true, verdicts: [], requestReviewers: false } };
  installForgePort({ ...base, supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity, supportsPrMethod: () => true, getPrCapabilities: async () => permissions, updatePrComment: edit, replyPrThread: reply, setPrThreadResolution: resolve, setPrReaction: react });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("button", { name: /1 comment/ }).click();
  await expect.element(page.getByText("Issue discussion")).toBeVisible();
  await page.getByRole("button", { name: "Edit comment" }).first().click({ timeout: 3000 });
  await page.getByRole("textbox", { name: "Edit comment" }).fill("Edited discussion");
  await page.getByRole("button", { name: "Save comment" }).click();
  await expect.poll(() => edit.mock.calls.length).toBe(1);
  await page.getByRole("button", { name: "Delete comment", exact: true }).first().click();
  expect(edit).toHaveBeenCalledTimes(1);
  await page.getByRole("button", { name: "Confirm delete comment" }).click();
  await expect.poll(() => edit.mock.calls.length).toBe(2);
  expect(edit.mock.calls[1]?.[0]).toMatchObject({ input: { commentId: "issue-1", kind: "delete-issue-comment", body: "" } });
  await page.getByRole("button", { name: "Delete comment", exact: true }).last().click();
  await page.getByRole("button", { name: "Confirm delete comment" }).click();
  await expect.poll(() => edit.mock.calls.length).toBe(3);
  expect(edit.mock.calls[2]?.[0]).toMatchObject({ input: { commentId: "r1", kind: "delete-review-comment", body: "" } });
  await page.getByRole("button", { name: "Reply to thread" }).click();
  await page.getByLabelText("Reply to review thread").fill("Reply text");
  await page.getByRole("button", { name: "Send reply" }).click();
  await expect.poll(() => reply.mock.calls.length).toBe(1);
  await page.getByRole("button", { name: "Resolve thread" }).click();
  await expect.poll(() => resolve.mock.calls.length).toBe(1);
  await page.getByRole("button", { name: "Add a reaction" }).first().click();
  await page.getByRole("button", { name: "thumbs up" }).click();
  await expect.poll(() => react.mock.calls.length).toBe(1);
});

it("places review conversations in the Code diff and permits replies and resolution", async () => {
  await page.viewport(1440, 900);
  const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [{ id: "review-1", path: "src/a.ts", line: 1, side: "right" as const, isResolved: false, isOutdated: false, canResolve: true, comments: [{ id: "r1", author: { login: "alice", name: null, avatarUrl: null }, body: "Code review thread", createdAt: "2026-12-04T12:01:00Z", url: null }] }], commits: [] };
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: true, resolve: true, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: true, resolve: true, verdicts: [], requestReviewers: false } };
  const reply = vi.fn(async () => {}), resolve = vi.fn(async () => {});
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity, supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n", truncated: false, nextCursor: null }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, replyPrThread: reply, setPrThreadResolution: resolve });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Code" }).click();
  await expect.element(page.getByRole("treeitem", { name: /^a\.ts(?:,|$)/ })).toBeVisible();
  const expand = document.querySelector<HTMLButtonElement>('[aria-label="Expand all files"]');
  expand?.click();
  await expect.element(page.getByText("Code review thread"), { timeout: 3000 }).toBeVisible();
  await page.getByRole("button", { name: "Reply to thread" }).click();
  await page.getByLabelText("Reply to review thread").fill("Code reply");
  await page.getByRole("button", { name: "Send reply" }).click();
  await expect.poll(() => reply.mock.calls.length).toBe(1);
  await page.getByRole("button", { name: "Resolve thread" }).click();
  await expect.poll(() => resolve.mock.calls.length).toBe(1);
});

it("refreshes a posted thread reply across Timeline and Code", async () => {
  await page.viewport(1440, 900);
  const author = { login: "alice", name: null, avatarUrl: null };
  let version = 1;
  const listeners = new Set<() => void>();
  const rootComment = { id: "r1", author, body: "Original thread", createdAt: "2026-12-04T12:01:00Z", url: null };
  let comments = [rootComment];
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: true, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: true, resolve: false, verdicts: [], requestReviewers: false } };
  installForgePort({ ...createTestForgePort({ enabled: true }), getVersion: () => version, subscribe: (cb) => { listeners.add(cb); return () => { listeners.delete(cb); }; }, supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => ({ comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [{ id: "review", path: "src/a.ts", line: 1, side: "right" as const, isResolved: false, isOutdated: false, comments }], commits: [] }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n", truncated: false, nextCursor: null }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, replyPrThread: async () => { comments = [...comments, { ...rootComment, id: "r2", body: "New authoritative reply", createdAt: "2026-12-04T12:02:00Z" }]; version++; for (const cb of listeners) cb(); } });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("button", { name: "Reply to thread" }).click();
  await page.getByLabelText("Reply to review thread").fill("New authoritative reply");
  await page.getByRole("button", { name: "Send reply" }).click();
  await expect.element(page.getByRole("article").getByText("New authoritative reply")).toBeVisible();
  await page.getByRole("tab", { name: "Code" }).click();
  await expect.element(page.getByRole("treeitem", { name: /^a\.ts(?:,|$)/ })).toBeVisible();
  document.querySelector<HTMLButtonElement>('[aria-label="Expand all files"]')?.click();
  await expect.element(page.getByText("New authoritative reply")).toBeVisible();
});

it("keeps an uncertain comment draft and never sends it again automatically", async () => {
  await page.viewport(1440, 900);
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: true, resolve: false, verdicts: [], requestReviewers: false } };
  const comment = vi.fn(async () => { throw Object.assign(new Error("lost"), { code: "unknown_outcome" }); });
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, commentPr: comment });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "Comment on pull request" }).click();
  await page.getByLabelText("Comment on this pull request").fill("Uncertain draft");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect.element(page.getByText(/may have applied.*Check the PR/i)).toBeVisible();
  await expect.element(page.getByLabelText("Comment on this pull request")).toHaveValue("Uncertain draft");
  await expect.element(page.getByRole("button", { name: "Comment", exact: true })).toBeDisabled();
  expect(comment).toHaveBeenCalledTimes(1);
});

it("preserves an uncertain thread reply across Timeline and Code without resending", async () => {
  await page.viewport(1440, 900);
  const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [{ id: "review", path: "src/a.ts", line: 1, side: "right" as const, isResolved: false, isOutdated: false, comments: [{ id: "r1", author: { login: "alice", name: null, avatarUrl: null }, body: "Original thread", createdAt: "2026-12-04T12:01:00Z", url: null }] }], commits: [] };
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: true, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: true, resolve: false, verdicts: [], requestReviewers: false } };
  const reply = vi.fn(async () => { throw Object.assign(new Error("lost"), { code: "unknown_outcome" }); });
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity, supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n", truncated: false, nextCursor: null }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, replyPrThread: reply });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("button", { name: "Reply to thread" }).click();
  await page.getByLabelText("Reply to review thread").fill("Uncertain reply");
  await page.getByRole("button", { name: "Send reply" }).click();
  await expect.element(page.getByText(/may have applied.*Check the PR/i)).toBeVisible();
  await page.getByRole("tab", { name: "Code" }).click();
  await expect.element(page.getByRole("treeitem", { name: /^a\.ts(?:,|$)/ })).toBeVisible();
  document.querySelector<HTMLButtonElement>('[aria-label="Expand all files"]')?.click();
  await page.getByRole("button", { name: "Reply to thread" }).click();
  await expect.element(page.getByLabelText("Reply to review thread")).toHaveValue("Uncertain reply");
  await expect.element(page.getByRole("button", { name: "Send reply" })).toBeDisabled();
  expect(reply).toHaveBeenCalledTimes(1);
});

it("keeps a refused comment draft and gives an explicit retry a new request id", async () => {
  await page.viewport(1440, 900);
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: true, resolve: false, verdicts: [], requestReviewers: false } };
  const comment = vi.fn().mockRejectedValueOnce(Object.assign(new Error("Comment refused"), { code: "failed_precondition", reason: "stale" })).mockResolvedValue(undefined);
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, commentPr: comment });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "Comment on pull request" }).click();
  await page.getByLabelText("Comment on this pull request").fill("Keep draft");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect.element(page.getByText(/Comment refused.*stale/)).toBeVisible();
  await expect.element(page.getByLabelText("Comment on this pull request")).toHaveValue("Keep draft");
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect.poll(() => comment.mock.calls.length).toBe(2);
  expect(comment.mock.calls[0]?.[1]).not.toBe(comment.mock.calls[1]?.[1]);
});

it("hides editing, reply, resolve and reaction controls when item or viewer permissions are missing", async () => {
  await page.viewport(1440, 900);
  const author = { login: "alice", name: null, avatarUrl: null };
  const activity = { comments: [{ id: "issue", kind: "issue-comment" as const, author, body: "Read only comment", createdAt: "2026-12-04T12:00:00Z", url: null, path: null, reviewState: null }], commentCount: 1, commentsTruncated: false, reviewThreads: [{ id: "review", path: "src/a.ts", line: 1, side: "right" as const, isResolved: false, isOutdated: false, comments: [{ id: "root", author, body: "Read only thread", createdAt: "2026-12-04T12:01:00Z", url: null }] }], commits: [] };
  const permissions = { capabilities: { diff: true, comment: true, reactions: false, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: true, resolve: true, verdicts: [] }, reviewers: { request: false, listCandidates: false }, edit: { changeRequest: false, comment: true } }, viewerPermissions: { actions: [], comment: false, resolve: true, verdicts: [], requestReviewers: false } };
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity, supportsPrMethod: () => true, getPrCapabilities: async () => permissions });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("button", { name: /1 comment/ }).click();
  await expect.element(page.getByText("Read only comment")).toBeVisible();
  await expect.element(page.getByText("Read only thread")).toBeVisible();
  for (const label of ["Edit comment", "Reply to thread", "Resolve thread", "Add a reaction", "Comment on pull request"]) expect(document.querySelector(`[aria-label="${label}"]`)).toBeNull();
  expect(document.body.textContent).not.toContain("Reply to thread");
  expect(document.body.textContent).not.toContain("Resolve thread");
});

it("sends a description reaction without a comment subject", async () => {
  await page.viewport(1440, 900);
  const permissions = { capabilities: { diff: true, comment: false, reactions: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false } };
  const react = vi.fn<NonNullable<ReturnType<typeof createTestForgePort>["setPrReaction"]>>(async () => {});
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => ({ comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, setPrReaction: react });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Summary" }).click();
  await page.getByRole("button", { name: "Add a reaction" }).click();
  await page.getByRole("button", { name: "heart" }).click();
  await expect.poll(() => react.mock.calls.length).toBe(1);
  expect(react.mock.calls[0]?.[0]).toMatchObject({ input: { content: "heart", reacted: true } });
  expect(react.mock.calls[0]?.[0].input).not.toHaveProperty("subjectId");
});

it("unresolves a permitted resolved review thread", async () => {
  await page.viewport(1440, 900);
  const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [{ id: "resolved", path: "src/a.ts", line: 1, side: "right" as const, isResolved: true, isOutdated: false, canResolve: true, comments: [{ id: "r1", author: { login: "alice", name: null, avatarUrl: null }, body: "Resolved thread", createdAt: "2026-12-04T12:01:00Z", url: null }] }], commits: [] };
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: true, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: true, verdicts: [], requestReviewers: false } };
  const resolve = vi.fn<NonNullable<ReturnType<typeof createTestForgePort>["setPrThreadResolution"]>>(async () => {});
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity, supportsPrMethod: () => true, getPrCapabilities: async () => permissions, setPrThreadResolution: resolve });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("button", { name: /src\/a\.ts:1.*Resolved/ }).click();
  await page.getByRole("button", { name: "Unresolve thread" }).click();
  await expect.poll(() => resolve.mock.calls.length).toBe(1);
  expect(resolve.mock.calls[0]?.[0]).toMatchObject({ input: { threadId: "resolved", resolved: false } });
});

it("does not offer reactions on GitCafe review summaries", async () => {
  await page.viewport(1440, 900);
  const summary = { ...PR_OPEN, host: "git.cafe", repository: "alice/example", number: 42, url: "https://git.cafe/alice/example/pulls/42" };
  const activity = { comments: [{ id: "review", kind: "review" as const, author: { login: "alice", name: null, avatarUrl: null }, body: "Review summary", createdAt: "2026-12-04T12:00:00Z", url: null, path: null, reviewState: "approved" }], commentCount: 1, commentsTruncated: false, reviewThreads: [], commits: [] };
  const permissions = { capabilities: { diff: true, comment: false, reactions: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false } };
  installForgePort({ ...createTestForgePort({ enabled: true, detail: { ...PR_DETAIL, summary } }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity, supportsPrMethod: () => true, getPrCapabilities: async () => permissions });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: summary.host, repository: summary.repository, number: summary.number, url: summary.url });
  await page.getByRole("tab", { name: "Timeline" }).click();
  await expect.element(page.getByText("Review summary")).toBeVisible();
  expect(document.querySelector('[aria-label="Add a reaction"]')).toBeNull();
});

it("keeps the posted discussion comment visible if the follow-up close fails", async () => {
  await page.viewport(1440, 900);
  const fake = new FakeHost(demoWorld());
  const sent: ClientFrame[] = [];
  let deliver: ((frame: HostFrame) => void) | undefined;
  let posted = false;
  let postedBody = "Posted before close", reacted = false;
  const provider = { kind: "github", label: "GitHub", status: "available" as const, version: null, installHint: "", detail: null, auth: { status: "authenticated" as const, host: "github.com", account: "alice", detail: null } };
  const permissions = { capabilities: { diff: true, comment: true, reactions: true, actions: ["close"], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false }, edit: { changeRequest: false, comment: true } }, viewerPermissions: { actions: ["close"], comment: true, resolve: false, verdicts: [], requestReviewers: false } };
  const transport: Transport = {
    get state() { return fake.state; }, onState: (cb) => fake.onState(cb),
    onFrame: (cb) => { deliver = cb; return fake.onFrame((frame) => cb(frame.type === "host_status" ? { ...frame, forge: true, pullRequestMethods: ["pull_request_capabilities", "pull_request_run_action", "pull_request_comment", "pull_request_update_comment", "pull_request_set_reaction", "pull_request_timeline"] } : frame)); },
    close: () => fake.close(),
    send(frame) {
      sent.push(frame);
      if (frame.type === "subscribe_pull_request") return;
      const reply = (value: unknown) => queueMicrotask(() => deliver?.({ type: "command_result", reqId: (frame as { reqId: string }).reqId, ok: true, value } as unknown as HostFrame));
      if (frame.type === "forge_providers") return reply({ forgeProviders: [provider] });
      if (frame.type === "pull_request_capabilities") return reply({ pullRequestCapabilities: permissions });
      if (frame.type === "pull_request_get") return reply({ pullRequestDetail: PR_DETAIL });
      if (frame.type === "pull_request_timeline") return reply({ pullRequestTimeline: { comments: posted ? [{ id: "posted", kind: "issue-comment", author: { login: "alice", name: null, avatarUrl: null }, body: postedBody, createdAt: "2026-12-04T12:00:00Z", url: null, path: null, reviewState: null, canEdit: true, reactions: reacted ? [{ content: "thumbs-up", count: 1, actors: [], viewerHasReacted: true }] : [] }] : [], commentCount: posted ? 1 : 0, commentsTruncated: false, reviewThreads: [], commits: [] } });
      if (frame.type === "pull_request_comment") { posted = true; return reply({}); }
      if (frame.type === "pull_request_update_comment") { postedBody = frame.input.body; return reply({}); }
      if (frame.type === "pull_request_set_reaction") { reacted = frame.input.reacted; return reply({}); }
      if (frame.type === "pull_request_run_action") { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason: "head_changed", message: "Close failed", retryable: false } })); return; }
      fake.send(frame);
    },
  };
  client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "Comment on pull request" }).click({ timeout: 3000 });
  await page.getByLabelText("Comment on this pull request").fill("Posted before close");
  await page.getByRole("button", { name: "Close with comment" }).click();
  await page.getByRole("button", { name: "Confirm close?" }).click();
  await expect.element(page.getByText(/Close failed/)).toBeVisible();
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("button", { name: /1 comment/ }).click();
  await expect.element(page.getByText("Posted before close")).toBeVisible();
  await page.getByRole("button", { name: "Edit comment" }).click();
  await page.getByRole("textbox", { name: "Edit comment" }).fill("Edited on host");
  await page.getByRole("button", { name: "Save comment" }).click();
  await expect.element(page.getByRole("textbox", { name: "Edit comment" })).not.toBeInTheDocument();
  await expect.element(page.getByText("Edited on host")).toBeVisible();
  await page.getByRole("button", { name: "Add a reaction" }).click();
  await page.getByRole("button", { name: "thumbs up" }).click();
  await expect.element(page.getByRole("button", { name: "thumbs up, 1" })).toBeVisible();
  expect(sent.filter((frame) => frame.type === "pull_request_comment")).toHaveLength(1);
  expect(sent.filter((frame) => frame.type === "pull_request_run_action")).toHaveLength(1);
  expect(sent.find((frame) => frame.type === "pull_request_update_comment")).toMatchObject({ threadId: "t-billing", input: { commentId: "posted", kind: "issue-comment", body: "Edited on host" } });
  expect(sent.find((frame) => frame.type === "pull_request_set_reaction")).toMatchObject({ threadId: "t-billing", input: { subjectId: "posted", content: "thumbs-up", reacted: true } });
});
