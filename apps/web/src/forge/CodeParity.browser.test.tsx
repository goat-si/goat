import { useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { PullRequestDetailTab } from "@goat2/contracts-rs";
import { V1Boundary } from "../V1Boundary.tsx";
import { updateClientSettings } from "../hooks/useSettings.ts";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort } from "./forgeUi.fixtures.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";
const revision = { baseSha: "a".repeat(40), headSha: "b".repeat(40) };
const patch = (path: string) => `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1 +1 @@\n-old\n+new\n`;
const commit = "c".repeat(40);
const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [{ oid: commit, messageHeadline: "A commit", committedDate: "2026-01-01T00:00:00Z" }], reactions: [{ content: "rocket" as const, count: 2, actors: ["alice"], viewerHasReacted: false }] };
let root: Root | null = null, el: HTMLDivElement | null = null;
const reference = { host: "github.com", repository: "goat-si/goat", number: 7712 };
function mount(port: ReturnType<typeof createTestForgePort>, initial: PullRequestDetailTab = "code", revealUrl?: string, settled?: (url: string) => void) {
  installForgePort(port);
  el = document.createElement("div"); el.style.cssText = "width:1000px;height:800px;display:flex"; document.body.append(el); root = createRoot(el);
  function Screen() { const [tab, setTab] = useState(initial); return <V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={reference} detailTab={tab} visible onChangeDetailTab={setTab} onBackToList={() => {}} {...(revealUrl ? { revealUrl } : {})} {...(settled ? { onRevealSettled: settled } : {})} /></V1Boundary>; }
  root.render(<Screen />);
}
afterEach(async () => { root?.unmount(); el?.remove(); root = null; el = null; installForgePort(null); window.localStorage.clear(); await updateClientSettings({ diffLayout: "stacked", wordWrap: false, diffFilesCollapsed: false }); });
const makePort = (getPullRequestDiff: ReturnType<typeof vi.fn>) => ({ ...createTestForgePort({ enabled: true }), supportsPullRequestDiff: () => true, getPullRequestDiff, supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => activity }) as ReturnType<typeof createTestForgePort>;
it("persists code view preferences across remount", async () => {
  await updateClientSettings({ diffLayout: "stacked", wordWrap: false, diffFilesCollapsed: false });
  const get = vi.fn(async () => ({ patch: patch("src/main.ts"), truncated: false, nextCursor: null, revision }));
  mount(makePort(get));
  await page.getByRole("button", { name: "Split diff view" }).click();
  await page.getByRole("button", { name: "Enable diff line wrapping" }).click();
  await page.getByRole("button", { name: "Hide file tree" }).click();
  await page.getByRole("button", { name: "Collapse all files" }).click();
  root?.unmount(); el?.remove(); root = null; el = null;
  mount(makePort(get));
  await expect.element(page.getByRole("button", { name: "Split diff view" }), { timeout: 2500 }).toHaveAttribute("aria-pressed", "true");
  await expect.element(page.getByRole("button", { name: "Disable diff line wrapping" }), { timeout: 2500 }).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Show file tree" }), { timeout: 2500 }).toBeVisible();
  await expect.element(page.getByRole("button", { name: "Expand all files" }), { timeout: 2500 }).toBeVisible();
});
it("hides test files from the real tree and diff", async () => {
  const get = vi.fn(async () => ({ patch: patch("src/main.ts") + patch("src/main.test.ts"), truncated: false, nextCursor: null, revision }));
  mount(makePort(get));
  await page.getByRole("button", { name: "Hide test files" }).click({ timeout: 2500 });
  await expect.element(page.getByRole("treeitem", { name: /^main\.ts(?:,|$)/ }), { timeout: 2500 }).toBeVisible();
  expect(document.body.textContent).not.toContain("main.test.ts");
});
it("loads the next diff page when the viewer sentinel becomes visible", async () => {
  const get = vi.fn(async (input: { cursor?: string }) => input.cursor ? { patch: patch("src/second.ts"), truncated: false, nextCursor: null, revision } : { patch: patch("src/main.ts"), truncated: false, nextCursor: "p2", revision });
  mount(makePort(get));
  await expect.element(page.getByRole("treeitem", { name: /^second\.ts(?:,|$)/ }), { timeout: 2500 }).toBeVisible();
  expect(get).toHaveBeenCalledWith(expect.objectContaining({ cursor: "p2", revision }));
});
it("reports unavailable pinned image preview", async () => {
  const get = vi.fn(async () => ({ patch: "diff --git a/src/logo.png b/src/logo.png\nBinary files a/src/logo.png and b/src/logo.png differ\n", truncated: false, nextCursor: null, revision }));
  mount(makePort(get));
  await expect.element(page.getByText(/Image preview unavailable/), { timeout: 2500 }).toBeVisible();
});
it("reveals a linked diff file", async () => {
  const get = vi.fn(async (input: { cursor?: string }) => input.cursor ? { patch: patch("src/second.ts"), truncated: false, nextCursor: null, revision } : { patch: patch("src/main.ts"), truncated: false, nextCursor: "p2", revision });
  const settled = vi.fn();
  mount(makePort(get), "summary", "https://github.com/goat-si/goat/pull/7712/files#diff-37f5d188792613315168f7a994ca061c5e9e2c4b979df21c37100127b0523624", settled);
  await expect.poll(() => settled.mock.calls.length, { timeout: 2500 }).toBe(1);
  expect(get).toHaveBeenCalledWith(expect.objectContaining({ cursor: "p2", revision }));
  await expect.element(page.getByRole("treeitem", { name: /^second\.ts(?:,|$)/ })).toBeVisible();
});
it("shows description reactions", async () => {
  const get = vi.fn(async () => ({ patch: patch("src/main.ts"), truncated: false, nextCursor: null, revision }));
  mount(makePort(get), "summary");
  await expect.element(page.getByLabelText("rocket, 2"), { timeout: 2500 }).toBeVisible();
});
it("opens a timeline commit in Code", async () => {
  const get = vi.fn(async (input: { commit?: string }) => ({ patch: patch(input.commit ? "src/commit.ts" : "src/main.ts"), truncated: false, nextCursor: null, revision }));
  mount(makePort(get), "timeline");
  await page.getByRole("button", { name: `View commit ${commit}` }).click({ timeout: 2500 });
  await expect.element(page.getByRole("button", { name: "Diff scope: A commit" }), { timeout: 2500 }).toBeVisible();
  expect(get).toHaveBeenCalledWith(expect.objectContaining({ commit }));
});
it("explains when all changed files are hidden tests", async () => {
  const get = vi.fn(async () => ({ patch: patch("src/main.test.ts"), truncated: false, nextCursor: null, revision }));
  mount(makePort(get));
  await page.getByRole("button", { name: "Hide test files" }).click();
  await expect.element(page.getByRole("button", { name: "Show test files" })).toBeVisible();
  expect(document.body.textContent).not.toContain("This pull request has no file changes.");
  await page.getByRole("button", { name: "Show test files" }).click();
  await expect.element(page.getByRole("treeitem", { name: /^main\.test\.ts(?:,|$)/ })).toBeVisible();
});
it("a linked aggregate line cannot load unpinned context", async () => {
  const lines = Array.from({ length: 40 }, (_, i) => `context-line-${i + 1}`);
  const later = lines.map((line, i) => i === 19 ? "context-line-20-newer" : line);
  const changed = later.map((line, i) => i === 29 ? "context-line-30-changed" : line);
  const partial = ["diff --git a/src/a.ts b/src/a.ts", "index 1111111..2222222 100644", "--- a/src/a.ts", "+++ b/src/a.ts", "@@ -27,7 +27,7 @@", " context-line-27", " context-line-28", " context-line-29", "-context-line-30", "+context-line-30-changed", " context-line-31", " context-line-32", " context-line-33", ""].join("\n");
  const get = vi.fn(async () => ({ patch: partial, truncated: false, nextCursor: null, revision }));
  const getPullRequestDiffFileContents = vi.fn(async () => ({ oldContents: `${later.join("\n")}\n`, newContents: `${changed.join("\n")}\n` }));
  const settled = vi.fn();
  mount({ ...makePort(get), supportsPullRequestDiffFileContents: () => true, getPullRequestDiffFileContents } as ReturnType<typeof createTestForgePort>, "summary", "https://github.com/goat-si/goat/pull/7712/files#diff-072fc23b941d05af2383888f292b78e406e0e82a4a3f8ee698113dd9bcc79e5fR20", settled);
  await expect.poll(() => settled.mock.calls.length, { timeout: 2500 }).toBe(1);
  const shown = [...document.querySelectorAll("diffs-container")].map((node) => node.shadowRoot?.textContent ?? "").join(" ");
  expect(shown).not.toContain("context-line-20-newer");
  expect(getPullRequestDiffFileContents).not.toHaveBeenCalled();
  await expect.element(page.getByText("The linked line cannot be opened without immutable file contents; showing the file instead.")).toBeVisible();
});
it("stops an alternating cursor cycle and settles a missing linked file", async () => {
  const missing = "https://github.com/goat-si/goat/pull/7712/files#diff-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
  const settled = vi.fn();
  const get = vi.fn(async (input: { cursor?: string }) => {
    if (get.mock.calls.length > 8) throw new Error("unexpected cyclic request");
    return { patch: patch(`src/${input.cursor ?? "first"}.ts`), truncated: false, nextCursor: input.cursor === "A" ? "B" : "A", revision };
  });
  mount(makePort(get), "summary", missing, settled);
  await expect.element(page.getByText(/The host returned a repeated diff page cursor/), { timeout: 3000 }).toBeVisible();
  await expect.element(page.getByText("The linked file is not in this diff."), { timeout: 3000 }).toBeVisible();
  expect(settled).toHaveBeenCalledWith(missing);
  expect(get.mock.calls.filter(([input]) => input.cursor === "A")).toHaveLength(1);
  expect(get.mock.calls.filter(([input]) => input.cursor === "B")).toHaveLength(1);
});
it("opens an aggregate diff link after viewing a commit", async () => {
  const get = vi.fn(async (input: { commit?: string }) => ({ patch: patch(input.commit ? "src/commit.ts" : "src/second.ts"), truncated: false, nextCursor: null, revision }));
  const port = makePort(get);
  installForgePort(port);
  el = document.createElement("div"); el.style.cssText = "width:1000px;height:800px;display:flex"; document.body.append(el); root = createRoot(el);
  const url = "https://github.com/goat-si/goat/pull/7712/files#diff-37f5d188792613315168f7a994ca061c5e9e2c4b979df21c37100127b0523624";
  const settled = vi.fn();
  function Screen() {
    const [tab, setTab] = useState<PullRequestDetailTab>("code");
    const [revealUrl, setRevealUrl] = useState<string | undefined>();
    return <V1Boundary><button type="button" onClick={() => setRevealUrl(url)}>Open aggregate link</button><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={reference} detailTab={tab} visible onChangeDetailTab={setTab} onBackToList={() => {}} revealUrl={revealUrl} onRevealSettled={settled} /></V1Boundary>;
  }
  root.render(<Screen />);
  await page.getByRole("button", { name: /Diff scope: All commits/ }).click();
  await page.getByRole("menuitemradio", { name: /A commit/ }).click();
  await expect.element(page.getByRole("button", { name: "Diff scope: A commit" })).toBeVisible();
  await page.getByRole("button", { name: "Open aggregate link" }).click();
  await expect.element(page.getByRole("button", { name: "Diff scope: All commits" }), { timeout: 3000 }).toBeVisible();
  await expect.element(page.getByRole("treeitem", { name: /^second\.ts(?:,|$)/ }), { timeout: 3000 }).toBeVisible();
  await expect.poll(() => settled.mock.calls.length, { timeout: 3000 }).toBe(1);
  const last = get.mock.calls.at(-1)?.[0];
  expect(last?.commit).toBeUndefined();
});
it("allows the same cursor in a newly selected commit scope", async () => {
  const get = vi.fn(async (input: { cursor?: string; commit?: string }) => ({
    patch: patch(`src/${input.commit ? "commit" : "all"}-${input.cursor ? "second" : "first"}.ts`),
    truncated: false, nextCursor: input.cursor ? null : "shared-cursor", revision,
  }));
  mount(makePort(get));
  await expect.element(page.getByRole("treeitem", { name: /^all-second\.ts(?:,|$)/ }), { timeout: 3000 }).toBeVisible();
  await page.getByRole("button", { name: /Diff scope: All commits/ }).click();
  await page.getByRole("menuitemradio", { name: /A commit/ }).click();
  await expect.element(page.getByRole("treeitem", { name: /^commit-second\.ts(?:,|$)/ }), { timeout: 3000 }).toBeVisible();
  expect(get).toHaveBeenCalledWith(expect.objectContaining({ commit, cursor: "shared-cursor" }));
});
