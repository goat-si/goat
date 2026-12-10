import type { Scenario } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
export const scenarios: Scenario[] = [
  { file: "review-writes/base-ok.json", name: "update base", method: "pr.update", params: { ...key, baseRefName: "develop" }, answer: () => ({ body: { number: 7, base: { ref: "develop" } } }) },
  { file: "review-writes/base-enterprise.json", name: "update base enterprise", method: "pr.update", params: { ...key, host: "ghe.example.com", baseRefName: "develop" }, answer: () => ({ body: { number: 7, base: { ref: "develop" } } }) },
  { file: "review-writes/base-unknown.json", name: "update base unusable answer", method: "pr.update", params: { ...key, baseRefName: "develop" }, answer: () => ({ body: { number: 8, base: { ref: "develop" } } }) },
  ...[401, 403, 404, 429].map((status): Scenario => ({ file: `review-writes/base-${status}.json`, name: `update base status ${status}`, method: "pr.update", params: { ...key, baseRefName: "develop" }, answer: () => ({ status, body: { message: "refused" }, ...(status === 429 ? { headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : {}) }) })),
  ...[
    { name: "update-title", method: "pr.update", input: { title: "New title" } },
    { name: "comment", method: "pr.comment", input: { body: "hello" } },
    { name: "reaction", method: "pr.set_reaction", input: { content: "thumbs-up", reacted: true } },
  ].map(({ name, method, input }): Scenario => ({ file: `review-writes/${name}.json`, name, method, params: { ...key, ...input }, answer: (request) => request.index === 0
    ? { body: { data: { repository: { pullRequest: { id: "PR_1" } } } } }
    : { body: { data: { updatePullRequest: { pullRequest: { id: "PR_1" } }, addComment: { clientMutationId: null }, addReaction: { reaction: { content: "THUMBS_UP" } } } } } })),
  { file: "review-writes/review.json", name: "submit review", method: "pr.submit_review", params: { ...key, verdict: "approve", body: "looks good", comments: [], expectedHeadSha: "abc" }, answer: () => ({ body: {} }) },
  { file: "review-writes/review-moved.json", name: "refuse moved revision", method: "pr.submit_review", params: { ...key, verdict: "comment", body: "", comments: [], revision: { headSha: "abc" } }, answer: () => ({ body: { head: { sha: "def" }, base: { sha: "base" } } }) },
  ...[
    { name: "reply", method: "pr.reply_thread", input: { threadId: "T_1", body: "reply" } },
    { name: "resolve", method: "pr.set_thread_resolution", input: { threadId: "T_1", resolved: true } },
    { name: "comment-edit", method: "pr.update_comment", input: { commentId: "C_1", kind: "issue-comment", body: "edited" } },
    { name: "reaction-subject", method: "pr.set_reaction", input: { subjectId: "T_1", content: "eyes", reacted: true } },
  ].map(({name, method, input}): Scenario => ({ file: `review-writes/${name}.json`, name, method, params: { ...key, ...input }, answer: (request) => request.index === 0
    ? { body: { data: { repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "PullRequestReviewThread", id: "T_1", threadPullRequest: { id: "PR_1" } } } } }
    : { body: { data: { addPullRequestReviewThreadReply: { comment: { id: "C_1" } }, resolveReviewThread: { thread: { isResolved: true } }, updateIssueComment: { issueComment: { id: "C_1" } }, addReaction: { reaction: { content: "EYES" } } } } } })),
  { file: "review-writes/delete.json", name: "delete issue comment", method: "pr.update_comment", params: { ...key, commentId: "C_1", kind: "delete-issue-comment", body: "" }, answer: (r) => r.index === 0
    ? { body: { data: { repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "IssueComment", id: "C_1", pullRequest: { id: "PR_1" } } } } }
    : r.index === 1 ? { body: { data: { viewer: { login: "octocat" }, repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "IssueComment", author: { login: "octocat" }, issuePullRequest: { id: "PR_1" } } } } }
    : { body: { data: { deleteIssueComment: { clientMutationId: null } } } } },
  { file: "review-writes/viewed.json", name: "mark file viewed", method: "pr.set_file_viewed", params: { ...key, path: "src/a.ts", viewed: true }, answer: (r) => r.index === 0
    ? { body: { data: { repository: { pullRequest: { files: { nodes: [{ path: "src/a.ts", viewerViewedState: "UNVIEWED" }], pageInfo: { hasNextPage: false, endCursor: null } } } } } } }
    : r.index === 1 ? { body: { data: { repository: { pullRequest: { id: "PR_1" } } } } }
    : { body: { data: {} } } },
];

// Faults are injected into the first upstream call; mutation faults are injected only once the
// preceding reads have succeeded. The helper itself determines each recorded outcome.
for (const name of ["update-title", "comment", "reaction", "review", "reply", "resolve", "comment-edit", "viewed"]) {
  const happy = scenarios.find((s) => s.name === name || (name === "review" && s.name === "submit review") || (name === "viewed" && s.name === "mark file viewed"))!;
  for (const status of [401, 403, 404, 429]) {
    scenarios.push({ ...happy, file: `review-writes/${name}-read-${status}.json`, name: `${name} first call ${status}`, answer: (r) => r.index === 0 ? { status, body: { message: "refused" }, ...(status === 429 ? { headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : {}) } : happy.answer(r) });
  }
  scenarios.push({ ...happy, file: `review-writes/${name}-malformed.json`, name: `${name} malformed`, answer: (r) => r.index === 0 ? { body: {} } : happy.answer(r) });
  const mutationIndex = name === "review" ? 0 : name === "viewed" ? 2 : 1;
  scenarios.push({ ...happy, file: `review-writes/${name}-mutation-closed.json`, name: `${name} mutation connection lost`, answer: (r) => r.index === mutationIndex ? "close" : happy.answer(r) });
  scenarios.push({ ...happy, file: `review-writes/${name}-mutation-invalid.json`, name: `${name} mutation unusable`, answer: (r) => r.index === mutationIndex ? { body: {} } : happy.answer(r) });
  scenarios.push({ ...happy, file: `review-writes/${name}-primary-limit.json`, name: `${name} primary limit`, answer: (r) => r.index === 0 ? { status: 403, body: { message: "API rate limit exceeded" }, headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : happy.answer(r) });
}
const deleteHappy = scenarios.find((s) => s.name === "delete issue comment")!;
scenarios.push({ ...deleteHappy, file: "review-writes/delete-foreign.json", name: "refuse delete by another author", answer: (r) => r.index === 1 ? { body: { data: { viewer: { login: "octocat" }, repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "IssueComment", author: { login: "another" }, issuePullRequest: { id: "PR_1" } } } } } : deleteHappy.answer(r) });
const viewedHappy = scenarios.find((s) => s.name === "mark file viewed")!;
scenarios.push({ ...viewedHappy, file: "review-writes/viewed-missing.json", name: "refuse a file outside the PR", params: { ...viewedHappy.params, path: "other.ts" } });
scenarios.push({ ...viewedHappy, file: "review-writes/viewed-pages.json", name: "find file on next page", answer: (r) => r.index === 0
  ? { body: { data: { repository: { pullRequest: { files: { nodes: [{ path: "other.ts", viewerViewedState: "VIEWED" }], pageInfo: { hasNextPage: true, endCursor: "cursor1" } } } } } } }
  : viewedHappy.answer({ ...r, index: r.index - 1 }) });
const replyHappy = scenarios.find((s) => s.name === "reply")!;
scenarios.push({ ...replyHappy, file: "review-writes/reply-foreign.json", name: "reject thread from another PR", answer: (r) => r.index === 0 ? { body: { data: { repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "PullRequestReviewThread", id: "T_1", threadPullRequest: { id: "PR_2" } } } } } : replyHappy.answer(r) });
const reviewHappy = scenarios.find((s) => s.name === "submit review")!;
scenarios.push({ ...reviewHappy, file: "review-writes/review-inline.json", name: "submit inline range with a matching revision", params: { ...key, verdict: "request-changes", body: "Please fix", revision: { baseSha: "base", headSha: "head" }, comments: [{ path: "src/a.ts", body: "fix", position: { kind: "added", newLine: 8 }, startPosition: { kind: "added", newLine: 6 } }] }, answer: (r) => r.index === 0 ? { body: { head: { sha: "head" }, base: { sha: "base" } } } : { body: {} } });
for (const status of [401, 403, 404, 429]) scenarios.push({ ...deleteHappy, file: `review-writes/delete-${status}.json`, name: `delete scope ${status}`, answer: (r) => r.index === 0 ? { status, body: { message: "refused" }, ...(status === 429 ? { headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : {}) } : deleteHappy.answer(r) });
scenarios.push({ ...deleteHappy, file: "review-writes/delete-null-result.json", name: "delete answer is unknown", answer: (r) => r.index === 2 ? { body: { data: { deleteIssueComment: null } } } : deleteHappy.answer(r) });
scenarios.push({ ...deleteHappy, file: "review-writes/delete-review.json", name: "delete review comment", params: { ...key, commentId: "C_1", kind: "delete-review-comment", body: "" }, answer: (r) => r.index === 0
  ? { body: { data: { repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "PullRequestReviewComment", id: "C_1", reviewCommentPullRequest: { id: "PR_1" } } } } }
  : r.index === 1 ? { body: { data: { viewer: { login: "octocat" }, repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "PullRequestReviewComment", author: { login: "octocat" }, reviewPullRequest: { id: "PR_1" } } } } }
  : { body: { data: { deletePullRequestReviewComment: { clientMutationId: null } } } } });
const editHappy = scenarios.find((s) => s.name === "comment-edit")!;
scenarios.push({ ...editHappy, file: "review-writes/edit-review.json", name: "edit review comment", params: { ...key, commentId: "C_1", kind: "review-comment", body: "edited" }, answer: (r) => r.index === 0 ? editHappy.answer(r) : { body: { data: { updatePullRequestReviewComment: { pullRequestReviewComment: { id: "C_1" } } } } } });
const resolveHappy = scenarios.find((s) => s.name === "resolve")!;
scenarios.push({ ...resolveHappy, file: "review-writes/unresolve.json", name: "unresolve thread", params: { ...key, threadId: "T_1", resolved: false }, answer: (r) => r.index === 0 ? resolveHappy.answer(r) : { body: { data: { unresolveReviewThread: { thread: { isResolved: false } } } } } });
const reactionHappy = scenarios.find((s) => s.name === "reaction")!;
scenarios.push({ ...reactionHappy, file: "review-writes/remove-reaction.json", name: "remove reaction", params: { ...key, content: "eyes", reacted: false }, answer: (r) => r.index === 0 ? reactionHappy.answer(r) : { body: { data: { removeReaction: { reaction: { content: "EYES" } } } } } });
scenarios.push({ ...viewedHappy, file: "review-writes/viewed-page-limit.json", name: "refuse absent file after five pages", answer: (r) => ({ body: { data: { repository: { pullRequest: { files: { nodes: [{ path: "other.ts", viewerViewedState: "VIEWED" }], pageInfo: { hasNextPage: true, endCursor: `cursor${r.index}` } } } } } } }) });
scenarios.push({ ...viewedHappy, file: "review-writes/viewed-bad-page.json", name: "refuse malformed page", answer: () => ({ body: { data: { repository: { pullRequest: { files: { nodes: [{ path: "src/a.ts", viewerViewedState: "VIEWED" }], pageInfo: {} } } } } } }) });
scenarios.push({ ...deleteHappy, file: "review-writes/delete-primary-limit.json", name: "delete primary limit", answer: () => ({ status: 403, body: { message: "API rate limit exceeded" }, headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } }) });
