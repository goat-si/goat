import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../V1Boundary";
import { ReviewThreadCard } from "../components/pullRequest/PullRequestReviewAnnotation";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface";
import { createTestForgePort } from "./forgeUi.fixtures";
import { installForgePort } from "./forgePort";
import { updateClientSettings } from "../hooks/useSettings";

const author = { login: "alice", name: null, avatarUrl: null };
const text = '```suggestion\nreplacement\n```';
const comment = { id: "r1", author, body: text, createdAt: "2026-12-04T12:01:00Z", url: null, diffHunk: "@@ -1,2 +1,2 @@\n first\n-old\n+current\n", originalStartLine: 1, originalLine: 2 };
const thread = { id: "thread", path: "src/a.ts", line: 2, side: "right" as const, isResolved: false, isOutdated: false, comments: [comment, { ...comment, id: "r2", diffHunk: undefined, originalStartLine: undefined, originalLine: undefined, body: '```suggestion\nfallback\n```' }] };
let root: Root | undefined; let box: HTMLElement | undefined;
afterEach(() => { root?.unmount(); box?.remove(); root = undefined; box = undefined; installForgePort(null); });
function mount(view: React.ReactNode) { box = document.createElement("div"); box.style.cssText = "width:1000px;height:800px"; document.body.append(box); root = createRoot(box); root.render(<V1Boundary>{view}</V1Boundary>); }
function mountSurface(tab: "timeline" | "code") {
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => ({ comments: [{ id: comment.id, author, body: text, createdAt: comment.createdAt, url: null, kind: "review-comment" as const, path: thread.path, reviewState: null }], commentCount: 1, commentsTruncated: false, reviewThreads: [thread], commits: [] } as unknown as Awaited<ReturnType<NonNullable<ReturnType<typeof createTestForgePort>["getPullRequestTimeline"]>>>), supportsPullRequestDiff: () => true, getPullRequestDiff: async () => ({ patch: "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,2 +1,2 @@\n first\n-old\n+current\n", truncated: false, nextCursor: null }) });
  mount(<V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab={tab} visible onChangeDetailTab={() => {}} onBackToList={() => {}} />);
}
async function verify() {
  await expect.element(page.getByText("Suggested change").first()).toBeVisible();
  await expect.element(page.getByText("first\ncurrent", { exact: true })).toBeVisible();
  await expect.element(page.getByText("replacement", { exact: true })).toBeVisible();
  await expect.element(page.getByText("fallback", { exact: true })).toBeVisible();
  expect(box?.querySelectorAll("[data-suggestion-before]")).toHaveLength(1);
}
it("shows reviewed originals and replacement-only fallback in the timeline", async () => {
  mountSurface("timeline");
  await verify();
});
it("shows reviewed originals and replacement-only fallback in the inline review card", async () => {
  await updateClientSettings({ diffFilesCollapsed: false });
  mountSurface("code");
  await verify();
});

it("renders outdated timeline suggestions without original lines", async () => {
  const outdated = { ...thread, isOutdated: true };
  installForgePort({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => ({ comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [outdated], commits: [] } as unknown as Awaited<ReturnType<NonNullable<ReturnType<typeof createTestForgePort>["getPullRequestTimeline"]>>>) });
  mount(<V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="timeline" visible onChangeDetailTab={() => {}} onBackToList={() => {}} />);
  await expect.element(page.getByText("replacement", { exact: true })).toBeVisible();
  expect(box?.querySelectorAll("[data-suggestion-before]")).toHaveLength(0);
});

it("renders outdated inline suggestions without original lines", async () => {
  mount(<ReviewThreadCard cwd="/repo" thread={{ ...thread, isOutdated: true }} />);
  await expect.element(page.getByText("replacement", { exact: true })).toBeVisible();
  expect(box?.querySelectorAll("[data-suggestion-before]")).toHaveLength(0);
});
