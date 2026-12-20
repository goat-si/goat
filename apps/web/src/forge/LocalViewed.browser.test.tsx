import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../V1Boundary";
import { updateClientSettings } from "../hooks/useSettings";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface";
import { createTestForgePort, PR_DETAIL } from "./forgeUi.fixtures";
import { installForgePort } from "./forgePort";

const patch = (path: string) => `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1 +1 @@\n-old\n+new ${path}\n`;
let cleanup = () => {};
afterEach(() => { cleanup(); installForgePort(null); window.localStorage.clear(); });
it("persists local range marks, folds files, and resets on a new head", async () => {
  let head = "head-one";
  await updateClientSettings({ diffFilesCollapsed: false });
  const port = { ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequest: async () => { const summary = { ...PR_DETAIL.summary, host: "example.com", repository: "org/repo", number: 1 }; return { summary, detail: { ...PR_DETAIL, summary, headSha: head } }; }, getPullRequestDiff: async () => ({ patch: ["a.ts", "b.ts", "c.ts"].map(patch).join(""), truncated: false, nextCursor: null, revision: { baseSha: "base", headSha: head } }) };
  const mount = () => {
    installForgePort(port);
    const el = document.createElement("div"); el.style.cssText = "width:1000px;height:800px;display:flex"; document.body.append(el);
    const root = createRoot(el);
    root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "example.com", repository: "org/repo", number: 1 }} detailTab="code" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
    cleanup = () => { root.unmount(); el.remove(); };
  };
  mount();
  await expect.element(page.getByRole("treeitem", { name: /^a\.ts(?:,|$)/ })).toBeVisible();
  await page.getByRole("checkbox", { name: "Viewed a.ts" }).click();
  await page.getByRole("checkbox", { name: "Viewed c.ts" }).click({ modifiers: ["Shift"] });
  await expect.element(page.getByRole("checkbox", { name: "Viewed b.ts" })).toBeChecked();
  await expect.poll(() => [...document.querySelectorAll("diffs-container")].map((node) => node.shadowRoot?.textContent ?? "").join(" ")).not.toContain("new b.ts");
  cleanup(); mount();
  await expect.element(page.getByRole("checkbox", { name: "Viewed b.ts" })).toBeChecked();
  head = "head-two";
  await page.getByRole("button", { name: "Refresh pull request" }).click();
  await expect.element(page.getByRole("checkbox", { name: "Viewed b.ts" })).not.toBeChecked();
});
it("enables local viewed marks when the provider declares environment state", async () => {
  const capabilities = { diff: true, comment: false, actions: [], mergeMethods: [], search: false, viewedFiles: "environment", review: { inlineComment: false, reply: false, resolve: false, verdicts: [] }, reviewers: { request: false, listCandidates: false } };
  const port = { ...createTestForgePort({ enabled: true }), supportsPrMethod: (method: string) => method === "pull_request_capabilities", getPrCapabilities: async () => ({ capabilities, viewerPermissions: { actions: [], comment: false, resolve: false, verdicts: [], requestReviewers: false } }), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: patch("a.ts"), truncated: false, nextCursor: null }) };
  installForgePort(port);
  const el = document.createElement("div"); el.style.cssText = "width:1000px;height:800px;display:flex"; document.body.append(el);
  const root = createRoot(el);
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="code" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
  await page.getByRole("checkbox", { name: "Viewed a.ts" }).click();
  await expect.element(page.getByRole("checkbox", { name: "Viewed a.ts" })).toBeChecked();
});
