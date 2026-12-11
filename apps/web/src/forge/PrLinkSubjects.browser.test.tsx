import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { pullRequestLinkSubject } from "../components/pullRequest/pullRequestLinkSubject";
import { PullRequestLinkPreview } from "../components/pullRequest/PullRequestLinkPreview";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { installForgePort } from "./forgePort";
import { createTestForgePort } from "./forgeUi.fixtures";

const root = "https://github.com/goat-si/goat/pull/7712";
const actor = { login: "alice", name: null, avatarUrl: null };
const date = "2026-01-01T00:00:00Z";
const sha = "a".repeat(40);
const comment = { id: "1", kind: "issue-comment" as const, author: actor, body: "Hello **world**", createdAt: date, url: `${root}#issuecomment-1`, path: null, reviewState: null };
const activity = { comments: [comment, { ...comment, id: "2", kind: "review" as const, body: "Review text", url: `${root}#pullrequestreview-2` }], reviewThreads: [{ id: "t", path: "x", line: 1, side: "right" as const, isResolved: false, isOutdated: false, comments: [{ id: "3", author: actor, body: "Thread text", createdAt: date, url: `${root}#discussion_r3` }] }], commits: [{ oid: sha, messageHeadline: "Commit text", committedDate: date }] };

it("resolves comment, review, discussion and commit links and falls back on missing items", () => {
  expect(pullRequestLinkSubject(`${root}#issuecomment-1`, activity)).toMatchObject({ kind: "comment", excerpt: "Hello world" });
  expect(pullRequestLinkSubject(`${root}#pullrequestreview-2`, activity)).toMatchObject({ kind: "comment", excerpt: "Review text" });
  expect(pullRequestLinkSubject(`${root}#discussion_r3`, activity)).toMatchObject({ kind: "comment", excerpt: "Thread text" });
  expect(pullRequestLinkSubject(`${root}/commits/${sha}`, activity)).toMatchObject({ kind: "commit" });
  expect(pullRequestLinkSubject(`${root}#issuecomment-999`, activity)).toBeNull();
});

afterEach(() => installForgePort(null));
it.each([
  [`#issuecomment-1`, "Hello world"],
  [`#pullrequestreview-2`, "Review text"],
  [`#discussion_r3`, "Thread text"],
  [`/commits/${sha}`, "Commit text"],
  [`#issuecomment-999`, "S12 forge UI slice"],
  [`#issuecomment-1`, "S12 forge UI slice", true],
])("shows the subject or summary for %s", async (suffix: string, expected: string, failRead?: boolean) => {
  const box = document.createElement("div"); document.body.append(box);
  const rootNode = createRoot(box);
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, supportsPullRequestTimeline: () => true, getPullRequestTimeline: async () => { if (failRead) throw new Error("unavailable"); return { ...activity, commentCount: 2, commentsTruncated: false }; } });
  const target = { environmentId: GOAT2_ENVIRONMENT_ID, input: { host: "github.com", repository: "goat-si/goat", number: 7712, cwd: "/repo" } };
  try {
    await act(async () => rootNode.render(<V1Boundary><PullRequestLinkPreview target={target} originalUrl={`${root}${suffix}`} link={<a href={root}>PR</a>} /></V1Boundary>));
    await page.getByRole("link", { name: "PR" }).hover();
    await expect.poll(() => document.querySelector("[data-pull-request-preview]")?.textContent ?? "", { timeout: 8000 }).toContain(expected);
  } finally { await act(async () => rootNode.unmount()); box.remove(); }
});
