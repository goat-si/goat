import { createRoot } from "react-dom/client";
import { useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { updateClientSettings } from "../hooks/useSettings.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { HostClient } from "../host/client.ts";
import { memoryStorage } from "../host/outbox.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import { createHostForgePort, installForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_DETAIL } from "./forgeUi.fixtures.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";
import { toastManager } from "../components/ui/toast";

const revision = { baseSha: "base123", headSha: "head123" };
const patch = (path: string, line: string) => `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1 +1 @@\n-old\n+${line}\n`;
let cleanup = () => {};
const NativeIntersectionObserver = window.IntersectionObserver;
beforeEach(async () => {
  await updateClientSettings({ diffLayout: "stacked", wordWrap: false, diffFilesCollapsed: false });
  window.localStorage.clear();
  class ManualPageObserver extends NativeIntersectionObserver {
    override observe(target: Element) { if (!target.hasAttribute("data-pr-diff-page-sentinel")) super.observe(target); }
  }
  vi.stubGlobal("IntersectionObserver", ManualPageObserver);
});
afterEach(() => { cleanup(); installForgePort(null); vi.unstubAllGlobals(); });
function mount(port: ReturnType<typeof createTestForgePort>) {
  installForgePort(port);
  const el = document.createElement("div"); el.style.cssText = "width:1000px;height:800px;display:flex"; document.body.append(el);
  const root = createRoot(el);
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="code" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
}
function mountWithTabs(port: ReturnType<typeof createTestForgePort>) {
  installForgePort(port);
  const el = document.createElement("div"); el.style.cssText = "width:1000px;height:800px;display:flex"; document.body.append(el);
  const root = createRoot(el);
  function Surface() {
    const [tab, setTab] = useState<"summary" | "timeline" | "code">("code");
    return <V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab={tab} visible onChangeDetailTab={(value) => { if (value === "summary" || value === "timeline" || value === "code") setTab(value as "summary" | "timeline" | "code"); }} onBackToList={() => {}} /></V1Boundary>;
  }
  root.render(<Surface />); cleanup = () => { root.unmount(); el.remove(); };
}
it("keeps a viewed write locked when leaving and returning to Code", async () => {
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, viewedFiles: "host" as const, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false }, accountId: "42" };
  let finish: () => void = () => {};
  const setPrFileViewed = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
  mountWithTabs({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: patch("src/a.ts", "first"), truncated: false, nextCursor: null, revision }), getPullRequestViewedFiles: async () => ({ files: [{ path: "src/a.ts", state: "unviewed" as const }], truncated: false }), setPrFileViewed } as ReturnType<typeof createTestForgePort>);
  await page.getByRole("checkbox", { name: "Viewed src/a.ts" }).click();
  await page.getByRole("tab", { name: "Summary" }).click();
  await page.getByRole("tab", { name: "Code" }).click();
  await expect.element(page.getByRole("checkbox", { name: "Viewed src/a.ts" })).toBeDisabled();
  expect(setPrFileViewed).toHaveBeenCalledTimes(1); finish();
});
it("keeps unknown writes locked until a later viewed read succeeds", async () => {
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, viewedFiles: "host" as const, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false }, accountId: "42" };
  let rejectWrite: (error: Error) => void = () => {}, finishRead: (value: { files: { path: string; state: "unviewed" }[]; truncated: boolean }) => void = () => {};
  let readCount = 0;
  const getPullRequestViewedFiles = vi.fn(() => { readCount++; return readCount < 3 ? Promise.resolve({ files: [{ path: "src/a.ts", state: "unviewed" as const }], truncated: false }) : new Promise<{ files: { path: string; state: "unviewed" }[]; truncated: boolean }>((resolve) => { finishRead = resolve; }); });
  const setPrFileViewed = vi.fn(() => new Promise<void>((_resolve, reject) => { rejectWrite = reject; }));
  mountWithTabs({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: patch("src/a.ts", "first"), truncated: false, nextCursor: null, revision }), getPullRequestViewedFiles, setPrFileViewed } as ReturnType<typeof createTestForgePort>);
  await page.getByRole("checkbox", { name: "Viewed src/a.ts" }).click();
  await page.getByRole("button", { name: "Refresh pull request" }).click();
  await expect.poll(() => readCount).toBeGreaterThanOrEqual(2);
  rejectWrite(Object.assign(new Error("lost reply"), { code: "unknown_outcome" }));
  await expect.poll(() => readCount).toBeGreaterThanOrEqual(3);
  await expect.element(page.getByRole("checkbox", { name: "Viewed src/a.ts" })).toBeDisabled();
  finishRead({ files: [{ path: "src/a.ts", state: "unviewed" }], truncated: false });
  await expect.element(page.getByRole("checkbox", { name: "Viewed src/a.ts" })).toBeEnabled();
});
it("shows viewed and changed-since-viewed files with their count", async () => {
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, viewedFiles: "host" as const, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false } };
  const getPullRequestViewedFiles = vi.fn(async () => ({ files: [{ path: "src/a.ts", state: "viewed" as const }, { path: "src/b.ts", state: "dismissed" as const }], truncated: false }));
  mount({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: patch("src/a.ts", "first") + patch("src/b.ts", "second"), truncated: false, nextCursor: null, revision }), getPullRequestViewedFiles } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText(/1 \/ 2 viewed/)).toBeVisible();
  await expect.element(page.getByText("Changed since viewed")).toBeVisible();
  await expect.element(page.getByRole("checkbox", { name: "Viewed src/a.ts" })).toBeChecked();
  await expect.element(page.getByRole("checkbox", { name: "Viewed src/b.ts" })).not.toBeChecked();
  await expect.element(page.getByText("second")).toBeVisible();
  const shown = [...document.querySelectorAll("diffs-container")].map((node) => node.shadowRoot?.textContent ?? "").join(" ");
  expect(shown).not.toContain("first");
  expect(getPullRequestViewedFiles).toHaveBeenCalled();
});
it("does not read viewed files when the provider does not offer host state", async () => {
  const getPullRequestViewedFiles = vi.fn();
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: patch("src/a.ts", "first"), truncated: false, nextCursor: null, revision }), getPullRequestViewedFiles } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText("first")).toBeVisible();
  expect(getPullRequestViewedFiles).not.toHaveBeenCalled();
});
it("hides viewed state on an older host without the method", async () => {
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, viewedFiles: "host" as const, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false } };
  const getPullRequestViewedFiles = vi.fn(async () => { throw new Error("not supported"); });
  mount({ ...createTestForgePort({ enabled: true }), supportsPrMethod: (method) => method === "pull_request_capabilities", getPrCapabilities: async () => permissions, supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: patch("src/a.ts", "first"), truncated: false, nextCursor: null, revision }), getPullRequestViewedFiles } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText("first")).toBeVisible();
  await expect.poll(() => getPullRequestViewedFiles.mock.calls.length).toBe(0);
  expect(document.body.textContent).not.toContain("Could not load viewed states");
});
it("optimistically marks a file viewed and rolls back after a failed write", async () => {
  const toast = vi.spyOn(toastManager, "add");
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, viewedFiles: "host" as const, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false } };
  let rejectWrite: (reason: Error) => void = () => {};
  const setPrFileViewed = vi.fn(() => new Promise<void>((_resolve, reject) => { rejectWrite = reject; }));
  mount({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: patch("src/a.ts", "first"), truncated: false, nextCursor: null, revision }), getPullRequestViewedFiles: async () => ({ files: [{ path: "src/a.ts", state: "unviewed" as const }], truncated: false }), setPrFileViewed } as ReturnType<typeof createTestForgePort>);
  const checkbox = page.getByRole("checkbox", { name: "Viewed src/a.ts" });
  await checkbox.click();
  await expect.element(checkbox).toBeChecked();
  rejectWrite(new Error("write failed"));
  await expect.element(checkbox).not.toBeChecked();
  expect(setPrFileViewed).toHaveBeenCalledTimes(1);
  expect(toast).toHaveBeenCalledWith(expect.objectContaining({ type: "error" }));
  toast.mockRestore();
});
it("warns when a viewed write has an unknown outcome", async () => {
  const toast = vi.spyOn(toastManager, "add");
  const permissions = { capabilities: { diff: true, comment: false, actions: [], mergeMethods: [], search: false, viewedFiles: "host" as const, review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } }, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false } };
  const setPrFileViewed = vi.fn(async () => { throw Object.assign(new Error("lost reply"), { code: "unknown_outcome" }); });
  mount({ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true, getPrCapabilities: async () => permissions, supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: patch("src/a.ts", "first"), truncated: false, nextCursor: null, revision }), getPullRequestViewedFiles: async () => ({ files: [{ path: "src/a.ts", state: "unviewed" as const }], truncated: false }), setPrFileViewed } as ReturnType<typeof createTestForgePort>);
  await page.getByRole("checkbox", { name: "Viewed src/a.ts" }).click();
  await expect.poll(() => toast.mock.calls.length).toBeGreaterThan(0);
  expect(toast).toHaveBeenCalledWith(expect.objectContaining({ type: "error", title: expect.stringMatching(/may have/i) }));
  expect(setPrFileViewed).toHaveBeenCalledTimes(1);
  await expect.element(page.getByRole("checkbox", { name: "Viewed src/a.ts" })).toBeEnabled();
  toast.mockRestore();
});
it("renders paged PR diffs and switches to a commit", async () => {
  const getPullRequestTimeline = vi.fn(async () => ({ comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [{ oid: "abc12345", messageHeadline: "One commit", committedDate: "2026-01-01T00:00:00Z" }] }));
  const getPullRequestDiff = vi.fn(async (input: { cursor?: string; commit?: string }) => input.commit ? { patch: patch("src/commit.ts", "commit change"), truncated: false, nextCursor: null, revision } : input.cursor ? { patch: patch("src/b.ts", "second change"), truncated: false, nextCursor: null, revision } : { patch: patch("src/a.ts", "first change"), truncated: false, nextCursor: "page2", revision });
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline, supportsPullRequestDiff: () => true, getPullRequestDiff } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText("a.ts").first()).toBeVisible();
  await expect.element(page.getByText("first change")).toBeVisible();
  await page.getByRole("button", { name: "Hide file tree" }).click();
  await page.getByRole("button", { name: "Load more files" }).click();
  await expect.element(page.getByText("second change")).toBeVisible();
  expect(getPullRequestDiff).toHaveBeenCalledWith(expect.objectContaining({ cursor: "page2", revision }));
  await expect.element(page.getByRole("button", { name: "Show file tree" })).toBeVisible();
  await page.getByRole("button", { name: "Show file tree" }).click();
  await expect.element(page.getByRole("treeitem", { name: /^b\.ts(?:,|$)/ })).toBeVisible();
  await page.getByRole("button", { name: "Split diff view" }).click();
  await page.getByRole("button", { name: /Diff scope: All commits/ }).click();
  await page.getByRole("menuitemradio", { name: /One commit/ }).click();
  await expect.element(page.getByRole("treeitem", { name: /^commit\.ts(?:,|$)/ })).toBeVisible();
  await expect.element(page.getByText("commit change")).toBeVisible();
  expect(getPullRequestDiff).toHaveBeenCalledWith(expect.objectContaining({ commit: "abc12345" }));
});
it("keeps the summary without diff capability", async () => {
  const getPullRequestDiff = vi.fn();
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => false, getPullRequestDiff } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText("8 changed file(s)")).toBeVisible();
  expect(getPullRequestDiff).not.toHaveBeenCalled();
});
it("offers a revision-scoped read for a withheld file", async () => {
  const getPullRequestDiff = vi.fn(async (input: { path?: string }) => input.path
    ? { patch: patch("src/large.ts", "loaded change"), truncated: false, nextCursor: null }
    : { patch: "diff --git a/src/large.ts b/src/large.ts\n--- a/src/large.ts\n+++ b/src/large.ts\n", truncated: true, nextCursor: null, revision, withheldFilesReadable: true, omittedFileStats: [{ path: "src/large.ts", additions: 1, deletions: 1 }] });
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText("This file’s diff is too large to display.")).toBeVisible();
  await page.getByRole("button", { name: "Load file diff" }).click();
  await expect.element(page.getByText("loaded change")).toBeVisible();
  expect(getPullRequestDiff).toHaveBeenCalledWith(expect.objectContaining({ path: "src/large.ts", revision }));
});

it("sends the selected commit through a real host client frame", async () => {
  const sent: ClientFrame[] = [];
  let onFrame: ((frame: HostFrame) => void) | undefined;
  let onState: ((state: ConnectionState) => void) | undefined;
  const transport: Transport = {
    onFrame(cb) { onFrame = cb; return () => { onFrame = undefined; }; },
    onState(cb) { onState = cb; return () => { onState = undefined; }; },
    close() {},
    send(frame) {
      sent.push(frame);
      queueMicrotask(() => {
        if (frame.type === "subscribe_host_status") onFrame?.({ type: "host_status", subId: frame.subId, forge: true, pullRequestMethods: ["pull_request_diff", "pull_request_timeline"] } as unknown as HostFrame);
        if (frame.type === "pull_request_get") onFrame?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDetail: PR_DETAIL } });
        if (frame.type === "pull_request_timeline") onFrame?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestTimeline: { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [{ oid: "abc12345", messageHeadline: "One commit", committedDate: "2026-01-01T00:00:00Z" }] } } });
        if (frame.type === "pull_request_diff") onFrame?.({ type: "command_result", reqId: frame.reqId, ok: true, value: { pullRequestDiff: { patch: patch(frame.commit ? "src/commit.ts" : frame.cursor ? "src/b.ts" : "src/a.ts", frame.commit ? "commit change" : frame.cursor ? "second change" : "first change"), truncated: false, nextCursor: !frame.commit && !frame.cursor ? "page2" : null, revision } } });
      });
    },
  } as Omit<Transport, "state"> as Transport;
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
  onState?.("open");
  mount(createHostForgePort(client));
  await page.getByRole("button", { name: "Load more files" }).click();
  await expect.element(page.getByRole("treeitem", { name: /^b\.ts(?:,|$)/ })).toBeVisible();
  expect(sent.some((frame) => frame.type === "pull_request_diff" && frame.cursor === "page2" && frame.revision?.headSha === revision.headSha)).toBe(true);
  await page.getByRole("button", { name: /Diff scope: All commits/ }).click();
  await page.getByRole("menuitemradio", { name: /One commit/ }).click();
  await expect.element(page.getByRole("treeitem", { name: /^commit\.ts(?:,|$)/ })).toBeVisible();
  expect(sent.some((frame) => frame.type === "pull_request_diff" && frame.commit === "abc12345" && frame.threadId === "t1")).toBe(true);
});
it("expands unchanged context using PR file contents", async () => {
  const lines = Array.from({ length: 40 }, (_, i) => `context-line-${i + 1}`);
  const changed = lines.map((line, i) => i === 29 ? "context-line-30-changed" : line);
  const partialPatch = ["diff --git a/src/a.ts b/src/a.ts", "index 1111111..2222222 100644", "--- a/src/a.ts", "+++ b/src/a.ts", "@@ -27,7 +27,7 @@", " context-line-27", " context-line-28", " context-line-29", "-context-line-30", "+context-line-30-changed", " context-line-31", " context-line-32", " context-line-33", ""].join("\n");
  const getPullRequestDiff = vi.fn(async () => ({ patch: partialPatch, truncated: false, nextCursor: null, revision }));
  const getPullRequestDiffFileContents = vi.fn(async () => ({ oldContents: `${lines.join("\n")}\n`, newContents: `${changed.join("\n")}\n` }));
  const getPullRequestTimeline = vi.fn(async () => ({ comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [{ oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", messageHeadline: "One commit", committedDate: "2026-01-01T00:00:00Z" }] }));
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline, supportsPullRequestDiff: () => true, supportsPullRequestDiffFileContents: () => true, getPullRequestDiff, getPullRequestDiffFileContents } as ReturnType<typeof createTestForgePort>);
  await page.getByRole("button", { name: /Diff scope: All commits/ }).click();
  await page.getByRole("menuitemradio", { name: /One commit/ }).click();
  const shown = () => [...document.querySelectorAll("diffs-container")].map((container) => container.shadowRoot?.textContent ?? "").join(" ");
  await expect.poll(shown).toContain("context-line-30-changed");
  const expand = () => [...document.querySelectorAll("diffs-container")].map((container) => container.shadowRoot?.querySelector<HTMLButtonElement>("[data-expand-button]")).find(Boolean);
  await expect.poll(() => Boolean(expand())).toBe(true);
  expand()?.click();
  await expect.poll(() => getPullRequestDiffFileContents.mock.calls.length).toBeGreaterThan(0);
  expect(getPullRequestDiffFileContents).toHaveBeenCalledWith(expect.objectContaining({ commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }));
  await expect.poll(shown).toContain("context-line-20");
});
it("does not mix aggregate pages when the host omits the revision", async () => {
  const getPullRequestDiff = vi.fn(async () => ({ patch: patch("src/a.ts", "first change"), truncated: false, nextCursor: "page2" }));
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText(/The host did not provide a diff revision; remaining files cannot be loaded safely\./)).toBeVisible();
  expect(getPullRequestDiff).toHaveBeenCalledTimes(1);
  expect(document.body.textContent).not.toContain("Load more files");
});

it("never expands aggregate context from a later revision with identical hunk and line count", async () => {
  const lines = Array.from({ length: 40 }, (_, i) => `context-line-${i + 1}`);
  const laterOld = lines.map((line, i) => i === 19 ? "context-line-20-newer" : line);
  const laterNew = laterOld.map((line, i) => i === 29 ? "context-line-30-changed" : line);
  const partialPatch = ["diff --git a/src/a.ts b/src/a.ts", "index 1111111..2222222 100644", "--- a/src/a.ts", "+++ b/src/a.ts", "@@ -27,7 +27,7 @@", " context-line-27", " context-line-28", " context-line-29", "-context-line-30", "+context-line-30-changed", " context-line-31", " context-line-32", " context-line-33", ""].join("\n");
  const getPullRequestDiff = vi.fn(async () => ({ patch: partialPatch, truncated: false, nextCursor: null, revision }));
  const getPullRequestDiffFileContents = vi.fn(async () => ({ oldContents: `${laterOld.join("\n")}\n`, newContents: `${laterNew.join("\n")}\n` }));
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, supportsPullRequestDiffFileContents: () => true, getPullRequestDiff, getPullRequestDiffFileContents } as ReturnType<typeof createTestForgePort>);
  const shown = () => [...document.querySelectorAll("diffs-container")].map((node) => node.shadowRoot?.textContent ?? "").join(" ");
  const expand = () => [...document.querySelectorAll("diffs-container")].map((node) => node.shadowRoot?.querySelector<HTMLButtonElement>("[data-expand-button]")).find(Boolean);
  await expect.poll(shown).toContain("context-line-30-changed");
  const unsafe = expand();
  if (unsafe) {
    unsafe.click();
    await expect.poll(() => getPullRequestDiffFileContents.mock.calls.length).toBeGreaterThan(0);
    await expect.poll(shown).toContain("context-line-20-newer");
  }
  expect(unsafe).toBeUndefined();
  expect(shown()).not.toContain("context-line-20-newer");
  expect(getPullRequestDiffFileContents).not.toHaveBeenCalled();
  await expect.element(page.getByText("Unchanged context is unavailable for the complete pull request diff.")).toBeVisible();
});
