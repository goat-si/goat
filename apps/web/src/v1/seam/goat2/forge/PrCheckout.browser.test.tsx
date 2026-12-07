import "../../../../app.css";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { HostProvider } from "../../../../host/HostProvider";
import { HostClient } from "../../../../host/client";
import { memoryStorage } from "../../../../host/outbox";
import { FakeHost } from "../../../../host/fakeHost";
import { demoWorld } from "../../../../host/demoWorld";
import type { Transport } from "../../../../host/transport";
import type { ClientFrame, HostFrame } from "../../../../host/wire";
import { threadKey } from "../../../../host/threadIdentity";
import { ThreadMode } from "../../../../threads/ThreadMode";
import { DEFAULT_UI } from "../../../../ui-state/uiState";
import { useRightPanelStore } from "../../../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures";
import { getWorkspaceMutationRevision } from "./forgePort";

let root: Root | undefined, mount: HTMLDivElement | undefined, client: HostClient | undefined;
const peer = { nodeId: "peer-a", name: "Peer A" }, remoteKey = threadKey("t-billing", peer);
afterEach(() => { root?.unmount(); client?.close(); mount?.remove(); root = undefined; client = undefined; mount = undefined; useRightPanelStore.getState().close(rightPanelThreadRef("t-billing")); useRightPanelStore.getState().close(rightPanelThreadRef(remoteKey)); });
function show(mode: "local" | "worktree", options: { advertise?: boolean; advertiseLink?: boolean; linkUnknown?: boolean; remote?: boolean; remoteWorktree?: boolean; offHead?: boolean; failures?: Array<{ code: string; reason: string; message: string; retryable: boolean }>; startFailure?: boolean; startUnknown?: boolean; holdPrepare?: (frame: Extract<ClientFrame, { type: "git_prepare_pull_request_thread" }>, deliver: (frame: HostFrame) => void) => void } = {}) {
  const world = demoWorld();
  if (options.remote && world.threads["t-billing"]) world.threads["t-billing"].card = { ...world.threads["t-billing"].card, machine: peer };
  const fake = new FakeHost(world), sent: ClientFrame[] = [];
  const threadId = options.remote ? remoteKey : "t-billing";
  let deliver: ((frame: HostFrame) => void) | undefined;
  const transport: Transport = {
    get state() { return fake.state; }, onState: (cb) => fake.onState(cb),
    onFrame: (cb) => { deliver = cb; return fake.onFrame((frame) => cb(frame.type === "host_status" ? { ...frame, forge: true, remotePanels: true, pullRequestMethods: options.advertise === false ? [] : ["git_prepare_pull_request_thread", ...(options.advertiseLink ? ["link_thread_pull_request"] : [])] } : frame)); }, close: () => fake.close(),
    send(frame) {
      sent.push(frame);
      if (frame.type === "subscribe_pull_request") return;
      if (frame.type === "get_machine_new_thread_options" && options.remoteWorktree !== undefined) { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { machineNewThreadOptions: { projects: [], providers: [], worktreeProjectIds: [], ...(options.remoteWorktree ? { prWorktreeCheckout: true } : {}) } } })); return; }
      if (frame.type === "pull_request_get") { const summary = frame.pullRequest.number === 7713 ? { ...PR_OPEN, number: 7713, title: "Other checkout PR", url: "https://github.com/goat-si/goat/pull/7713" } : PR_OPEN; queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDetail: { ...PR_DETAIL, summary } } })); return; }
      if (frame.type === "git_prepare_pull_request_thread") { if (options.holdPrepare) { options.holdPrepare(frame, (reply) => deliver?.(reply)); return; } const failure = options.failures?.shift(); if (failure) { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: false, error: failure } as HostFrame)); return; } queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { gitPreparePullRequestThread: { pullRequest: { number: PR_OPEN.number, title: PR_OPEN.title, url: PR_OPEN.url, baseBranch: PR_OPEN.baseBranch, headBranch: PR_OPEN.headBranch, state: "open" }, branch: "pr-branch", worktreePath: mode === "worktree" ? "/repo/pr-worktree" : null, isOnPullRequestHead: !options.offHead } } })); return; }
      if (frame.type === "start_thread") { if (options.startUnknown) { queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "lost", retryable: false } })); return; } if (options.startFailure) { options.startFailure = false; queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: false, error: { code: "failed_precondition", reason: "model_unavailable", message: "Model unavailable", retryable: false } })); return; } queueMicrotask(() => deliver?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { threadId: "new-pr-thread" } })); return; }
      if (frame.type === "link_thread_pull_request") { queueMicrotask(() => deliver?.(options.linkUnknown ? { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "lost", retryable: false } } : { type: "command_result", reqId: frame.reqId, ok: true, value: {} })); return; }
      fake.send(frame);
    },
  };
  client = new HostClient(transport, { outbox: memoryStorage(), cache: null });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(rightPanelThreadRef(threadId), { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
  return sent;
}
it.each(["local", "worktree"] as const)("prepares the %s checkout and starts a PR thread", async (mode) => {
  await page.viewport(1440, 900); const sent = show(mode);
  await page.getByRole("button", { name: "Check out" }).click({ timeout: 3000 });
  await page.getByRole("button", { name: mode === "local" ? "Local" : "Worktree", exact: true }).click();
  await expect.poll(() => sent.some((frame) => frame.type === "start_thread")).toBe(true);
  expect(sent.find((frame) => frame.type === "git_prepare_pull_request_thread")).toMatchObject({ mode, reference: { host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number }, threadId: "t-billing" });
  const started = sent.find((frame) => frame.type === "start_thread");
  expect(started).toMatchObject({ kind: "user", ...(mode === "worktree" ? { workspaceStrategy: { type: "existing_worktree", worktreePath: "/repo/pr-worktree", branch: "pr-branch" } } : {}) });
});
it("allows a deliberate new checkout after reopening a completed checkout", async () => {
  await page.viewport(1440, 900); const sent = show("local");
  await page.getByRole("button", { name: "Check out" }).click();
  await page.getByRole("button", { name: "Local", exact: true }).click();
  await expect.element(page.getByRole("button", { name: "Open thread" })).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: "Check out" }).click();
  await page.getByRole("button", { name: "Check out again" }).click();
  await page.getByRole("button", { name: "Local", exact: true }).click();
  await expect.poll(() => sent.filter((frame) => frame.type === "start_thread").length).toBe(2);
  const attempts = sent.filter((frame) => frame.type === "git_prepare_pull_request_thread");
  expect(attempts).toHaveLength(2);
  expect(attempts[0]?.clientRequestId).not.toBe(attempts[1]?.clientRequestId);
});
it("links the created thread to the prepared pull request when the host advertises linking", async () => {
  await page.viewport(1440, 900); const sent = show("worktree", { advertiseLink: true });
  await page.getByRole("button", { name: "Check out" }).click(); await page.getByRole("button", { name: "Worktree", exact: true }).click();
  await expect.poll(() => sent.some((frame) => frame.type === "link_thread_pull_request")).toBe(true);
  expect(sent.find((frame) => frame.type === "link_thread_pull_request")).toMatchObject({ threadId: "new-pr-thread", pullRequest: { host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number }, url: PR_OPEN.url });
});
it("retains the created thread when its PR link outcome is unknown", async () => {
  await page.viewport(1440, 900); const sent = show("worktree", { advertiseLink: true, linkUnknown: true });
  await page.getByRole("button", { name: "Check out" }).click(); await page.getByRole("button", { name: "Worktree", exact: true }).click();
  await expect.element(page.getByText(/thread started.*PR link may not have applied/i)).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Open thread" })).toBeVisible();
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread")).toHaveLength(1);
  expect(sent.filter((frame) => frame.type === "start_thread")).toHaveLength(1);
  expect(sent.filter((frame) => frame.type === "link_thread_pull_request")).toHaveLength(1);
});

it.each([
  { reason: "dirty_worktree", message: "Local changes would be overwritten", code: "failed_precondition" },
  { reason: "checkout_unsupported", message: "Provider cannot check out this PR", code: "failed_precondition" },
  { reason: "unknown_outcome", message: "lost", code: "unknown_outcome" },
])("shows $reason without starting or retrying a thread", async ({ reason, message, code }) => {
  await page.viewport(1440, 900); const sent = show("local", { failures: [{ code, reason, message, retryable: false }] });
  const before = getWorkspaceMutationRevision("~/Developer/api-server");
  await page.getByRole("button", { name: "Check out" }).click(); await page.getByRole("button", { name: "Local", exact: true }).click();
  await expect.element(page.getByText(reason === "unknown_outcome" ? /may have changed the repository/i : new RegExp(message))).toBeVisible();
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread")).toHaveLength(1);
  expect(sent.filter((frame) => frame.type === "start_thread")).toHaveLength(0);
  if (reason === "unknown_outcome") await expect.element(page.getByRole("button", { name: "Local", exact: true })).toBeDisabled();
  if (reason === "unknown_outcome") expect(getWorkspaceMutationRevision("~/Developer/api-server")).toBeGreaterThan(before);
});
it("uses a new attempt id after a retryable head change", async () => {
  await page.viewport(1440, 900); const sent = show("local", { failures: [{ code: "failed_precondition", reason: "head_moved", message: "Head moved", retryable: true }] });
  await page.getByRole("button", { name: "Check out" }).click(); await page.getByRole("button", { name: "Local", exact: true }).click();
  await expect.element(page.getByText(/Head moved.*Try again/i)).toBeVisible();
  await page.getByRole("button", { name: "Local", exact: true }).click();
  await expect.poll(() => sent.filter((frame) => frame.type === "git_prepare_pull_request_thread").length).toBe(2);
  const attempts = sent.filter((frame) => frame.type === "git_prepare_pull_request_thread");
  expect(attempts[0]?.clientRequestId).not.toBe(attempts[1]?.clientRequestId);
});
it("retries a refused thread start without repeating the checkout", async () => {
  await page.viewport(1440, 900); const sent = show("worktree", { startFailure: true });
  await page.getByRole("button", { name: "Check out" }).click(); await page.getByRole("button", { name: "Worktree", exact: true }).click();
  await expect.element(page.getByText("Model unavailable")).toBeVisible();
  await page.getByRole("button", { name: "Start thread" }).click();
  await expect.poll(() => sent.filter((frame) => frame.type === "start_thread").length).toBe(2);
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread")).toHaveLength(1);
});
it("keeps an uncertain thread start from being retried", async () => {
  await page.viewport(1440, 900); const sent = show("worktree", { startUnknown: true });
  await page.getByRole("button", { name: "Check out" }).click(); await page.getByRole("button", { name: "Worktree", exact: true }).click();
  await expect.element(page.getByText(/thread may have started.*check the sidebar/i)).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Start thread" })).toBeDisabled();
  expect(page.getByRole("button", { name: "Check out again" }).elements()).toHaveLength(0);
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread")).toHaveLength(1);
  expect(sent.filter((frame) => frame.type === "start_thread")).toHaveLength(1);
});
it("warns when the checkout could not be confirmed at the PR head", async () => {
  await page.viewport(1440, 900); show("local", { offHead: true });
  await page.getByRole("button", { name: "Check out" }).click(); await page.getByRole("button", { name: "Local", exact: true }).click();
  await expect.element(page.getByText(/not confirmed on the latest commit/i).first()).toBeVisible();
});
it("never sends checkout when the host does not advertise the method", async () => {
  await page.viewport(1440, 900); const sent = show("local", { advertise: false });
  await expect.element(page.getByRole("button", { name: "Check out" })).toBeDisabled();
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread")).toHaveLength(0);
});
it("routes a remote checkout to the owner and reports an outdated owner", async () => {
  await page.viewport(1440, 900); const sent = show("local", { remote: true, remoteWorktree: false, failures: [{ code: "failed_precondition", reason: "not_available", message: "unsupported", retryable: false }] });
  await page.getByRole("button", { name: "Check out" }).click();
  await expect.element(page.getByText("Worktree checkout is unavailable on Peer A.")).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Worktree", exact: true })).toBeDisabled();
  await page.getByRole("button", { name: "Local", exact: true }).click();
  await expect.element(page.getByText("Pull request checkout unavailable on Peer A.")).toBeVisible();
  expect(sent.find((frame) => frame.type === "git_prepare_pull_request_thread")).toMatchObject({ threadId: "t-billing", machine: peer, mode: "local" });
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread")).toHaveLength(1);
  expect(sent.filter((frame) => frame.type === "start_thread")).toHaveLength(0);
});

it.each(["success", "unknown"])("settles a pending checkout in its original PR scope after switching (%s)", async (outcome) => {
  await page.viewport(1440, 900);
  let finish: (() => void) | undefined;
  const sent = show("local", { holdPrepare: (frame, deliver) => { finish = () => deliver(outcome === "unknown" ? { type: "command_result", reqId: frame.reqId, ok: false, error: { code: "unknown_outcome", reason: "unknown_outcome", message: "lost", retryable: false } } : { type: "command_result", reqId: frame.reqId, ok: true, value: { gitPreparePullRequestThread: { pullRequest: { number: PR_OPEN.number, title: PR_OPEN.title, url: PR_OPEN.url, baseBranch: PR_OPEN.baseBranch, headBranch: PR_OPEN.headBranch, state: "open" }, branch: "pr-branch", worktreePath: null, isOnPullRequestHead: true } } }); } });
  await page.getByRole("button", { name: "Check out" }).click(); await page.getByRole("button", { name: "Local", exact: true }).click();
  await expect.poll(() => Boolean(finish)).toBe(true);
  expect(page.getByRole("button", { name: "Check out again" }).elements()).toHaveLength(0);
  const ref = rightPanelThreadRef("t-billing");
  useRightPanelStore.getState().openPullRequest(ref, { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: 7713, url: "https://github.com/goat-si/goat/pull/7713" });
  await expect.element(page.getByText("Other checkout PR")).toBeVisible();
  finish?.();
  await page.getByRole("tab", { name: "#7712" }).click();
  await page.getByRole("button", { name: "Check out" }).click();
  if (outcome === "unknown") {
    await expect.element(page.getByText(/may have changed the repository/i)).toBeVisible();
    await expect.element(page.getByRole("button", { name: "Local", exact: true })).toBeDisabled();
    expect(sent.filter((frame) => frame.type === "start_thread")).toHaveLength(0);
  } else {
    await expect.element(page.getByRole("button", { name: "Open thread" })).toBeVisible();
    expect(sent.filter((frame) => frame.type === "start_thread")).toHaveLength(1);
  }
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread")).toHaveLength(1);
});

it("checks out a remote PR into a worktree on the machine that owns the thread", async () => {
  await page.viewport(1440, 900); const sent = show("worktree", { remote: true, remoteWorktree: true });
  await page.getByRole("button", { name: "Check out" }).click();
  await expect.element(page.getByRole("button", { name: "Worktree", exact: true })).toBeEnabled();
  expect(page.getByText("Worktree checkout is unavailable on Peer A.").elements()).toHaveLength(0);
  await page.screenshot({ path: "__screenshots__/remote-pr-worktree-enabled.png" });
  await page.getByRole("button", { name: "Worktree", exact: true }).click();
  await expect.poll(() => sent.some((frame) => frame.type === "start_thread")).toBe(true);
  expect(sent.find((frame) => frame.type === "git_prepare_pull_request_thread")).toMatchObject({ mode: "worktree", threadId: "t-billing", machine: peer });
  expect(sent.find((frame) => frame.type === "start_thread")).toMatchObject({ kind: "user", machine: peer, workspaceStrategy: { type: "existing_worktree", worktreePath: "/repo/pr-worktree", branch: "pr-branch" } });
});
it("keeps Worktree off for a machine that does not prepare PR worktrees", async () => {
  await page.viewport(1440, 900); const sent = show("worktree", { remote: true, remoteWorktree: false });
  await page.getByRole("button", { name: "Check out" }).click();
  await expect.element(page.getByText("Worktree checkout is unavailable on Peer A.")).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Worktree", exact: true })).toBeDisabled();
  await expect.element(page.getByRole("button", { name: "Local", exact: true })).toBeEnabled();
  await page.screenshot({ path: "__screenshots__/remote-pr-worktree-unavailable.png" });
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread")).toHaveLength(0);
});
it("an owner that refuses a worktree checkout loses only the worktree option", async () => {
  await page.viewport(1440, 900); const sent = show("local", { remote: true, remoteWorktree: true, failures: [{ code: "failed_precondition", reason: "remote_outdated", message: "Update GOAT 2 on Mac B", retryable: false }] });
  await page.getByRole("button", { name: "Check out" }).click();
  await page.getByRole("button", { name: "Worktree", exact: true }).click();
  await expect.element(page.getByText("Pull request checkout unavailable on Peer A.")).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Worktree", exact: true })).toBeDisabled();
  await expect.element(page.getByText("Worktree checkout is unavailable on Peer A.")).toBeVisible();
  await page.getByRole("button", { name: "Local", exact: true }).click();
  await expect.poll(() => sent.some((frame) => frame.type === "start_thread")).toBe(true);
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread").map((frame) => frame.mode)).toEqual(["worktree", "local"]);
});
it("retries a refused remote worktree thread start in the prepared mode", async () => {
  await page.viewport(1440, 900); const sent = show("worktree", { remote: true, remoteWorktree: true, startFailure: true });
  await page.getByRole("button", { name: "Check out" }).click(); await page.getByRole("button", { name: "Worktree", exact: true }).click();
  await expect.element(page.getByText("Model unavailable")).toBeVisible();
  await page.getByRole("button", { name: "Start thread" }).click();
  await expect.poll(() => sent.filter((frame) => frame.type === "start_thread").length).toBe(2);
  expect(sent.filter((frame) => frame.type === "git_prepare_pull_request_thread")).toHaveLength(1);
  expect(sent.filter((frame) => frame.type === "start_thread").at(-1)).toMatchObject({ machine: peer, workspaceStrategy: { type: "existing_worktree" } });
});
