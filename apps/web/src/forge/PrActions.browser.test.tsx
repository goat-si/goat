import "../app.css";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { HostProvider } from "../host/HostProvider";
import { HostClient } from "../host/client";
import { memoryStorage } from "../host/outbox";
import { FakeHost } from "../host/fakeHost";
import { demoWorld, withWorktreeRestore } from "../host/demoWorld";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI } from "../ui-state/uiState";
import { useRightPanelStore } from "../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { installForgePort } from "./forgePort";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface";
import type { PullRequestPermissionsResult } from "@goat2/contracts-rs";

const permissions = { capabilities: { diff: true, comment: true, actions: ["merge", "ready", "draft", "close", "reopen", "update-branch", "delete-branch", "revert"], mergeMethods: ["merge", "squash"], updateMethods: ["merge", "rebase"], deleteBranch: true, search: false, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false }, edit: { changeRequest: true, comment: false } }, viewerPermissions: { actions: ["merge", "ready", "draft", "close", "reopen", "update-branch", "delete-branch", "revert"], updateMethods: ["merge", "rebase"], comment: true, resolve: false, verdicts: [], requestReviewers: false, editChangeRequest: true } };
let root: Root | undefined, mount: HTMLDivElement | undefined, client: HostClient | undefined;
beforeEach(async () => { await page.viewport(1440, 900); });
afterEach(() => { root?.unmount(); client?.close(); mount?.remove(); root = undefined; client = undefined; mount = undefined; installForgePort(null); useRightPanelStore.getState().close(rightPanelThreadRef("t-billing")); });
function show(options: { detail?: typeof PR_DETAIL; caps?: PullRequestPermissionsResult; methods?: string[]; action?: ReturnType<typeof vi.fn>; update?: ReturnType<typeof vi.fn>; bases?: ReturnType<typeof vi.fn>; workflow?: ReturnType<typeof vi.fn> } = {}) {
  const detail = options.detail ?? { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "passing" as const }, checks: [{ name: "build", status: "success" as const, description: "ok", url: null }] };
  const base = createTestForgePort({ enabled: true, detail });
  const methods = options.methods ?? ["pull_request_capabilities", "pull_request_run_action", "pull_request_update", "pull_request_base_candidates"];
  const action = options.action ?? vi.fn(async () => ({}));
  const update = options.update ?? vi.fn(async () => ({}));
  const bases = options.bases ?? vi.fn(async () => ["main", "release"]);
  installForgePort({ ...base, ...(options.workflow ? { supportsPullRequestWorkflowRuns: () => true, getPullRequestWorkflowRuns: options.workflow } : {}), getPrBaseCandidates: bases, supportsPrMethod: (name: string) => methods.includes(name), getPrCapabilities: async () => options.caps ?? permissions, runPrAction: action, updatePr: update } as typeof base);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  return { action, update, bases };
}
it("clears detail immediately when a mounted PR surface changes workspace", async () => {
  const oldDetail = { ...PR_DETAIL, summary: { ...PR_OPEN, title: "Previous workspace PR", state: "closed" as const, headBranch: "old-branch" } };
  const base = createTestForgePort({ enabled: true, detail: oldDetail });
  let finish: ((value: { summary: typeof PR_OPEN; detail: typeof PR_DETAIL }) => void) | undefined;
  installForgePort({ ...base, supportsPrMethod: () => true, getPrCapabilities: async () => permissions,
    getPullRequest: async ({ cwd }) => cwd === "/new-workspace" ? new Promise((resolve) => { finish = resolve; }) : { summary: oldDetail.summary, detail: oldDetail },
  });
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  const render = (cwd: string) => root?.render(<HostProvider value={{ client: client as HostClient, now: () => new Date(), desktop: false, build: null }}><V1PullRequestDetailSurface threadId="t-billing" cwd={cwd} reference={PR_OPEN} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></HostProvider>);
  render("/old-workspace");
  await expect.element(page.getByText("Previous workspace PR")).toBeVisible();
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Delete branch" }).click();
  await expect.element(page.getByRole("alertdialog")).toBeVisible();
  render("/new-workspace");
  await expect.poll(() => Boolean(finish)).toBe(true);
  expect(document.body.textContent).not.toContain("Previous workspace PR");
  expect(document.body.textContent).not.toContain("old-branch");
  expect(document.querySelector('[role="alertdialog"]')).toBeNull();
  expect(document.querySelector('[aria-label="More pull request actions"]')).toBeNull();
  finish?.({ summary: PR_OPEN, detail: PR_DETAIL });
  await expect.element(page.getByText(PR_OPEN.title)).toBeVisible();
});
it("does not retain a previous workspace's branch or actions while the new detail loads", async () => {
  const world = withWorktreeRestore(demoWorld());
  const thread = world.threads["t-billing"];
  if (!thread) throw new Error("missing thread");
  const oldDetail = { ...PR_DETAIL, summary: { ...PR_OPEN, state: "closed" as const, headBranch: "old-branch" } };
  const base = createTestForgePort({ enabled: true, detail: oldDetail });
  let finish: ((value: { summary: typeof PR_OPEN; detail: typeof PR_DETAIL }) => void) | undefined;
  installForgePort({ ...base, supportsPrMethod: () => true, getPrCapabilities: async () => permissions,
    getPullRequest: async ({ cwd }) => cwd === "/new-workspace" ? new Promise((resolve) => { finish = resolve; }) : { summary: oldDetail.summary, detail: oldDetail },
  });
  const fake = new FakeHost(world);
  let deliver: ((frame: import("../host/wire.ts").HostFrame) => void) | undefined;
  let cardSub: string | undefined;
  const transport: import("../host/transport.ts").Transport = {
    get state() { return fake.state; }, onState: (cb) => fake.onState(cb),
    onFrame: (cb) => { deliver = cb; return fake.onFrame(cb); }, close: () => fake.close(),
    send(frame) { if (frame.type === "subscribe_cards") cardSub = frame.subId; fake.send(frame); },
  };
  client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await expect.element(page.getByRole("menuitem", { name: "Delete branch" })).toBeVisible();
  await page.getByRole("menuitem", { name: "Delete branch" }).click();
  await expect.element(page.getByRole("alertdialog")).toBeVisible();
  expect(document.querySelector('[role="alertdialog"]')?.textContent).toContain("old-branch");
  if (!cardSub) throw new Error("missing card subscription");
  deliver?.({ type: "card_changed", subId: cardSub, card: { ...thread.card, cardSeq: thread.card.cardSeq + 1, effectiveCwd: "/new-workspace", workspace: { ...thread.card.workspace, worktreePath: "/new-workspace" } as NonNullable<typeof thread.card.workspace> } });
  await expect.poll(() => Boolean(finish)).toBe(true);
  expect(document.body.textContent).not.toContain("old-branch");
  expect(document.querySelector('[role="alertdialog"]')).toBeNull();
  expect(document.querySelector('[aria-label="More pull request actions"]')).toBeNull();
  finish?.({ summary: PR_OPEN, detail: PR_DETAIL });
  await expect.element(page.getByText(PR_OPEN.title)).toBeVisible();
});
it("merges with the selected supported method and expected head", async () => {
  const { action } = show();
  await expect.element(page.getByRole("button", { name: "Merge pull request" }), { timeout: 2500 }).toBeVisible();
  await page.getByLabelText("Merge method").selectOptions("squash");
  await page.getByRole("button", { name: "Merge pull request" }).click();
  await page.getByRole("button", { name: "Confirm merge?" }).click();
  expect(action).toHaveBeenCalledWith(expect.objectContaining({ input: expect.objectContaining({ action: "merge", mergeMethod: "squash", headSha: "deadbeef1234" }) }), expect.any(String));
});
it("does not enable merge when a required context has not reported", async () => {
  const detail = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "passing" as const, mergeability: "mergeable" as const }, checks: [{ name: "build", status: "success" as const, description: null, url: null }], requiredPolicy: { state: "complete" as const, contexts: [{ name: "build", appId: null }, { name: "deploy", appId: null }], checkApps: [] } };
  const { action } = show({ detail });
  await expect.element(page.getByText("Expected — waiting for status")).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Merge pull request" })).toBeDisabled();
  expect(action).not.toHaveBeenCalled();
});
it.each(["unknown", "incomplete"] as const)("does not enable merge when required-check policy is %s", async (state) => {
  const detail = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "passing" as const, mergeability: "mergeable" as const }, checks: [{ name: "build", status: "success" as const, description: null, url: null }], requiredPolicy: { state, contexts: [], checkApps: [] } };
  show({ detail });
  await expect.element(page.getByText("Required checks unknown")).toBeVisible();
  await expect.element(page.getByRole("heading", { name: "Checks status unknown" })).toBeVisible();
  expect(document.querySelector("[data-pr-detail-checks-section] h4")?.textContent).not.toBe("All checks have passed");
  await expect.element(page.getByRole("button", { name: "Merge pull request" })).toBeDisabled();
});
it("lets an eligible author update maintainer edits", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, edit: { ...permissions.capabilities.edit, maintainerEdits: true } }, viewerPermissions: { ...permissions.viewerPermissions, maintainerEdits: true } };
  const { update } = show({ caps, detail: { ...PR_DETAIL, maintainerCanModify: false, canEditMaintainerEdits: true } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitemcheckbox", { name: /Allow edits by maintainers/ }).click();
  await expect.poll(() => update.mock.calls.length).toBe(1);
  expect(update.mock.calls[0]?.[0]).toMatchObject({ input: { maintainerCanModify: true } });
});
it("confirms a base change before updating the pull request", async () => {
  const caps = { ...permissions, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "approve-workflows"] } };
  const { update, bases } = show({ caps });
  expect(bases).not.toHaveBeenCalled();
  await page.getByRole("button", { name: "Change base branch" }).click();
  await expect.poll(() => bases.mock.calls.length).toBe(1);
  await page.getByLabelText("Search branches").fill("release");
  await page.getByRole("button", { name: "release", exact: true }).click();
  await expect.element(page.getByText(/diff and checks will change/i)).toBeVisible();
  expect(update).not.toHaveBeenCalled();
  await page.getByRole("button", { name: "Confirm base change" }).click();
  await expect.poll(() => update.mock.calls.length).toBe(1);
  expect(update.mock.calls[0]?.[0]).toMatchObject({ input: { baseRefName: "release" } });
});
it("does not offer a base change without writer access", async () => {
  show();
  await expect.element(page.getByText(PR_OPEN.title)).toBeVisible();
  expect(document.body.textContent).not.toContain("Change base branch");
});
it("reports unavailable base branches instead of an empty picker", async () => {
  const caps = { ...permissions, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "approve-workflows"] } };
  show({ caps, bases: vi.fn(async () => { throw new Error("unavailable"); }) });
  await page.getByRole("button", { name: "Change base branch" }).click();
  await expect.element(page.getByText(/Could not load branches/)).toBeVisible();
});
it("reports an unknown base change without resending", async () => {
  const caps = { ...permissions, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "approve-workflows"] } };
  const update = vi.fn(async () => { throw Object.assign(new Error("lost"), { code: "unknown_outcome" }); });
  show({ update, caps });
  await page.getByRole("button", { name: "Change base branch" }).click();
  await page.getByRole("button", { name: "release", exact: true }).click();
  await page.getByRole("button", { name: "Confirm base change" }).click();
  await expect.element(page.getByText(/may have applied/i).first()).toBeVisible();
  expect(update).toHaveBeenCalledTimes(1);
});
it("hides maintainer edits when the author is ineligible", async () => {
  show({ detail: { ...PR_DETAIL, maintainerCanModify: true, canEditMaintainerEdits: false } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  expect(document.body.textContent).not.toContain("Allow edits by maintainers");
});
it("does not resend a maintainer edit with unknown outcome", async () => {
  const update = vi.fn(async () => { throw Object.assign(new Error("lost"), { code: "unknown_outcome" }); });
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, edit: { ...permissions.capabilities.edit, maintainerEdits: true } }, viewerPermissions: { ...permissions.viewerPermissions, maintainerEdits: true } };
  show({ update, caps, detail: { ...PR_DETAIL, maintainerCanModify: false, canEditMaintainerEdits: true } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitemcheckbox", { name: /Allow edits by maintainers/ }).click();
  await expect.element(page.getByText(/may have applied/i)).toBeVisible();
  expect(update).toHaveBeenCalledTimes(1);
});
it("only offers actions supported by method, capability and permission", async () => {
  show({ caps: { ...permissions, viewerPermissions: { ...permissions.viewerPermissions, actions: ["close"] } } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await expect.element(page.getByRole("menuitem", { name: "Close pull request" }), { timeout: 2500 }).toBeVisible();
  expect(document.body.textContent).not.toContain("Update branch");
  expect(document.querySelector('[aria-label="Merge pull request"]')).toBeNull();
});
it("shows unavailable when the method is not advertised", async () => {
  show({ methods: ["pull_request_capabilities"] });
  await expect.element(page.getByText("Pull request actions unavailable on this host."), { timeout: 2500 }).toBeVisible();
  expect(document.querySelector('[aria-label="Merge pull request"]')).toBeNull();
});
it("disables the refused owner action and shows its machine without retrying", async () => {
  const action = vi.fn(async () => { throw Object.assign(new Error("Pull request actions unavailable on Peer."), { reason: "owner_unavailable" }); });
  show({ action });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Close pull request" }).click();
  await page.getByRole("menuitem", { name: "Confirm close?" }).click();
  await expect.element(page.getByText("Pull request actions unavailable on Peer.")).toBeVisible();
  expect(document.querySelector('[aria-label="Merge pull request"]')).toBeNull();
  expect(action).toHaveBeenCalledTimes(1);
});
it("preserves title draft and error for failed precondition", async () => {
  const update = vi.fn(async () => { throw Object.assign(new Error("Head changed"), { code: "failed_precondition", reason: "stale" }); });
  show({ update });
  await page.getByRole("button", { name: "Edit title" }).click({ timeout: 2500 });
  await page.getByLabelText("Pull request title").fill("New title");
  await page.getByRole("button", { name: "Save title" }).click();
  await expect.element(page.getByText(/Head changed/), { timeout: 2500 }).toBeVisible();
  await expect.element(page.getByLabelText("Pull request title")).toHaveValue("New title");
});
it("refreshes capabilities after an account verification refusal without resending", async () => {
  const fake = new FakeHost(demoWorld());
  const sent: import("../host/wire.ts").ClientFrame[] = [];
  let deliver: ((frame: import("../host/wire.ts").HostFrame) => void) | undefined;
  const provider = { kind: "github", label: "GitHub", status: "available" as const, version: null, installHint: "", detail: null, auth: { status: "authenticated" as const, host: "github.com", account: "alice", detail: null } };
  const transport: import("../host/transport.ts").Transport = {
    get state() { return fake.state; }, onState: (cb) => fake.onState(cb), close: () => fake.close(),
    onFrame: (cb) => { deliver = cb; return fake.onFrame((frame) => cb(frame.type === "host_status" ? { ...frame, forge: true, pullRequestMethods: ["pull_request_capabilities", "pull_request_update"] } : frame)); },
    send(frame) {
      sent.push(frame);
      if (frame.type === "subscribe_pull_request") return;
      if (frame.type === "forge_providers") { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { forgeProviders: [provider] } })); return; }
      if (frame.type === "pull_request_get") { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDetail: PR_DETAIL } })); return; }
      if (frame.type === "pull_request_capabilities") { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestCapabilities: { ...permissions, accountId: "stable-account" } } })); return; }
      if (frame.type === "pull_request_update") { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason: "failed_precondition", message: "The signed-in account could not be verified.", retryable: false } })); return; }
      fake.send(frame);
    },
  };
  client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "Edit title" }).click();
  await page.getByLabelText("Pull request title").fill("Keep this title");
  await page.getByRole("button", { name: "Save title" }).click();
  await expect.element(page.getByText(/forge account changed.*refresh/i)).toBeVisible();
  await expect.element(page.getByLabelText("Pull request title")).toHaveValue("Keep this title");
  await expect.poll(() => sent.filter((frame) => frame.type === "pull_request_capabilities").length).toBeGreaterThan(1);
  expect(sent.filter((frame) => frame.type === "pull_request_update")).toHaveLength(1);
  expect(sent.find((frame) => frame.type === "pull_request_update")).toMatchObject({ input: { expectedAccountId: "stable-account", title: "Keep this title" } });
});
it("preserves description and warns on unknown outcome without retry", async () => {
  const update = vi.fn(async () => { throw Object.assign(new Error("disconnected"), { code: "unknown_outcome" }); });
  show({ update });
  await page.getByRole("button", { name: "Edit description" }).click({ timeout: 2500 });
  await page.getByLabelText("Pull request description").fill("New description");
  await page.getByRole("button", { name: "Save description" }).click();
  await expect.element(page.getByText(/may have applied.*check the PR/i), { timeout: 2500 }).toBeVisible();
  await expect.element(page.getByLabelText("Pull request description")).toHaveValue("New description");
  expect(update).toHaveBeenCalledTimes(1);
});
it("only submits one merge while the first attempt is pending", async () => {
  let finish: (() => void) | undefined;
  const action = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
  show({ action });
  await page.getByRole("button", { name: "Merge pull request" }).click();
  const confirm = document.querySelector<HTMLButtonElement>('[aria-label="Confirm merge?"]');
  expect(confirm).not.toBeNull();
  confirm?.click(); confirm?.click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  finish?.();
});
it("uses distinct attempt ids when the person retries after a refusal", async () => {
  const update = vi.fn().mockRejectedValueOnce(Object.assign(new Error("Head changed"), { code: "failed_precondition", reason: "stale" })).mockResolvedValue(undefined);
  show({ update });
  await page.getByRole("button", { name: "Edit title" }).click();
  await page.getByLabelText("Pull request title").fill("Updated title");
  await page.getByRole("button", { name: "Save title" }).click();
  await expect.element(page.getByText(/Head changed/)).toBeVisible();
  await page.getByRole("button", { name: "Save title" }).click();
  await expect.poll(() => update.mock.calls.length).toBe(2);
  expect(update.mock.calls[0]?.[1]).not.toBe(update.mock.calls[1]?.[1]);
});
it("gates and executes ready, draft, update, close, reopen, revert and delete", async () => {
  const draftDetail = { ...PR_DETAIL, summary: { ...PR_OPEN, isDraft: true } };
  const first = show({ detail: draftDetail });
  await page.getByRole("button", { name: "Ready for review" }).click();
  await expect.poll(() => first.action.mock.calls.length).toBe(1);
  expect(first.action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "ready" } });
  root?.unmount(); client?.close(); mount?.remove(); installForgePort(null); useRightPanelStore.getState().close(rightPanelThreadRef("t-billing"));
  const second = show();
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Update branch (rebase)" }).click();
  await expect.poll(() => second.action.mock.calls.length).toBe(1);
  expect(second.action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "update-branch", updateMethod: "rebase" } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Convert to draft" }).click();
  await expect.poll(() => second.action.mock.calls.length).toBe(2);
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Close pull request" }).click();
  await page.getByRole("menuitem", { name: "Confirm close?" }).click();
  await expect.poll(() => second.action.mock.calls.length).toBe(3);
  root?.unmount(); client?.close(); mount?.remove(); installForgePort(null); useRightPanelStore.getState().close(rightPanelThreadRef("t-billing"));
  const third = show({ detail: { ...PR_DETAIL, summary: { ...PR_OPEN, state: "closed" } } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Reopen pull request" }).click();
  await expect.poll(() => third.action.mock.calls.length).toBe(1);
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Delete branch" }).click();
  await expect.element(page.getByRole("alertdialog")).toBeVisible();
  await page.getByRole("alertdialog").getByRole("button", { name: "Delete branch" }).click();
  await expect.poll(() => third.action.mock.calls.length).toBe(2);
  expect(third.action.mock.calls[1]?.[0]).toMatchObject({ input: { action: "delete-branch" } });
  root?.unmount(); client?.close(); mount?.remove(); installForgePort(null); useRightPanelStore.getState().close(rightPanelThreadRef("t-billing"));
  const fourth = show({ detail: { ...PR_DETAIL, summary: { ...PR_OPEN, state: "merged" } } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Revert changes" }).click();
  await page.getByRole("menuitem", { name: "Confirm revert?" }).click();
  await expect.poll(() => fourth.action.mock.calls.length).toBe(1);
  expect(fourth.action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "revert" } });
});
it("does not enable merge when authoritative inputs are missing", async () => {
  show({ detail: { ...PR_DETAIL, headSha: undefined, summary: { ...PR_OPEN, mergeability: undefined, checksState: undefined } } as unknown as typeof PR_DETAIL });
  await expect.element(page.getByRole("button", { name: "Merge pull request" })).toBeDisabled();
});
it.each(["BLOCKED", "UNKNOWN", "FUTURE_STATUS", "BEHIND", "DIRTY", "DRAFT"])("keeps merge disabled for explicit %s state despite a mergeable summary", async (mergeStateStatus) => {
  show({ detail: { ...PR_DETAIL, mergeStateStatus, summary: { ...PR_OPEN, checksState: "passing" }, checks: [{ name: "build", status: "success", description: null, url: null }] } });
  await expect.element(page.getByRole("button", { name: "Merge pull request" }), { timeout: 2500 }).toBeDisabled();
});
it.each(["CLEAN", "HAS_HOOKS", "UNSTABLE"])("allows an otherwise ready merge with %s state", async (mergeStateStatus) => {
  show({ detail: { ...PR_DETAIL, mergeStateStatus, summary: { ...PR_OPEN, checksState: "passing" }, checks: [{ name: "build", status: "success", description: null, url: null }] } });
  await expect.element(page.getByRole("button", { name: "Merge pull request" }), { timeout: 2500 }).toBeEnabled();
});
it("makes auto-merge the primary action while checks are pending", async () => {
  const caps = { ...permissions, autoMergeEnabled: false, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "enable-auto-merge"], expectedHeadMergeMethods: ["squash"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "enable-auto-merge"] } };
  const detail = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "pending" as const }, checks: [{ name: "build", status: "pending" as const, description: null, url: null }] };
  const { action } = show({ detail, caps });
  await page.getByLabelText("Merge method").selectOptions("squash");
  await page.getByRole("button", { name: "Auto-merge (squash and merge)" }).click({ timeout: 2500 });
  await page.getByRole("button", { name: "Confirm auto-merge?" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "enable-auto-merge", mergeMethod: "squash", headSha: "deadbeef1234" } });
  expect(document.querySelector('[aria-label="Merge pull request"]')).toBeNull();
});
it("keeps merge disabled with a reason when pending checks cannot enable auto-merge", async () => {
  const detail = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "pending" as const }, checks: [{ name: "build", status: "pending" as const, description: null, url: null }] };
  show({ detail, caps: { ...permissions, autoMergeEnabled: false, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "enable-auto-merge"] } } });
  const merge = page.getByRole("button", { name: "Merge pull request" });
  await expect.element(merge).toBeDisabled();
  await expect.element(merge).toHaveAttribute("aria-description", "Merge unavailable until mergeability, checks, head and merge methods are known and ready.");
  await page.getByTestId("pr-merge-tooltip").hover();
  await expect.element(page.getByText("Merge unavailable until mergeability, checks, head and merge methods are known and ready.")).toBeVisible();
  expect(document.querySelector('[aria-label^="Auto-merge ("]')).toBeNull();
});
it.each(["checks", "unrecognized checks", "auto-merge"] as const)("does not promote auto-merge when %s state is unknown", async (missing) => {
  const detail = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: missing === "checks" ? undefined : missing === "unrecognized checks" ? "unknown" : "pending" }, checks: [] } as unknown as typeof PR_DETAIL;
  const added = ["enable-auto-merge"];
  show({ detail, caps: { ...permissions, ...(missing !== "auto-merge" ? { autoMergeEnabled: false } : {}), capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, ...added] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, ...added] } } });
  await expect.element(page.getByRole("button", { name: "Merge pull request" })).toBeDisabled();
  expect(document.querySelector('[aria-label^="Auto-merge ("]')).toBeNull();
});
it("promotes auto-merge for failing checks as in GOAT 1", async () => {
  const detail = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "failing" as const }, checks: [{ name: "build", status: "failure" as const, description: null, url: null }] };
  const added = ["enable-auto-merge"];
  show({ detail, caps: { ...permissions, autoMergeEnabled: false, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, ...added] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, ...added] } } });
  await expect.element(page.getByRole("button", { name: "Auto-merge (merge)" })).toBeVisible();
});
it("keeps uncertainty and a draft while discarding a late detail response", async () => {
  const world = demoWorld();
  world.forgePullRequests = { host: PR_OPEN.host, repository: PR_OPEN.repository, items: [PR_OPEN] };
  const fake = new FakeHost(world);
  const sent: import("../host/wire.ts").ClientFrame[] = [];
  let deliver: ((frame: import("../host/wire.ts").HostFrame) => void) | undefined;
  let oldReq: string | undefined;
  let holdNext = false, wrote = false, failRefresh = false;
  const provider = { kind: "github", label: "GitHub", status: "available" as const, version: null, installHint: "", detail: null, auth: { status: "authenticated" as const, host: "github.com", account: "alice", detail: null } };
  const detail = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "passing" as const }, checks: [{ name: "build", status: "success" as const, description: "ok", url: null }] };
  const transport: import("../host/transport.ts").Transport = {
    get state() { return fake.state; },
    onState: (cb) => fake.onState(cb),
    onFrame: (cb) => { deliver = cb; return fake.onFrame((frame) => cb(frame.type === "host_status" ? { ...frame, forge: true, pullRequestMethods: ["pull_request_capabilities", "pull_request_run_action", "pull_request_update"] } : frame)); },
    close: () => fake.close(),
    send(frame) {
      sent.push(frame);
      if (frame.type === "subscribe_pull_request") return;
      if (frame.type === "forge_providers") { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { forgeProviders: [provider] } })); return; }
      if (frame.type === "pull_request_capabilities") { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestCapabilities: permissions } })); return; }
      if (frame.type === "pull_request_update") { wrote = true; queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "lost", retryable: false } })); return; }
      if (frame.type === "pull_request_get") {
        if (holdNext) { oldReq = frame.reqId; holdNext = false; return; }
        if (failRefresh) { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unavailable", reason: "unavailable", message: "refresh unavailable", retryable: false } })); return; }
        const answer = wrote ? { ...detail, body: "Fresh authoritative body" } : detail;
        queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDetail: answer } })); return;
      }
      fake.send(frame);
    },
  };
  client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef("t-billing"), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  await page.getByRole("button", { name: "Edit title" }).click();
  await page.getByLabelText("Pull request title").fill("Keep this title");
  holdNext = true;
  await page.getByRole("button", { name: "Refresh pull request" }).click();
  await expect.poll(() => Boolean(oldReq)).toBe(true);
  await page.getByRole("button", { name: "Save title" }).click();
  await expect.element(page.getByText(/may have applied.*check the PR/i)).toBeVisible();
  await expect.element(page.getByText("Fresh authoritative body")).toBeVisible();
  if (!oldReq) throw new Error("missing held detail request");
  deliver?.({ type: "command_result", reqId: oldReq, ok: true, value: { pullRequestDetail: detail } });
  await expect.element(page.getByText("Fresh authoritative body")).toBeVisible();
  await expect.element(page.getByLabelText("Pull request title")).toHaveValue("Keep this title");
  failRefresh = true;
  await page.getByRole("button", { name: "Refresh pull request" }).click();
  await expect.element(page.getByText("refresh unavailable")).toBeVisible();
  await expect.element(page.getByText(/may have applied.*check the PR/i)).toBeVisible();
  expect(sent.filter((frame) => frame.type === "pull_request_update")).toHaveLength(1);
});
it.each([
  { name: "ready", label: "Ready for review", state: "open", draft: true, role: "button" },
  { name: "draft", label: "Convert to draft", state: "open", draft: false, role: "menuitem" },
  { name: "close", label: "Close pull request", state: "open", draft: false, role: "menuitem" },
  { name: "reopen", label: "Reopen pull request", state: "closed", draft: false, role: "menuitem" },
  { name: "update branch", label: "Update branch (rebase)", state: "open", draft: false, role: "menuitem" },
  { name: "delete branch", label: "Delete branch", state: "closed", draft: false, role: "menuitem" },
  { name: "revert", label: "Revert changes", state: "merged", draft: false, role: "menuitem" },
])("offers the permitted $name control", async ({ label, state, draft, role }) => {
  show({ detail: { ...PR_DETAIL, summary: { ...PR_OPEN, state, isDraft: draft } } });
  if (role === "menuitem") await page.getByRole("button", { name: "More pull request actions" }).click();
  await expect.element(page.getByRole(role as "button" | "menuitem", { name: label }), { timeout: 1800 }).toBeVisible();
});
it("gates merge methods on both capability and detail support", async () => {
  show({ detail: { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "passing" }, checks: [{ name: "build", status: "success", description: "ok", url: null }], mergeCapabilities: { merge: true, squash: true, rebase: false } }, caps: { ...permissions, capabilities: { ...permissions.capabilities, mergeMethods: ["rebase"] } } });
  await expect.element(page.getByRole("button", { name: "Merge pull request" })).toBeDisabled();
  expect(document.querySelector<HTMLSelectElement>('[aria-label="Merge method"]')?.options.length).toBe(0);
});
it("keeps a description draft when changing tabs after a refusal", async () => {
  const update = vi.fn(async () => { throw Object.assign(new Error("Try later"), { code: "failed_precondition" }); });
  show({ update });
  await page.getByRole("button", { name: "Edit description" }).click();
  await page.getByLabelText("Pull request description").fill("Unsent body");
  await page.getByRole("button", { name: "Save description" }).click();
  await expect.element(page.getByText(/Try later/)).toBeVisible();
  await page.getByRole("tab", { name: "Timeline" }).click();
  await page.getByRole("tab", { name: "Summary" }).click();
  await expect.element(page.getByLabelText("Pull request description")).toHaveValue("Unsent body");
});
it("keeps the authoritative title while a save is pending", async () => {
  let finish: (() => void) | undefined;
  const update = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
  show({ update });
  await page.getByRole("button", { name: "Edit title" }).click();
  await page.getByLabelText("Pull request title").fill("Not optimistic");
  await page.getByRole("button", { name: "Save title" }).click();
  await expect.element(page.getByLabelText("Pull request title")).toHaveValue("Not optimistic");
  await expect.element(page.getByRole("button", { name: "Save title" })).toBeDisabled();
  expect(document.body.textContent).not.toContain("Not optimistic");
  finish?.();
});
it("does not offer update methods absent from either permission list", async () => {
  show({ caps: { ...permissions, capabilities: { ...permissions.capabilities, updateMethods: ["merge"] }, viewerPermissions: { ...permissions.viewerPermissions, updateMethods: ["rebase"] } } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  expect(document.body.textContent).not.toContain("Update branch");
});
it("hides auto-merge and workflow approval without their state", async () => {
  const added = ["enable-auto-merge", "disable-auto-merge", "approve-workflows"];
  show({ caps: { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, ...added] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, ...added] } } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  expect(document.body.textContent).not.toMatch(/auto-merge|approve workflows/i);
});
it("enables auto-merge with the selected method and approves pending workflows", async () => {
  const added = ["enable-auto-merge", "disable-auto-merge", "approve-workflows"];
  const caps = { ...permissions, autoMergeEnabled: false, workflowApprovalsRequired: 2, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, ...added] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, ...added] } };
  const { action } = show({ caps });
  await page.getByLabelText("Merge method").selectOptions("squash");
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Enable auto-merge" }).click();
  await page.getByRole("menuitem", { name: "Confirm auto-merge?" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "enable-auto-merge", mergeMethod: "squash" } });
  expect(action.mock.calls[0]?.[0].input).not.toHaveProperty("headSha");
  await expect.element(page.getByText(/2 workflows/i)).toBeVisible();
  await page.getByRole("button", { name: "Approve workflows to run" }).click();
  await page.getByRole("button", { name: "Confirm approve?" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(2);
  expect(action.mock.calls[1]?.[0]).toMatchObject({ input: { action: "approve-workflows" } });
});
it("shows the armed auto-merge method and disables it when permitted", async () => {
  const added = ["enable-auto-merge", "disable-auto-merge"];
  const caps = { ...permissions, autoMergeEnabled: true, autoMergeMethod: "squash" as const, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, ...added] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, ...added] } };
  const { action } = show({ caps });
  await expect.element(page.getByText(/auto-merge.*squash/i)).toBeVisible();
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Disable auto-merge" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "disable-auto-merge" } });
});
it("includes the head guard for auto-merge only when the selected method supports it", async () => {
  const caps = { ...permissions, autoMergeEnabled: false, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "enable-auto-merge"], expectedHeadMergeMethods: ["squash"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "enable-auto-merge"] } };
  const { action } = show({ caps });
  await page.getByLabelText("Merge method").selectOptions("squash");
  await page.getByRole("button", { name: "More pull request actions" }).click();
  await page.getByRole("menuitem", { name: "Enable auto-merge" }).click();
  await page.getByRole("menuitem", { name: "Confirm auto-merge?" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "enable-auto-merge", mergeMethod: "squash", headSha: "deadbeef1234" } });
});
it("hides reported auto-merge and workflow actions when permissions do not allow them", async () => {
  show({ caps: { ...permissions, autoMergeEnabled: true, autoMergeMethod: "squash", workflowApprovalsRequired: 2, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "disable-auto-merge", "approve-workflows"] } } });
  await page.getByRole("button", { name: "More pull request actions" }).click();
  expect(document.body.textContent).not.toMatch(/auto-merge|approve workflows|awaiting approval/i);
});
it("hides reported auto-merge and workflow actions when the host does not advertise writes", async () => {
  const added = ["enable-auto-merge", "disable-auto-merge", "approve-workflows"];
  show({ methods: ["pull_request_capabilities"], caps: { ...permissions, autoMergeEnabled: true, autoMergeMethod: "squash", workflowApprovalsRequired: 2, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, ...added] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, ...added] } } });
  await expect.element(page.getByText("Pull request actions unavailable on this host.")).toBeVisible();
  await page.getByRole("button", { name: "More pull request actions" }).click();
  expect(document.body.textContent).not.toMatch(/auto-merge|approve workflows|awaiting approval/i);
});
it("re-runs failed checks on the head shown after a confirming second click", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "rerun-failed-checks"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "rerun-failed-checks"] } };
  const detail = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "failing" as const }, checks: [{ name: "build", status: "failure" as const, description: null, url: null }, { name: "lint", status: "success" as const, description: null, url: null }] };
  const { action } = show({ detail, caps });
  await page.getByRole("button", { name: "Re-run failed checks" }).click();
  expect(action.mock.calls.length).toBe(0);
  await page.getByRole("button", { name: "Confirm re-run?" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "rerun-failed-checks", headSha: detail.headSha } });
});
it("re-runs all checks on the head shown after confirmation", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "rerun-all-checks"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "rerun-all-checks"] } };
  const detail = { ...PR_DETAIL, checks: [{ name: "build", status: "success" as const, description: null, url: "https://github.com/goat-si/goat/actions/runs/1" }] };
  const { action } = show({ caps, detail });
  await page.getByRole("button", { name: "Re-run all checks" }).click();
  expect(action.mock.calls.length).toBe(0);
  await page.getByRole("button", { name: "Confirm re-run all?" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "rerun-all-checks", headSha: PR_DETAIL.headSha } });
});
it("adds an eligible pull request to the merge queue after confirmation", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "enqueue-merge-queue"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "enqueue-merge-queue"] } };
  const detail = { ...PR_DETAIL, mergeQueue: { enabled: true, autoMergeAllowed: false, entryState: null } };
  const { action } = show({ detail, caps });
  await page.getByRole("button", { name: "Add to merge queue" }).click();
  expect(action.mock.calls.length).toBe(0);
  await page.getByRole("button", { name: "Confirm add to merge queue?" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "enqueue-merge-queue", headSha: detail.headSha } });
});
it.each([
  { name: "label", summary: { ...PR_DETAIL.summary, labels: [{ name: "do-not-merge", color: null }] }, body: "Ready" },
  { name: "description", summary: PR_DETAIL.summary, body: "HOLD: wait for release" },
])("does not offer enqueue for a $name hold", async ({ summary, body }) => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "enqueue-merge-queue"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "enqueue-merge-queue"] } };
  const detail = { ...PR_DETAIL, summary, body, mergeQueue: { enabled: true, autoMergeAllowed: false, entryState: null } };
  show({ detail, caps });
  await expect.element(page.getByRole("button", { name: "Merge pull request" })).toBeVisible();
  expect(document.body.textContent).not.toContain("Add to merge queue");
});
it("removes a queued pull request only with permission and confirmation", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "dequeue-merge-queue"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "dequeue-merge-queue"] } };
  const detail = { ...PR_DETAIL, mergeQueue: { enabled: true, autoMergeAllowed: false, entryState: "QUEUED" } };
  const { action } = show({ detail, caps });
  await page.getByRole("button", { name: "Remove from merge queue" }).click();
  expect(action.mock.calls.length).toBe(0);
  await expect.element(page.getByText("The PR head can change between the final check and removal.")).toBeVisible();
  await page.getByRole("button", { name: "Confirm remove from merge queue?" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "dequeue-merge-queue", headSha: detail.headSha } });
});
it("does not offer queue actions without writer permission", async () => {
  const detail = { ...PR_DETAIL, mergeQueue: { enabled: true, autoMergeAllowed: false, entryState: "QUEUED" } };
  show({ detail });
  await expect.element(page.getByText(PR_OPEN.title).first()).toBeVisible();
  expect(document.body.textContent).not.toContain("Remove from merge queue");
});
it("does not offer direct enqueue when repository auto-merge is enabled", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "enqueue-merge-queue"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "enqueue-merge-queue"] } };
  const detail = { ...PR_DETAIL, mergeQueue: { enabled: true, autoMergeAllowed: true, entryState: null } };
  show({ detail, caps });
  await expect.element(page.getByText(PR_OPEN.title).first()).toBeVisible();
  expect(document.body.textContent).not.toContain("Add to merge queue");
});
it("offers no re-run when every check passed", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "rerun-failed-checks"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "rerun-failed-checks"] } };
  show({ caps });
  await expect.element(page.getByText("build").first()).toBeVisible();
  expect(document.body.textContent).not.toContain("Re-run failed checks");
});
it("offers no re-run without the permission", async () => {
  const failing = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "failing" as const }, checks: [{ name: "build", status: "failure" as const, description: null, url: null }] };
  show({ detail: failing });
  await expect.element(page.getByText("build").first()).toBeVisible();
  expect(document.body.textContent).not.toContain("Re-run failed checks");
});

it("reports checks that cannot be re-run through GitHub Actions", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "rerun-all-checks"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "rerun-all-checks"] } };
  const detail = { ...PR_DETAIL, checks: [{ name: "actions", status: "success" as const, description: null, url: "https://github.com/goat-si/goat/actions/runs/1" }, { name: "external", status: "success" as const, description: null, url: "https://ci.example/check" }, { name: "missing", status: "failure" as const, description: null, url: null }] };
  show({ detail, caps });
  await expect.element(page.getByText("Shown checks not re-run (not linked to this repository's Actions runs): 2", { exact: true })).toBeVisible();
});

it("disables re-run all when none of the shown checks has an eligible Actions run", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "rerun-all-checks"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "rerun-all-checks"] } };
  const detail = { ...PR_DETAIL, checks: [{ name: "external", status: "success" as const, description: null, url: "https://ci.example/check" }] };
  const { action } = show({ detail, caps });
  await expect.element(page.getByRole("button", { name: "Re-run all checks" })).toBeDisabled();
  expect(action).not.toHaveBeenCalled();
});

it("reports the accepted run count while keeping a partial rerun uncertain", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "rerun-all-checks"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "rerun-all-checks"] } };
  const detail = { ...PR_DETAIL, checks: [{ name: "build", status: "success" as const, description: null, url: "https://github.com/goat-si/goat/actions/runs/1" }] };
  const action = vi.fn(async () => { throw Object.assign(new Error("lost reply"), { code: "unknown_outcome", details: { acceptedRuns: 2 } }); });
  show({ caps, detail, action });
  await page.getByRole("button", { name: "Re-run all checks" }).click();
  await page.getByRole("button", { name: "Confirm re-run all?" }).click();
  await expect.element(page.getByText("Accepted workflow runs: 2. The remaining outcome is unknown; check before retrying.")).toBeVisible();
  expect(action).toHaveBeenCalledOnce();
});

it("does not trust an out-of-range accepted-run count", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, actions: [...permissions.capabilities.actions, "rerun-all-checks"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "rerun-all-checks"] } };
  const detail = { ...PR_DETAIL, checks: [{ name: "build", status: "success" as const, description: null, url: "https://github.com/goat-si/goat/actions/runs/1" }] };
  const action = vi.fn(async () => { throw Object.assign(new Error("lost reply"), { code: "unknown_outcome", details: { acceptedRuns: 51 } }); });
  show({ caps, detail, action });
  await page.getByRole("button", { name: "Re-run all checks" }).click();
  await page.getByRole("button", { name: "Confirm re-run all?" }).click();
  await expect.element(page.getByText("This action may have applied. Check the PR before trying again.")).toBeVisible();
  expect(document.body.textContent).not.toContain("Accepted workflow runs: 51");
});


it("runs a typed workflow from the pull request panel after confirmation", async () => {
  const caps = { ...permissions, capabilities: { ...permissions.capabilities, workflowRuns: true, actions: [...permissions.capabilities.actions, "dispatch-workflow"] }, viewerPermissions: { ...permissions.viewerPermissions, actions: [...permissions.viewerPermissions.actions, "dispatch-workflow"] } };
  const workflow = vi.fn(async (input: { includeWorkflows?: boolean }) => input.includeWorkflows ? { runs: [], jobs: [], truncated: false, workflows: [{ id: 11, name: "Deploy", inputs: [{ name: "target", description: "Target", type: "choice", required: true, options: ["staging", "production"] }] }] } : { runs: [], jobs: [], truncated: false });
  const action = vi.fn<(request: { input: Record<string, unknown> }) => Promise<object>>(async () => ({}));
  show({ caps, workflow, action });
  await page.getByText("Workflow runs", { exact: true }).click();
  await page.getByRole("button", { name: "Run workflow" }).click();
  await page.getByLabelText("Workflow").selectOptions("11");
  await page.getByLabelText("Target").selectOptions("staging");
  await page.getByRole("button", { name: "Run workflow" }).click();
  expect(action).not.toHaveBeenCalled();
  await page.getByRole("button", { name: "Confirm workflow run" }).click();
  await expect.poll(() => action.mock.calls.length).toBe(1);
  expect(action.mock.calls[0]?.[0]).toMatchObject({ input: { action: "dispatch-workflow", workflowId: 11, workflowInputs: { target: "staging" } } });
});
