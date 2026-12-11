import "../app.css";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostProvider } from "../host/HostProvider";
import { HostClient } from "../host/client";
import { memoryStorage } from "../host/outbox";
import { FakeHost } from "../host/fakeHost";
import { demoWorld } from "../host/demoWorld";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI } from "../ui-state/uiState";
import { useRightPanelStore } from "../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures";
import { installForgePort } from "./forgePort";

let root: Root | undefined, mount: HTMLDivElement | undefined, client: HostClient | undefined;
const scope = rightPanelThreadRef("t-billing");
afterEach(() => { root?.unmount(); client?.close(); mount?.remove(); root = undefined; client = undefined; mount = undefined; installForgePort(null); useRightPanelStore.getState().close(scope); });
const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, labels: true, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: true, listCandidates: true, searchCandidates: true } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: true, labels: true } };
const milestone = { number: 3, title: "Release 3", description: null, dueOn: null };
function show(port: ReturnType<typeof createTestForgePort>) {
  installForgePort(port);
  client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "integration" });
  mount = document.createElement("div"); mount.style.cssText = "width:1440px;height:900px"; document.body.append(mount); root = createRoot(mount);
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><ThreadMode ui={{ ...DEFAULT_UI, mode: "threads", threadId: "t-billing" }} setUi={() => {}} rail={null} lights={null} stamp={null} toggleSidebar={() => {}} /></HostProvider>);
  useRightPanelStore.getState().openPullRequest(scope, { projectId: "forge", host: PR_OPEN.host, repository: PR_OPEN.repository, number: PR_OPEN.number, url: PR_OPEN.url });
}
it("searches the host for milestones beyond the first page", async () => {
  const base = createTestForgePort({ enabled: true });
  const later = { number: 99, title: "Later release", description: null, dueOn: null, isCurrent: false };
  const candidates = vi.fn(async (request: { input: { query?: string } }) => ({ candidates: request.input.query === "Later" ? [later] : [], truncated: true }));
  const write = vi.fn<(input: { input: Record<string, unknown> }) => Promise<void>>(async () => {});
  show({ ...base, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, milestone: { current: null } } }), supportsPrMethod: () => true, getPrCapabilities: async () => ({ ...permissions, capabilities: { ...permissions.capabilities, milestone: true }, viewerPermissions: { ...permissions.viewerPermissions, milestone: true } }), getPrMilestoneCandidates: candidates, setPrMilestone: write } as unknown as typeof base);
  await page.getByLabelText("Change milestone").click();
  await page.getByLabelText("Search milestones").fill("Later");
  await expect.element(page.getByText("Later release", { exact: true })).toBeVisible();
  await page.getByText("Later release", { exact: true }).click();
  await expect.poll(() => write.mock.calls.length).toBe(1);
  expect(write.mock.calls[0]?.[0]).toMatchObject({ input: { milestone: 99 } });
});
it("shows the current milestone to a read-only viewer without reading candidates", async () => {
  const base = createTestForgePort({ enabled: true });
  const candidates = vi.fn(async () => ({ candidates: [], truncated: false }));
  show({ ...base, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, milestone: { current: milestone } } }), supportsPrMethod: () => true, getPrCapabilities: async () => ({ ...permissions, capabilities: { ...permissions.capabilities, milestone: true }, viewerPermissions: { ...permissions.viewerPermissions, milestone: false } }), getPrMilestoneCandidates: candidates, setPrMilestone: vi.fn() } as unknown as typeof base);
  await expect.element(page.getByText("Release 3", { exact: true })).toBeVisible();
  await expect.element(page.getByLabelText("Change milestone")).toHaveAttribute("aria-disabled", "true");
  expect(candidates).not.toHaveBeenCalled();
});
it("sets and explicitly clears a milestone using the first candidate page", async () => {
  let current: number | null = null;
  const base = createTestForgePort({ enabled: true });
  const candidates = vi.fn(async (_request: { input: Record<string, never> }) => ({ candidates: [{ ...milestone, isCurrent: current === 3 }], truncated: true }));
  const write = vi.fn(async (request: { input: { milestone: number | null } }) => { current = request.input.milestone; });
  show({ ...base, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, milestone: { current: null } } }), supportsPrMethod: () => true, getPrCapabilities: async () => ({ ...permissions, capabilities: { ...permissions.capabilities, milestone: true }, viewerPermissions: { ...permissions.viewerPermissions, milestone: true } }), getPrMilestoneCandidates: candidates, setPrMilestone: write } as unknown as typeof base);
  await page.getByLabelText("Change milestone").click();
  await expect.element(page.getByText(/more milestones exist/i)).toBeVisible();
  await page.getByText("Release 3", { exact: true }).click();
  await expect.poll(() => write.mock.calls.length).toBe(1);
  expect(write.mock.calls[0]?.[0]).toMatchObject({ input: { milestone: 3 }, threadId: "t-billing" });
  await expect.element(page.getByLabelText("Current milestone")).toBeVisible();
  await page.getByText("Clear milestone", { exact: true }).click();
  await expect.poll(() => write.mock.calls.length).toBe(2);
  expect(write.mock.calls[1]?.[0]).toMatchObject({ input: { milestone: null } });
  expect(candidates.mock.calls.every(([request]) => JSON.stringify(request.input) === "{}")).toBe(true);
});
it("does not replay a milestone change with an unknown outcome", async () => {
  const base = createTestForgePort({ enabled: true });
  let external: typeof milestone | null = null;
  const write = vi.fn(async () => { throw Object.assign(new Error("lost"), { code: "unknown_outcome" }); });
  show({ ...base, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, milestone: { current: external } } }), supportsPrMethod: () => true, getPrCapabilities: async () => ({ ...permissions, capabilities: { ...permissions.capabilities, milestone: true }, viewerPermissions: { ...permissions.viewerPermissions, milestone: true } }), getPrMilestoneCandidates: async () => ({ candidates: [{ ...milestone, isCurrent: false }], truncated: false }), setPrMilestone: write } as unknown as typeof base);
  await page.getByLabelText("Change milestone").click();
  await page.getByText("Release 3", { exact: true }).click();
  await expect.element(page.getByText(/milestone change may have applied/i)).toBeVisible();
  await userEvent.keyboard("{Escape}");
  external = milestone;
  await page.getByLabelText("Refresh pull request").click();
  await expect.element(page.getByText(/milestone change may have applied/i)).toBeVisible();
  await page.getByRole("button", { name: "I've checked the PR" }).click();
  await expect.poll(() => document.body.textContent?.includes("milestone change may have applied") ?? false).toBe(false);
  expect(write).toHaveBeenCalledTimes(1);
});
it("shows refreshed detail after a successful milestone change", async () => {
  const base = createTestForgePort({ enabled: true });
  let external: typeof milestone | null = null;
  let selected = false;
  show({ ...base, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, milestone: { current: external } } }), supportsPrMethod: () => true, getPrCapabilities: async () => ({ ...permissions, capabilities: { ...permissions.capabilities, milestone: true }, viewerPermissions: { ...permissions.viewerPermissions, milestone: true } }), getPrMilestoneCandidates: async () => ({ candidates: [{ ...milestone, isCurrent: selected }], truncated: false }), setPrMilestone: async () => { selected = true; } } as unknown as typeof base);
  await page.getByLabelText("Change milestone").click();
  await page.getByText("Release 3", { exact: true }).click();
  await expect.poll(() => document.querySelector('[data-pr-detail-milestone]')?.textContent).toContain("Release 3");
  await userEvent.keyboard("{Escape}");
  external = { ...milestone, number: 4, title: "Release 4" };
  await page.getByLabelText("Refresh pull request").click();
  await expect.poll(() => document.querySelector('[data-pr-detail-milestone]')?.textContent).toContain("Release 4");
});
it("keeps a pending milestone change through a detail refresh", async () => {
  const base = createTestForgePort({ enabled: true });
  let external: typeof milestone | null = null, finish: (() => void) | undefined;
  const other = { ...milestone, number: 4, title: "Release 4" };
  const candidates = async () => ({ candidates: [{ ...milestone, isCurrent: false }, { ...other, isCurrent: false }], truncated: false });
  const write = vi.fn().mockResolvedValueOnce(undefined).mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
  show({ ...base, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, milestone: { current: external } } }), supportsPrMethod: () => true, getPrCapabilities: async () => ({ ...permissions, capabilities: { ...permissions.capabilities, milestone: true }, viewerPermissions: { ...permissions.viewerPermissions, milestone: true } }), getPrMilestoneCandidates: candidates, setPrMilestone: write } as unknown as typeof base);
  await page.getByLabelText("Change milestone").click();
  await page.getByText("Release 3", { exact: true }).click();
  await expect.poll(() => document.querySelector('[data-pr-detail-milestone]')?.textContent).toContain("Release 3");
  await page.getByText("Release 4", { exact: true }).click();
  await expect.poll(() => Boolean(finish)).toBe(true);
  await userEvent.keyboard("{Escape}");
  external = { ...milestone, number: 5, title: "External release" };
  await page.getByLabelText("Refresh pull request").click();
  expect(document.querySelector('[data-pr-detail-milestone]')?.textContent).toContain("Release 3");
  expect(write).toHaveBeenCalledTimes(2);
  finish?.();
  await expect.poll(() => document.querySelector('[data-pr-detail-milestone]')?.textContent).toContain("Release 4");
});
it.each([false, true])("clears when detail is stale and the current milestone is %s closed", async (closed) => {
  const base = createTestForgePort({ enabled: true });
  const write = vi.fn(async (_input: { input: { milestone: number | null } }) => {});
  show({ ...base, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, milestone: { current: null } } }), supportsPrMethod: () => true, getPrCapabilities: async () => ({ ...permissions, capabilities: { ...permissions.capabilities, milestone: true }, viewerPermissions: { ...permissions.viewerPermissions, milestone: true } }), getPrMilestoneCandidates: async () => ({ candidates: [{ ...milestone, isCurrent: !closed }], truncated: false }), setPrMilestone: write } as unknown as typeof base);
  await page.getByLabelText("Change milestone").click();
  await expect.element(page.getByText("Clear milestone", { exact: true })).toBeVisible();
  if (!closed) await expect.poll(() => document.querySelector('[data-pr-detail-milestone]')?.textContent).toContain("Release 3");
  await page.getByText("Clear milestone", { exact: true }).click();
  await expect.poll(() => write.mock.calls.length).toBe(1);
  expect(write.mock.calls[0]?.[0]).toMatchObject({ input: { milestone: null } });
});
it("assigns and unassigns a person on the active PR", async () => {
  await page.viewport(1440, 900);
  let assigned = false;
  const candidates = vi.fn(async () => ({ candidates: [{ id: "alice-id", login: "alice", name: "Alice", avatarUrl: null, isAssigned: assigned }], truncated: false }));
  const write = vi.fn(async (request: { input: { assigned: boolean } }) => { assigned = request.input.assigned; });
  const allowed = { ...permissions, capabilities: { ...permissions.capabilities, assignees: true }, viewerPermissions: { ...permissions.viewerPermissions, assignees: true } };
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => allowed, getPrAssigneeCandidates: candidates, setPrAssignees: write } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Change assignees").click({ timeout: 3000 });
  await page.getByRole("option", { name: /Alice/ }).click();
  await expect.poll(() => write.mock.calls.length).toBe(1);
  expect(write.mock.calls[0]?.[0]).toMatchObject({ threadId: "t-billing", input: { assignees: ["alice-id"], assigned: true } });
  await expect.element(page.getByLabelText("Assigned")).toBeVisible();
  await page.getByRole("option", { name: /Alice/ }).click();
  await expect.poll(() => write.mock.calls.length).toBe(2);
  expect(write.mock.calls[1]?.[0]).toMatchObject({ input: { assignees: ["alice-id"], assigned: false } });
});
it("does not read assignees when the viewer lacks assignee permission", async () => {
  const candidates = vi.fn(async () => ({ candidates: [], truncated: false }));
  const denied = { ...permissions, capabilities: { ...permissions.capabilities, assignees: true }, viewerPermissions: { ...permissions.viewerPermissions, assignees: false, labels: true } };
  const base = createTestForgePort({ enabled: true });
  show({ ...base, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, assignees: [{ login: "sam", name: "Sam", avatarUrl: null }] } }), supportsPrMethod: () => true, getPrCapabilities: async () => denied, getPrAssigneeCandidates: candidates, setPrAssignees: vi.fn(async () => {}) } as unknown as typeof base);
  await expect.element(page.getByLabelText("Change assignees")).toHaveAttribute("aria-disabled", "true");
  await expect.element(page.getByText("Sam", { exact: true })).toBeVisible();
  expect(candidates).not.toHaveBeenCalled();
});
it("keeps detail assignees visible when the candidate read fails", async () => {
  const allowed = { ...permissions, capabilities: { ...permissions.capabilities, assignees: true }, viewerPermissions: { ...permissions.viewerPermissions, assignees: true } };
  const base = createTestForgePort({ enabled: true });
  show({ ...base, getPullRequest: async () => ({ summary: PR_OPEN, detail: { ...PR_DETAIL, assignees: [{ login: "sam", name: "Sam", avatarUrl: null }] } }), supportsPrMethod: () => true, getPrCapabilities: async () => allowed, getPrAssigneeCandidates: async () => { throw new Error("Candidates unavailable"); }, setPrAssignees: vi.fn(async () => {}) } as unknown as typeof base);
  await expect.element(page.getByText("Candidates unavailable", { exact: false })).toBeVisible();
  await expect.element(page.getByText("Sam", { exact: true })).toBeVisible();
});
it("searches the host when the assignee list is truncated", async () => {
  const candidates = vi.fn(async (request: { input: { query?: string } }) => request.input.query
    ? { candidates: [{ id: "bob", login: "bob", name: "Bob", avatarUrl: null, isAssigned: false }], truncated: false }
    : { candidates: [{ id: "alice", login: "alice", name: "Alice", avatarUrl: null, isAssigned: false }], truncated: true });
  const allowed = { ...permissions, capabilities: { ...permissions.capabilities, assignees: true }, viewerPermissions: { ...permissions.viewerPermissions, assignees: true } };
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => allowed, getPrAssigneeCandidates: candidates, setPrAssignees: vi.fn(async () => {}) } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Change assignees").click();
  await expect.element(page.getByRole("option", { name: /Alice/ })).toBeVisible();
  await page.getByLabelText("Search assignees").fill("bob");
  await expect.element(page.getByRole("option", { name: /Bob/ })).toBeVisible();
  expect(candidates.mock.calls.some(([request]) => request.input.query === "bob")).toBe(true);
});
it("does not retry an assignment with an unknown outcome", async () => {
  const candidates = vi.fn(async () => ({ candidates: [{ id: "alice", login: "alice", name: "Alice", avatarUrl: null, isAssigned: false }], truncated: false }));
  const write = vi.fn(async () => { throw Object.assign(new Error("lost"), { code: "unknown_outcome" }); });
  const allowed = { ...permissions, capabilities: { ...permissions.capabilities, assignees: true }, viewerPermissions: { ...permissions.viewerPermissions, assignees: true } };
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => allowed, getPrAssigneeCandidates: candidates, setPrAssignees: write } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Change assignees").click();
  await page.getByRole("option", { name: /Alice/ }).click();
  await expect.element(page.getByText(/assignment may have applied/i)).toBeVisible();
  expect(write).toHaveBeenCalledTimes(1);
  await userEvent.keyboard("{Escape}");
  await page.getByRole("button", { name: "I've checked the PR" }).click();
  await expect.poll(() => document.body.textContent?.includes("This assignment may have applied") ?? false).toBe(false);
  expect(write).toHaveBeenCalledTimes(1);
});
it("loads reviewers and requests a review on the active PR", async () => {
  await page.viewport(1440, 900);
  let requested = false;
  const candidates = vi.fn(async () => ({ candidates: [{ id: "alice", kind: "user", login: "alice", name: "Alice", avatarUrl: null, isRequested: requested }], truncated: true }));
  const request = vi.fn(async (input: { input: { requested: boolean } }) => { requested = input.input.requested; });
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, getPrReviewerCandidates: candidates, requestPrReviewers: request } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Request a review").click({ timeout: 3000 });
  await expect.element(page.getByText(/Search to find them/)).toBeVisible();
  await page.getByRole("option", { name: /Alice/ }).click();
  await expect.poll(() => request.mock.calls.length).toBe(1);
  expect(request.mock.calls[0]?.[0]).toMatchObject({ threadId: "t-billing", input: { reviewers: [{ id: "alice", kind: "user" }], requested: true } });
  await expect.element(page.getByLabelText("Already asked")).toBeVisible();
  await page.getByRole("option", { name: /Alice/ }).click();
  await expect.poll(() => request.mock.calls.length).toBe(2);
  expect(request.mock.calls[1]?.[0]).toMatchObject({ input: { reviewers: [{ id: "alice", kind: "user" }], requested: false } });
});
it("shows each label toggle immediately and serializes both writes", async () => {
  await page.viewport(1440, 900);
  let finish: (() => void) | undefined;
  let hostApplied = false;
  const labels = vi.fn(async () => ({ candidates: [{ name: "bug", color: "ff0000", description: null, isApplied: hostApplied }], truncated: false }));
  const write = vi.fn().mockImplementationOnce(() => new Promise<void>((resolve) => { finish = () => { hostApplied = true; resolve(); }; })).mockImplementation(async () => { hostApplied = false; });
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, getPrLabelCandidates: labels, setPrLabels: write } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Change labels").click({ timeout: 3000 });
  await page.getByRole("option", { name: /bug/ }).click();
  await expect.element(page.getByLabelText("Applied")).toBeVisible();
  await page.getByRole("option", { name: /bug/ }).click();
  expect(document.querySelector('[aria-label="Applied"]')).toBeNull();
  expect(write).toHaveBeenCalledTimes(1);
  const readsBefore = labels.mock.calls.length;
  finish?.();
  await expect.poll(() => write.mock.calls.length).toBe(2);
  await expect.poll(() => labels.mock.calls.length).toBeGreaterThan(readsBefore + 1);
  expect(document.querySelector('[aria-label="Applied"]')).toBeNull();
  expect(write.mock.calls[0]?.[0]).toMatchObject({ input: { labels: ["bug"], applied: true } });
  expect(write.mock.calls[1]?.[0]).toMatchObject({ input: { labels: ["bug"], applied: false } });
  expect(write.mock.calls[0]?.[1]).not.toBe(write.mock.calls[1]?.[1]);
});

it.each([true, false])("only searches a truncated reviewer list when search capability is %s", async (searchable) => {
  await page.viewport(1440, 900);
  const candidates = vi.fn(async (input: { input: { query?: string } }) => input.input.query
    ? { candidates: [{ id: "bob", kind: "user", login: "bob", name: "Bob", avatarUrl: null, isRequested: false }], truncated: true }
    : { candidates: [{ id: "alice", kind: "user", login: "alice", name: "Alice", avatarUrl: null, isRequested: false }], truncated: true });
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => ({ ...permissions, capabilities: { ...permissions.capabilities, reviewers: { ...permissions.capabilities.reviewers, searchCandidates: searchable } } }), getPrReviewerCandidates: candidates, requestPrReviewers: vi.fn(async () => {}) } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Request a review").click();
  await expect.element(page.getByRole("option", { name: /Alice/ })).toBeVisible();
  await page.getByLabelText("Search people with access").fill("bob");
  if (searchable) {
    await expect.element(page.getByRole("option", { name: /Bob/ })).toBeVisible();
    await expect.element(page.getByText(/Keep typing to narrow it down/)).toBeVisible();
    expect(candidates.mock.calls.some(([input]) => input.input.query === "bob")).toBe(true);
  } else {
    await expect.element(page.getByText(/Nobody with access matches that/)).toBeVisible();
    expect(candidates.mock.calls.every(([input]) => !input.input.query)).toBe(true);
  }
});

it("does not leak a late reviewer candidate response into another PR", async () => {
  await page.viewport(1440, 900);
  const other = { ...PR_OPEN, number: 7713, title: "Other PR", url: "https://github.com/goat-si/goat/pull/7713" };
  let finish: ((value: { candidates: Array<{ id: string; kind: "user"; login: string; name: string; avatarUrl: null; isRequested: boolean }>; truncated: boolean }) => void) | undefined;
  const get = vi.fn(async (input: { pullRequest: { number: number } }) => input.pullRequest.number === PR_OPEN.number
    ? new Promise((resolve) => { finish = resolve; })
    : { candidates: [{ id: "bob", kind: "user" as const, login: "bob", name: "Bob", avatarUrl: null, isRequested: false }], truncated: false });
  const base = createTestForgePort({ enabled: true });
  show({ ...base, getPullRequest: async ({ pullRequest }: Parameters<typeof base.getPullRequest>[0]) => { const summary = pullRequest.number === other.number ? other : PR_OPEN; return { summary, detail: { ...PR_DETAIL, summary } }; }, supportsPrMethod: () => true, getPrCapabilities: async () => permissions, getPrReviewerCandidates: get, requestPrReviewers: vi.fn(async () => {}) } as unknown as typeof base);
  await page.getByLabelText("Request a review").click();
  await expect.poll(() => Boolean(finish)).toBe(true);
  useRightPanelStore.getState().openPullRequest(scope, { projectId: "forge", host: other.host, repository: other.repository, number: other.number, url: other.url });
  await expect.element(page.getByText("Other PR")).toBeVisible();
  await page.getByLabelText("Request a review").click();
  await expect.element(page.getByRole("option", { name: /Bob/ })).toBeVisible();
  finish?.({ candidates: [{ id: "alice", kind: "user", login: "alice", name: "Alice", avatarUrl: null, isRequested: false }], truncated: false });
  await expect.element(page.getByRole("option", { name: /Bob/ })).toBeVisible();
  expect(document.body.textContent).not.toContain("Alice (@alice)");
});

it("keeps an unknown label result uncertain and never sends later queued changes", async () => {
  await page.viewport(1440, 900);
  const other = { ...PR_OPEN, number: 7713, title: "Other label PR", url: "https://github.com/goat-si/goat/pull/7713" };
  let reject: (() => void) | undefined;
  const labels = vi.fn(async () => ({ candidates: [{ name: "bug", color: null, description: null, isApplied: false }], truncated: true }));
  const write = vi.fn(() => new Promise<void>((_resolve, fail) => { reject = () => fail(Object.assign(new Error("lost"), { code: "unknown_outcome" })); }));
  const base = createTestForgePort({ enabled: true });
  show({ ...base, getPullRequest: async ({ pullRequest }: Parameters<typeof base.getPullRequest>[0]) => { const summary = pullRequest.number === other.number ? other : PR_OPEN; return { summary, detail: { ...PR_DETAIL, summary } }; }, supportsPrMethod: () => true, getPrCapabilities: async () => permissions, getPrLabelCandidates: labels, setPrLabels: write } as unknown as typeof base);
  await page.getByLabelText("Change labels").click();
  await expect.element(page.getByText(/more labels than are listed/i)).toBeVisible();
  await page.getByRole("option", { name: /bug/ }).click();
  await page.getByRole("option", { name: /bug/ }).click();
  expect(write).toHaveBeenCalledTimes(1);
  useRightPanelStore.getState().openPullRequest(scope, { projectId: "forge", host: other.host, repository: other.repository, number: other.number, url: other.url });
  await expect.element(page.getByText("Other label PR")).toBeVisible();
  reject?.();
  await page.getByRole("tab", { name: "#7712" }).click();
  await expect.element(page.getByText(/may have applied.*later queued changes were not sent/i)).toBeVisible();
  await page.getByLabelText("Change labels").click();
  await expect.element(page.getByText("Outcome uncertain")).toBeVisible();
  await expect.poll(() => labels.mock.calls.length).toBeGreaterThan(1);
  expect(write).toHaveBeenCalledTimes(1);
  await userEvent.keyboard("{Escape}");
  await page.getByRole("button", { name: "I've checked the PR" }).click();
  await expect.poll(() => document.body.textContent?.includes("This label change may have applied") ?? false).toBe(false);
  expect(write).toHaveBeenCalledTimes(1);
});

it("does not read candidates when the viewer lacks reviewer and label permissions", async () => {
  await page.viewport(1440, 900);
  const reviewers = vi.fn(async () => ({ candidates: [], truncated: false })), labels = vi.fn(async () => ({ candidates: [], truncated: false }));
  const denied = { ...permissions, viewerPermissions: { ...permissions.viewerPermissions, requestReviewers: false, labels: false } };
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => denied, getPrReviewerCandidates: reviewers, getPrLabelCandidates: labels, requestPrReviewers: vi.fn(async () => {}), setPrLabels: vi.fn(async () => {}) } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByLabelText("Request a review")).toHaveAttribute("aria-disabled", "true");
  await expect.element(page.getByLabelText("Change labels")).toHaveAttribute("aria-disabled", "true");
  expect(reviewers).not.toHaveBeenCalled(); expect(labels).not.toHaveBeenCalled();
});

it("filters label candidates locally and toggles a matching label", async () => {
  await page.viewport(1440, 900);
  const labels = vi.fn(async () => ({ candidates: [{ name: "bug", color: null, description: null, isApplied: false }, { name: "urgent", color: "ff4400", description: "Needs attention", isApplied: false }], truncated: false }));
  const write = vi.fn<(input: { input: Record<string, unknown> }) => Promise<void>>(async () => {});
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, getPrLabelCandidates: labels, setPrLabels: write } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Change labels").click();
  await page.getByLabelText("Search labels").fill("attention");
  await expect.element(page.getByRole("option", { name: /urgent/ })).toBeVisible();
  expect(document.body.textContent).not.toContain("bug");
  await page.getByRole("option", { name: /urgent/ }).click();
  await expect.poll(() => write.mock.calls.length).toBe(1);
  expect(write.mock.calls[0]?.[0]).toMatchObject({ input: { labels: ["urgent"], applied: true } });
});

it("shows a refused label change and assigns a new id to an explicit retry", async () => {
  await page.viewport(1440, 900);
  let hostApplied = false;
  const labels = vi.fn(async () => ({ candidates: [{ name: "bug", color: null, description: null, isApplied: hostApplied }], truncated: false }));
  const write = vi.fn().mockRejectedValueOnce(Object.assign(new Error("Label refused"), { code: "failed_precondition", reason: "denied" })).mockImplementation(async () => { hostApplied = true; });
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, getPrLabelCandidates: labels, setPrLabels: write } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Change labels").click();
  await page.getByRole("option", { name: /bug/ }).click();
  await expect.element(page.getByText(/Label refused.*denied/)).toBeVisible();
  expect(document.querySelector('[aria-label="Applied"]')).toBeNull();
  await page.getByRole("option", { name: /bug/ }).click();
  await expect.poll(() => write.mock.calls.length).toBe(2);
  expect(write.mock.calls[0]?.[1]).not.toBe(write.mock.calls[1]?.[1]);
  await expect.element(page.getByLabelText("Applied")).toBeVisible();
});

it("marks an unsupported owner unavailable without retrying label reads or writes", async () => {
  await page.viewport(1440, 900);
  const labels = vi.fn(async () => ({ candidates: [{ name: "bug", color: null, description: null, isApplied: false }], truncated: false }));
  const write = vi.fn(async () => { throw Object.assign(new Error("Pull request actions unavailable on Peer."), { reason: "owner_unavailable" }); });
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, getPrLabelCandidates: labels, setPrLabels: write } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Change labels").click();
  await expect.element(page.getByRole("option", { name: /bug/ })).toBeVisible();
  const reads = labels.mock.calls.length;
  await page.getByRole("option", { name: /bug/ }).click();
  await expect.element(page.getByText("Pull request actions unavailable on Peer.")).toBeVisible();
  expect(write).toHaveBeenCalledTimes(1);
  expect(labels.mock.calls.length).toBe(reads);
  await expect.element(page.getByLabelText("Change labels")).toHaveAttribute("aria-disabled", "true");
});

it("retains a changed label when the refreshed candidate page is truncated", async () => {
  await page.viewport(1440, 900);
  let changed = false;
  const labels = vi.fn(async () => ({ candidates: changed ? [] : [{ name: "bug", color: null, description: null, isApplied: false }], truncated: true }));
  const write = vi.fn(async () => { changed = true; });
  show({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, getPrLabelCandidates: labels, setPrLabels: write } as ReturnType<typeof createTestForgePort>);
  await page.getByLabelText("Change labels").click();
  await page.getByRole("option", { name: /bug/ }).click();
  await expect.poll(() => write.mock.calls.length).toBe(1);
  await expect.poll(() => labels.mock.calls.length).toBeGreaterThan(2);
  await expect.element(page.getByRole("option", { name: /bug/ })).toBeVisible();
  await expect.element(page.getByText(/host did not list.*check the PR/i)).toBeVisible();
});
