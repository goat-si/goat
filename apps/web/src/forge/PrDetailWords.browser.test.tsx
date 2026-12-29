import "../app.css";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../V1Boundary.tsx";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import koJson from "../i18n/translations/ko.ts";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort } from "./forgeUi.fixtures.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";

const ko: Record<string, string> = koJson;
const word = (key: string, vars: Record<string, string | number> = {}) =>
  (ko[key] ?? "missing " + key).replace(/\{(\w+)\}/gu, (match, name: string) => String(vars[name] ?? match));

const patch = "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\ndiff --git a/src/a.test.ts b/src/a.test.ts\n--- a/src/a.test.ts\n+++ b/src/a.test.ts\n@@ -1 +1 @@\n-old\n+new\n";

let cleanup = () => {};
beforeEach(async () => { await loadWebLocale("ko"); setWebLocaleForTest("ko"); });
afterEach(() => { cleanup(); installForgePort(null); setWebLocaleForTest(null); });
function mount() {
  installForgePort({
    ...createTestForgePort({ enabled: true }),
    supportsPullRequestTimeline: () => true,
    getPullRequestTimeline: async () => ({
      comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [],
      commits: [{ oid: "abcdef123456", messageHeadline: "", committedDate: "2026-01-02T01:00:00Z" }],
    }),
    supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch, truncated: true, nextCursor: null, omittedFileStats: [{ path: "big.bin", additions: 1, deletions: 0 }] }),
  } as ReturnType<typeof createTestForgePort>);
  const el = document.createElement("div"); el.style.cssText = "width:1200px;height:800px;display:flex;flex-direction:column"; document.body.append(el);
  const root = createRoot(el);
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="code" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
}

it("shows the code tab in Korean", async () => {
  mount();
  await expect.element(page.getByText(new RegExp("^" + word("common.memoryHistoryFilesOther", { count: 2 })))).toBeVisible();
  for (const key of ["prDetail.expandFiles", "changes.panel.whitespaceHide", "prDetail.diffStacked", "prDetail.diffSplit", "changes.panel.testHide"]) await expect.element(page.getByLabelText(word(key), { exact: true })).toBeInTheDocument();
  for (const key of ["prDetail.diffWithheld", "prDetail.fileDiffTooLarge", "prDetail.contextUnavailable"]) await expect.element(page.getByText(new RegExp(word(key)))).toBeVisible();
  await expect.element(page.getByLabelText(word("prDetail.diffScope", { scope: word("prDetail.allCommits") }))).toBeVisible();
  await expect.element(page.getByLabelText(word("prDetail.fileTree", { number: 7712 }))).toBeInTheDocument();
  await page.getByLabelText(word("changes.panel.testHide"), { exact: true }).click();
  await expect.element(page.getByText(new RegExp(word("changes.panel.testHiddenOne", { count: 1 })))).toBeVisible();
});
