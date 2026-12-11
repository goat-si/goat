import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../V1Boundary.tsx";
import { V1PullRequestCode } from "./V1PullRequestCode.tsx";
import { createTestForgePort } from "./forgeUi.fixtures.ts";
import type { PullRequestMergeProof } from "@goat2/contracts-rs";

let cleanup = () => {};
afterEach(() => cleanup());
const proof: PullRequestMergeProof = { verdict: "block", findings: [{ rule: "conflict-marker", category: "conflictMarker", severity: "block", path: "src/example.ts", line: 3, excerpt: "marker" }], filesScanned: 1, addedLinesScanned: 1, complete: true, findingsTruncated: false };
function mount(mergeProof?: PullRequestMergeProof) {
  const getPullRequestDiff = vi.fn(async () => ({ patch: "", truncated: false, nextCursor: null, ...(mergeProof ? { mergeProof } : {}) }));
  const port = { ...createTestForgePort({ enabled: true }), getPullRequestDiff };
  const el = document.createElement("div"); document.body.append(el);
  const root = createRoot(el);
  root.render(<V1Boundary><V1PullRequestCode port={port} cwd="repo" reference={{ host: "example.test", repository: "team/project", number: 1 }} threadId={null} version={0} refreshTick={0} initialCommit={null} onSelectedCommitChange={() => {}} viewedEnabled={false} viewedState={{ viewed: null, viewedError: false, viewedPending: false, toggle: async () => {} }} localViewedKey={null} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
  return getPullRequestDiff;
}
it("shows hazard severity, count and files in expandable details", async () => {
  const read = mount(proof);
  await expect.element(page.getByText("1 hazard found")).toBeVisible();
  expect(read).toHaveBeenCalledWith(expect.objectContaining({ mergeProof: true }));
  await page.getByRole("button", { name: "Show hazards" }).click();
  await expect.element(page.getByText("src/example.ts:3")).toBeVisible();
  await expect.element(page.getByText("Block")).toBeVisible();
  await page.getByRole("button", { name: "Hide hazards" }).click();
  await expect.element(page.getByText("src/example.ts:3")).not.toBeInTheDocument();
});
it("shows clear only for a complete clean proof", async () => {
  mount({ ...proof, verdict: "clean", findings: [] });
  await expect.element(page.getByText("No hazards found")).toBeVisible();
});
it("reports missing proof as unavailable", async () => {
  mount();
  await expect.element(page.getByText("Hazard report unavailable")).toBeVisible();
});
it("does not claim an incomplete clean proof is clear", async () => {
  mount({ ...proof, verdict: "clean", findings: [], complete: false });
  await expect.element(page.getByText("Hazard report incomplete")).toBeVisible();
});

it("does not keep the previous verdict while a refreshed read is pending", async () => {
  let resolveRefresh: (value: unknown) => void = () => {};
  const getPullRequestDiff = vi.fn()
    .mockResolvedValueOnce({ patch: "", truncated: false, nextCursor: null, mergeProof: { ...proof, verdict: "clean", findings: [] } })
    .mockImplementationOnce(() => new Promise((resolve) => { resolveRefresh = resolve; }));
  const port = { ...createTestForgePort({ enabled: true }), getPullRequestDiff };
  const el = document.createElement("div"); document.body.append(el);
  const root = createRoot(el);
  const render = (refreshTick: number) => root.render(<V1Boundary><V1PullRequestCode port={port} cwd="repo" reference={{ host: "example.test", repository: "team/project", number: 1 }} threadId={null} version={0} refreshTick={refreshTick} initialCommit={null} onSelectedCommitChange={() => {}} viewedEnabled={false} viewedState={{ viewed: null, viewedError: false, viewedPending: false, toggle: async () => {} }} localViewedKey={null} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
  render(0);
  await expect.element(page.getByText("No hazards found")).toBeVisible();
  // The pull request moved on: the old clean verdict must not stand while the new head is read.
  render(1);
  await expect.element(page.getByText("Checking for merge hazards…")).toBeVisible();
  expect(document.body.textContent).not.toContain("No hazards found");
  resolveRefresh({ patch: "", truncated: false, nextCursor: null, mergeProof: proof });
  await expect.element(page.getByText("1 hazard found")).toBeVisible();
});
