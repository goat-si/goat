import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_DETAIL } from "./forgeUi.fixtures.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";

let cleanup = () => {};
afterEach(() => { cleanup(); installForgePort(null); });
it("shows closing issues with state, cross-repository identity and safe links", async () => {
  const detail = { ...PR_DETAIL, closingIssues: { totalCount: 12, issues: [
    { number: 23, title: "Repair cache", state: "open", url: "https://github.com/other/repo/issues/23", repository: "other/repo" },
    { number: 24, title: "Unsafe", state: "closed", url: "javascript:alert(1)", repository: "goat-si/goat" },
  ] } };
  installForgePort(createTestForgePort({ enabled: true, detail }));
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
  const link = page.getByRole("link", { name: /#23.*Repair cache/ });
  await expect.element(link).toHaveAttribute("href", "https://github.com/other/repo/issues/23");
  expect(document.querySelector("[data-closing-issues]")?.textContent).toContain("other/repo");
  expect(document.querySelector("[data-closing-issues]")?.textContent).toContain("open");
  expect(document.querySelector("[data-closing-issues]")?.textContent).toContain("closed");
  expect(document.querySelector("[data-closing-issues]")?.textContent).toContain("+10 more");
  expect(document.querySelector('a[href^="javascript:"]')).toBeNull();
});

it("hides the closing-issues row for empty data", async () => {
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  const render = () => root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  installForgePort(createTestForgePort({ enabled: true, detail: { ...PR_DETAIL, closingIssues: { totalCount: 0, issues: [] } } }));
  render();
  await expect.element(page.getByText("S12 forge UI slice")).toBeVisible();
  expect(document.querySelector("[data-closing-issues]")).toBeNull();
});

it("hides closing issues for a non-GitHub provider", async () => {
  const detail = { ...PR_DETAIL, summary: { ...PR_DETAIL.summary, url: "https://gitlab.com/team/repo/-/merge_requests/7" }, closingIssues: { totalCount: 1, issues: [{ number: 5, title: "Issue", state: "open", url: "https://gitlab.com/team/repo/-/issues/5", repository: "team/repo" }] } };
  installForgePort(createTestForgePort({ enabled: true, detail }));
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
  await expect.element(page.getByText("S12 forge UI slice")).toBeVisible();
  expect(document.querySelector("[data-closing-issues]")).toBeNull();
});
