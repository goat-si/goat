import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort } from "./forgeUi.fixtures.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";

const actor = { login: "reviewer", name: null, avatarUrl: null };
const comment = { id: "c", kind: "issue-comment" as const, author: actor, body: "Discussion message", createdAt: "2026-01-01T01:00:00Z", url: null, path: null, reviewState: null };
const activity = { comments: [comment, { ...comment, id: "r", kind: "review" as const, body: "Looks good", reviewState: "APPROVED" }], commentCount: 2, commentsTruncated: false, reviewThreads: [{ id: "thread", path: "src/a.ts", line: 7, side: "right" as const, isResolved: false, isOutdated: false, comments: [{ id: "t", author: actor, body: "Thread root", createdAt: comment.createdAt, url: null }, { id: "reply", author: actor, body: "Thread reply", createdAt: comment.createdAt, url: null }] }], commits: [{ oid: "abcdef123456", messageHeadline: "Add feature", committedDate: comment.createdAt }] };
let cleanup = () => {};
afterEach(() => { cleanup(); installForgePort(null); });
function mount(port: ReturnType<typeof createTestForgePort>) {
  installForgePort(port);
  const el = document.createElement("div"); document.body.append(el);
  const root = createRoot(el);
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="timeline" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
  cleanup = () => { root.unmount(); el.remove(); };
}
it("renders activity and review replies", async () => {
  const getPullRequestTimeline = vi.fn(async () => activity);
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByRole("button", { name: /1 comment.*1 author/i })).toBeVisible();
  expect(document.querySelector("span.absolute.left-0")).not.toBeNull();
  await page.getByRole("button", { name: /1 comment.*1 author/i }).click();
  await expect.element(page.getByRole("heading", { name: "reviewer commented" }).first()).toBeVisible();
  await expect.element(page.getByText("Discussion message")).toBeVisible();
  await expect.element(page.getByRole("button", { name: /src\/a.ts:7/ })).toBeVisible();
  await expect.element(page.getByText("Thread root")).toBeVisible();
  await expect.element(page.getByText("Thread reply")).toBeVisible();
  await expect.element(page.getByText("Add feature")).toBeVisible();
  await expect.element(page.getByRole("heading", { name: "reviewer Approved" })).toBeVisible();
  expect(getPullRequestTimeline).toHaveBeenCalled();
});
it("keeps summary when capability is absent", async () => {
  const getPullRequestTimeline = vi.fn(async () => activity);
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => false, getPullRequestTimeline } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText(/opened #7712/)).toBeVisible();
  expect(getPullRequestTimeline).not.toHaveBeenCalled();
});
it("shows a retryable error", async () => {
  const getPullRequestTimeline = vi.fn().mockRejectedValueOnce(new Error("Timeline unavailable")).mockResolvedValue(activity);
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText("Timeline unavailable")).toBeVisible();
  await page.getByRole("button", { name: "Retry" }).click();
  await expect.element(page.getByRole("button", { name: /1 comment.*1 author/i })).toBeVisible();
});

it("renders GitHub emoji and PR reference links in timeline Markdown", async () => {
  const markdownActivity = { ...activity, comments: [{ ...comment, body: "Thanks :rocket: see #123" }] };
  const getPullRequestTimeline = vi.fn(async () => markdownActivity);
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline } as ReturnType<typeof createTestForgePort>);
  await page.getByRole("button", { name: /1 comment.*1 author/i }).click();
  await expect.element(page.getByText(/Thanks 🚀 see/)).toBeVisible();
  await expect.element(page.getByRole("link", { name: "#123" })).toHaveAttribute("href", "https://github.com/goat-si/goat/issues/123");
});

it("renders suggestions inside review threads", async () => {
  const thread = activity.reviewThreads[0]!;
  const suggestionActivity = { ...activity, reviewThreads: [{ ...thread, comments: [{ ...thread.comments[0]!, body: '```suggestion\nreplacement\n```' }] }] };
  mount({ ...createTestForgePort({ enabled: true }), supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => suggestionActivity } as ReturnType<typeof createTestForgePort>);
  await expect.element(page.getByText("Suggested change")).toBeVisible();
  await expect.element(page.getByText("replacement")).toBeVisible();
});
