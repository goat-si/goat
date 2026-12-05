import "../../../../app.css";
import { createRoot, type Root } from "react-dom/client";
import { act } from "react";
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
import { usePullRequestReviewStore } from "../../../components/pullRequest/pullRequestReviewStore";

let root: Root | undefined, mount: HTMLDivElement | undefined, client: HostClient | undefined;
afterEach(() => { root?.unmount(); client?.close(); mount?.remove(); root = undefined; client = undefined; mount = undefined; installForgePort(null); usePullRequestReviewStore.setState({ groups: {} }); useRightPanelStore.getState().close(rightPanelThreadRef("t-billing")); });

it("submits an allowed review with the pinned revision and head", async () => {
  await page.viewport(1440, 900);
  const revision = { baseSha: "base123", headSha: "deadbeef1234" };
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: ["comment", "approve", "request-changes"] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: ["approve"], requestReviewers: false } };
  let finish: (() => void) | undefined;
  const submit = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n", truncated: false, nextCursor: null, revision }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, submitPrReview: submit } as ReturnType<typeof createTestForgePort>);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "Review pull request" }).click({ timeout: 3000 });
  await page.getByLabelText("Review summary").fill("Looks good");
  await page.getByRole("button", { name: "Submit review" }).click();
  await expect.poll(() => submit.mock.calls.length).toBe(1);
  expect(submit.mock.calls[0]?.[0]).toMatchObject({ threadId: "t-billing", input: { expectedHeadSha: PR_DETAIL.headSha, revision, verdict: "approve", body: "Looks good", comments: [] } });
  await page.getByLabelText("Review summary").fill("Edited while submitting");
  finish?.();
  await expect.element(page.getByLabelText("Review summary")).not.toBeVisible();
  await page.getByRole("button", { name: "Review pull request" }).click();
  await expect.element(page.getByLabelText("Review summary")).toHaveValue("Edited while submitting");
});

it("opens an inline review draft from the diff gutter", async () => {
  await page.viewport(1440, 900);
  const revision = { baseSha: "base123", headSha: "deadbeef1234" };
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: true, rangeComment: true, reply: false, resolve: false, verdicts: ["comment"] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: true, resolve: false, verdicts: ["comment"], requestReviewers: false } };
  let finish: (() => void) | undefined;
  const submit = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
  const other = { ...PR_OPEN, number: 7713, title: "Other PR", url: "https://github.com/goat-si/goat/pull/7713" };
  installForgePort({ ...createTestForgePort({ enabled: true }), getPullRequest: async ({ pullRequest }) => { const summary = pullRequest.number === other.number ? other : PR_OPEN; return { summary, detail: { ...PR_DETAIL, summary } }; }, supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n", truncated: false, nextCursor: null, revision }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, submitPrReview: submit } as ReturnType<typeof createTestForgePort>);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Code" }).click();
  await expect.element(page.getByRole("treeitem", { name: "a.ts" })).toBeVisible();
  document.querySelector<HTMLButtonElement>('[aria-label="Expand all files"]')?.click();
  await expect.poll(() => document.querySelector("diffs-container")?.shadowRoot?.querySelectorAll("[data-line]").length ?? 0).toBeGreaterThan(0);
  const shadow = document.querySelector("diffs-container")?.shadowRoot;
  const gutter = shadow?.querySelector<HTMLElement>('[data-column-number="1"][data-line-type="change-addition"]');
  if (!gutter) throw new Error("missing added-line gutter");
  const rect = gutter.getBoundingClientRect();
  const event = { bubbles: true, composed: true, pointerId: 1, pointerType: "mouse", button: 0, clientX: rect.x + rect.width / 2, clientY: rect.y + rect.height / 2 };
  gutter.dispatchEvent(new PointerEvent("pointerdown", event));
  document.dispatchEvent(new PointerEvent("pointerup", event));
  await expect.element(page.getByRole("button", { name: "Add to review" }), { timeout: 2000 }).toBeVisible();
  await page.getByRole("textbox", { name: /Comment on lines/ }).fill("Initial inline review");
  await page.getByRole("tab", { name: "Summary" }).click();
  await page.getByRole("tab", { name: "Code" }).click();
  await expect.element(page.getByRole("textbox", { name: /Comment on lines/ }), { timeout: 3000 }).toHaveValue("Initial inline review");
  await page.getByRole("button", { name: "Add to review" }).click();
  await expect.element(page.getByText("Initial inline review")).toBeVisible();
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: other.host, repository: other.repository, number: other.number, url: other.url });
  await expect.element(page.getByText("Other PR")).toBeVisible();
  await page.getByRole("tab", { name: "Code" }).click();
  await expect.element(page.getByRole("treeitem", { name: "a.ts" })).toBeVisible();
  expect(document.body.textContent).not.toContain("Initial inline review");
  await page.getByRole("tab", { name: "#7712" }).click();
  await expect.element(page.getByText("Initial inline review")).toBeVisible();
  await page.getByRole("button", { name: "Edit pending comment" }).click();
  await page.getByRole("textbox", { name: /Comment on lines/ }).fill("Edited inline review");
  await page.getByRole("button", { name: "Save comment" }).click();
  await expect.element(page.getByText("Edited inline review")).toBeVisible();
  await page.getByRole("button", { name: "Review pull request, 1 comment pending" }).click();
  await page.getByRole("button", { name: "Submit review" }).click();
  await expect.poll(() => submit.mock.calls.length).toBe(1);
  expect(submit.mock.calls[0]?.[0]).toMatchObject({ input: { expectedHeadSha: "deadbeef1234", revision, verdict: "comment", comments: [{ path: "src/a.ts", position: { kind: "added", newLine: 1 }, body: "Edited inline review" }] } });
  await page.getByRole("button", { name: "Close composer" }).click();
  await page.getByRole("button", { name: "Edit pending comment" }).click();
  await page.getByRole("textbox", { name: /Comment on lines/ }).fill("Changed while submitting");
  finish?.();
  await page.getByRole("button", { name: "Save comment" }).click();
  await expect.element(page.getByText("Changed while submitting")).toBeVisible();
});

it.each(["success", "unknown"])("submits a multi-line review range with its start and end positions (%s)", async (outcome) => {
  await page.viewport(1440, 900);
  const revision = { baseSha: "base123", headSha: "deadbeef1234" };
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: true, rangeComment: true, reply: false, resolve: false, verdicts: ["comment"] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: true, resolve: false, verdicts: ["comment"], requestReviewers: false } };
  const submit = vi.fn(async () => { if (outcome === "unknown") throw Object.assign(new Error("lost"), { code: "unknown_outcome" }); });
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "diff --git a/src/old.ts b/src/range.ts\nsimilarity index 50%\nrename from src/old.ts\nrename to src/range.ts\n--- a/src/old.ts\n+++ b/src/range.ts\n@@ -1,2 +1,2 @@\n-old1\n-old2\n+new1\n+new2\n", truncated: false, nextCursor: null, revision }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, submitPrReview: submit } as ReturnType<typeof createTestForgePort>);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Code" }).click();
  await expect.element(page.getByRole("treeitem", { name: "range.ts" })).toBeVisible();
  document.querySelector<HTMLButtonElement>('[aria-label="Expand all files"]')?.click();
  await expect.poll(() => Boolean(document.querySelector("diffs-container")?.shadowRoot?.querySelector('[data-column-number="2"][data-line-type="change-addition"]'))).toBe(true);
  const shadow = document.querySelector("diffs-container")?.shadowRoot;
  const first = shadow?.querySelector<HTMLElement>('[data-column-number="1"][data-line-type="change-addition"]');
  const last = shadow?.querySelector<HTMLElement>('[data-column-number="2"][data-line-type="change-addition"]');
  if (!first || !last) throw new Error("missing review range gutters");
  const begin = first.getBoundingClientRect(), end = last.getBoundingClientRect();
  const pointer = { bubbles: true, composed: true, pointerId: 2, pointerType: "mouse", button: 0 };
  first.dispatchEvent(new PointerEvent("pointerdown", { ...pointer, clientX: begin.x + begin.width / 2, clientY: begin.y + begin.height / 2 }));
  last.dispatchEvent(new PointerEvent("pointermove", { ...pointer, clientX: end.x + end.width / 2, clientY: end.y + end.height / 2 }));
  last.dispatchEvent(new PointerEvent("pointerup", { ...pointer, clientX: end.x + end.width / 2, clientY: end.y + end.height / 2 }));
  await page.getByRole("textbox", { name: /Comment on lines/ }).fill("Range review");
  await page.getByRole("button", { name: "Add to review" }).click();
  await page.getByRole("button", { name: "Review pull request, 1 comment pending" }).click();
  await page.getByRole("button", { name: "Submit review" }).click();
  await expect.poll(() => submit.mock.calls.length).toBe(1);
  expect(submit.mock.calls[0]?.[0]).toMatchObject({ input: { revision, comments: [{ path: "src/range.ts", oldPath: "src/old.ts", startPosition: { kind: "added", newLine: 1 }, position: { kind: "added", newLine: 2 }, body: "Range review" }] } });
  if (outcome === "unknown") {
    await expect.element(page.getByText(/may have applied.*Check the PR/i)).toBeVisible();
    await expect.element(page.getByRole("button", { name: "Submit review" })).toBeDisabled();
    await page.getByRole("button", { name: "Close composer" }).click();
    await expect.element(page.getByText("Range review")).toBeVisible();
    expect(submit).toHaveBeenCalledTimes(1);
  }
});

it("refuses a review after the head moves and retains its inline draft", async () => {
  await page.viewport(1440, 900);
  let version = 1, head = "deadbeef1234";
  const listeners = new Set<() => void>();
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: true, rangeComment: true, reply: false, resolve: false, verdicts: ["comment"] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: true, resolve: false, verdicts: ["comment"], requestReviewers: false } };
  const submit = vi.fn(async () => {});
  installForgePort({ ...createTestForgePort({ enabled: true }), getVersion: () => version, subscribe: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; }, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, headSha: head } }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n", truncated: false, nextCursor: null, revision: { baseSha: "base123", headSha: head } }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, submitPrReview: submit } as ReturnType<typeof createTestForgePort>);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Code" }).click(); await expect.element(page.getByRole("treeitem", { name: "a.ts" })).toBeVisible();
  document.querySelector<HTMLButtonElement>('[aria-label="Expand all files"]')?.click();
  await expect.poll(() => Boolean(document.querySelector("diffs-container")?.shadowRoot?.querySelector('[data-column-number="1"][data-line-type="change-addition"]'))).toBe(true);
  const gutter = document.querySelector("diffs-container")?.shadowRoot?.querySelector<HTMLElement>('[data-column-number="1"][data-line-type="change-addition"]');
  if (!gutter) throw new Error("missing gutter");
  const rect = gutter.getBoundingClientRect(), pointer = { bubbles: true, composed: true, pointerId: 4, pointerType: "mouse", button: 0, clientX: rect.x + rect.width / 2, clientY: rect.y + rect.height / 2 };
  gutter.dispatchEvent(new PointerEvent("pointerdown", pointer)); document.dispatchEvent(new PointerEvent("pointerup", pointer));
  await page.getByRole("textbox", { name: /Comment on lines/ }).fill("Keep stale review draft"); await page.getByRole("button", { name: "Add to review" }).click();
  await page.getByRole("button", { name: "Review pull request, 1 comment pending" }).click();
  await page.getByLabelText("Review summary").fill("Keep old review summary");
  await page.getByRole("button", { name: "Close composer" }).click();
  head = "new-head"; version++; for (const listener of listeners) listener();
  await page.getByRole("button", { name: "Comment on pull request" }).click(); await page.getByRole("button", { name: "Review", exact: true }).click();
  await expect.element(page.getByText(/current diff cannot verify these line comments/i)).toBeVisible();
  await expect.element(page.getByText(/Keep stale review draft/)).toBeVisible();
  await expect.element(page.getByText("Keep old review summary")).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Submit review" })).toBeDisabled();
  expect(submit).not.toHaveBeenCalled();
});

it.each(["unknown_outcome", "failed_precondition"])("keeps a review summary after %s", async (failure) => {
  await page.viewport(1440, 900);
  const revision = { baseSha: "base123", headSha: "deadbeef1234" };
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: ["approve"] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: ["approve"], requestReviewers: false } };
  const submit = vi.fn().mockRejectedValueOnce(Object.assign(new Error("Review refused"), { code: failure, reason: failure })).mockResolvedValue(undefined);
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "", truncated: false, nextCursor: null, revision }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, submitPrReview: submit } as ReturnType<typeof createTestForgePort>);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "Review pull request" }).click();
  await page.getByLabelText("Review summary").fill("Keep uncertain review");
  await page.getByRole("button", { name: "Submit review" }).click();
  await expect.element(page.getByText(failure === "unknown_outcome" ? /may have applied.*Check the PR/i : /Review refused.*failed_precondition/i)).toBeVisible();
  await expect.element(page.getByLabelText("Review summary")).toHaveValue("Keep uncertain review");
  if (failure === "unknown_outcome") {
    await expect.element(page.getByRole("button", { name: "Submit review" })).toBeDisabled();
    expect(submit).toHaveBeenCalledTimes(1);
  } else {
    await page.getByRole("button", { name: "Submit review" }).click();
    await expect.poll(() => submit.mock.calls.length).toBe(2);
    expect(submit.mock.calls[0]?.[1]).not.toBe(submit.mock.calls[1]?.[1]);
  }
});

it("disables review submission when the diff revision is missing", async () => {
  await page.viewport(1440, 900);
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: ["approve"] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: ["approve"], requestReviewers: false } };
  const submit = vi.fn(async () => {});
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "", truncated: false, nextCursor: null }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, submitPrReview: submit } as ReturnType<typeof createTestForgePort>);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "Review pull request" }).click();
  await expect.element(page.getByText(/host did not provide a diff revision/i)).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Submit review" })).toBeDisabled();
  expect(submit).not.toHaveBeenCalled();
});

it("reports revision-pinned reviews unavailable for a non-GitHub provider", async () => {
  await page.viewport(1440, 900);
  const summary = { ...PR_OPEN, host: "git.cafe", repository: "alice/example", number: 42, url: "https://git.cafe/alice/example/pulls/42" };
  const revision = { baseSha: "base123", headSha: "deadbeef1234" };
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: ["approve"] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: ["approve"], requestReviewers: false } };
  const submit = vi.fn(async () => {});
  installForgePort({ ...createTestForgePort({ enabled: true, detail: { ...PR_DETAIL, summary } }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "", truncated: false, nextCursor: null, revision }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, submitPrReview: submit } as ReturnType<typeof createTestForgePort>);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: summary.host, repository: summary.repository, number: summary.number, url: summary.url });
  await page.getByRole("button", { name: "Review pull request" }).click();
  await expect.element(page.getByText("Revision-pinned reviews are unavailable for this provider.")).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Submit review" })).toBeDisabled();
  expect(submit).not.toHaveBeenCalled();
});

it.each(["comment", "request-changes"])("submits the permitted %s verdict", async (verdict) => {
  await page.viewport(1440, 900);
  const revision = { baseSha: "base123", headSha: "deadbeef1234" };
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: ["comment", "approve", "request-changes"] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: ["comment", "request-changes"], requestReviewers: false } };
  const submit = vi.fn(async () => {});
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "", truncated: false, nextCursor: null, revision }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, submitPrReview: submit } as ReturnType<typeof createTestForgePort>);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "Review pull request" }).click();
  if (verdict === "request-changes") { await page.getByLabelText("Review verdict").click(); await page.getByRole("option", { name: "Request changes" }).click(); }
  await page.getByLabelText("Review summary").fill("Review details");
  await page.getByRole("button", { name: "Submit review" }).click();
  await expect.poll(() => submit.mock.calls.length).toBe(1);
  expect(submit.mock.calls[0]?.[0]).toMatchObject({ input: { verdict, revision, expectedHeadSha: PR_DETAIL.headSha } });
});

it.each(["inline capability", "viewer comment permission", "range capability", "submit method"])("does not start a range when %s is absent", async (missing) => {
  await page.viewport(1440, 900);
  const revision = { baseSha: "base123", headSha: "deadbeef1234" };
  const permissions = { capabilities: { diff: true, comment: true, actions: [], mergeMethods: [], search: false, review: { inlineComment: missing !== "inline capability", rangeComment: missing !== "range capability", reply: false, resolve: false, verdicts: ["comment"] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: missing !== "viewer comment permission", resolve: false, verdicts: ["comment"], requestReviewers: false } };
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "diff --git a/src/range.ts b/src/range.ts\n--- a/src/range.ts\n+++ b/src/range.ts\n@@ -1,2 +1,2 @@\n-old1\n-old2\n+new1\n+new2\n", truncated: false, nextCursor: null, revision }), supportsPrMethod: (method) => missing !== "submit method" || method !== "pull_request_submit_review", getPrCapabilities: async () => permissions, submitPrReview: vi.fn(async () => {}) } as ReturnType<typeof createTestForgePort>);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("tab", { name: "Code" }).click(); await expect.element(page.getByRole("treeitem", { name: "range.ts" })).toBeVisible();
  document.querySelector<HTMLButtonElement>('[aria-label="Expand all files"]')?.click();
  await expect.poll(() => Boolean(document.querySelector("diffs-container")?.shadowRoot?.querySelector('[data-column-number="2"][data-line-type="change-addition"]'))).toBe(true);
  const shadow = document.querySelector("diffs-container")?.shadowRoot;
  const first = shadow?.querySelector<HTMLElement>('[data-column-number="1"][data-line-type="change-addition"]'), last = shadow?.querySelector<HTMLElement>('[data-column-number="2"][data-line-type="change-addition"]');
  if (!first || !last) throw new Error("missing range gutters");
  const begin = first.getBoundingClientRect(), end = last.getBoundingClientRect(), pointer = { bubbles: true, composed: true, pointerId: 8, pointerType: "mouse", button: 0 };
  await act(async () => {
    first.dispatchEvent(new PointerEvent("pointerdown", { ...pointer, clientX: begin.x + begin.width / 2, clientY: begin.y + begin.height / 2 }));
    last.dispatchEvent(new PointerEvent("pointermove", { ...pointer, clientX: end.x + end.width / 2, clientY: end.y + end.height / 2 }));
    last.dispatchEvent(new PointerEvent("pointerup", { ...pointer, clientX: end.x + end.width / 2, clientY: end.y + end.height / 2 }));
  });
  expect(document.querySelector('[data-diff-comment-annotation]')).toBeNull();
  if (missing === "range capability") {
    first.dispatchEvent(new PointerEvent("pointermove", { ...pointer, clientX: begin.x + begin.width / 2, clientY: begin.y + begin.height / 2 }));
    await expect.poll(() => Boolean(shadow?.querySelector("[data-utility-button]"))).toBe(true);
    const utility = shadow?.querySelector<HTMLElement>("[data-utility-button]");
    if (!utility) throw new Error("missing single-line review utility");
    const click = { ...pointer, clientX: begin.x + begin.width / 2, clientY: begin.y + begin.height / 2 };
    utility.dispatchEvent(new PointerEvent("pointerdown", click)); document.dispatchEvent(new PointerEvent("pointerup", click));
    await expect.element(page.getByRole("button", { name: "Add to review" })).toBeVisible();
  }
});
