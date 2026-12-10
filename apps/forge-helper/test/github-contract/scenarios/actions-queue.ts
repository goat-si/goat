import type { Scenario, Incoming, Reply } from "../scenario.ts";

const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
const head = "abcdef6789012345678901234567890123456789";
const subject = (pr = "PR_1") => ({ repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "PullRequestReview", id: "R_1", reviewPullRequest: { id: pr } } });
const scope = (state = "APPROVED", pr = "PR_1") => ({ repository: { pullRequest: { id: "PR_1" } }, node: { __typename: "PullRequestReview", state, pullRequest: { id: pr } } });
const state = (enabled = true, queued = false, auto = false, sha = head) => ({ repository: { autoMergeAllowed: auto, pullRequest: { id: "PR_1", headRefOid: sha, isMergeQueueEnabled: enabled, mergeQueueEntry: queued ? { state: "QUEUED" } : null } } });
const data = (v: unknown): Reply => ({ body: { data: v } });
const dismiss = (r: Incoming): Reply => data(r.index === 0 ? subject() : r.index === 1 ? scope() : { dismissPullRequestReview: { clientMutationId: null } });
const enqueue = (r: Incoming): Reply => data(r.index === 0 ? state() : { enqueuePullRequest: { mergeQueueEntry: { id: "E_1" } } });
const dequeue = (r: Incoming): Reply => data(r.index === 0 ? state(true, true) : { dequeuePullRequest: { mergeQueueEntry: { id: "E_1" } } });
const base = (name: string, action: string, answer: (r: Incoming) => Reply): Scenario => ({ file: `actions-queue/${name}.json`, name, method: "pr.run_action", params: { ...key, action, ...(action === "dismiss-review" ? { reviewId: "R_1", message: "stale" } : { headSha: head }) }, answer });
export const scenarios: Scenario[] = [base("dismiss", "dismiss-review", dismiss), base("enqueue", "enqueue-merge-queue", enqueue), base("dequeue", "dequeue-merge-queue", dequeue)];
for (const baseScenario of [...scenarios]) {
  const name = baseScenario.name;
  scenarios.push({ ...baseScenario, file: `actions-queue/${name}-enterprise.json`, name: `${name} enterprise`, params: { ...baseScenario.params, host: "ghe.example.com" } });
  for (const status of [401, 403, 404, 429]) scenarios.push({ ...baseScenario, file: `actions-queue/${name}-${status}.json`, name: `${name} ${status}`, answer: r => r.index === 0 ? { status, body: { message: "refused" } } : baseScenario.answer(r) });
  scenarios.push({ ...baseScenario, file: `actions-queue/${name}-rate.json`, name: `${name} primary rate limit`, answer: r => r.index === 0 ? { status: 403, body: { message: "API rate limit exceeded" }, headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1796950800" } } : baseScenario.answer(r) });
  scenarios.push({ ...baseScenario, file: `actions-queue/${name}-malformed.json`, name: `${name} malformed`, answer: r => r.index === 0 ? { body: {} } : baseScenario.answer(r) });
  const mutation = name === "dismiss" ? 2 : 1;
  scenarios.push({ ...baseScenario, file: `actions-queue/${name}-null.json`, name: `${name} null mutation`, answer: r => r.index === mutation ? data(name === "dismiss" ? { dismissPullRequestReview: null } : { [name === "enqueue" ? "enqueuePullRequest" : "dequeuePullRequest"]: { mergeQueueEntry: null } }) : baseScenario.answer(r) });
  scenarios.push({ ...baseScenario, file: `actions-queue/${name}-mutation-closed.json`, name: `${name} mutation lost`, answer: r => r.index === mutation ? "close" : baseScenario.answer(r) });
}
const d = scenarios[0]!;
scenarios.push({ ...d, file: "actions-queue/dismiss-not-subject.json", name: "review belongs to another PR", answer: r => r.index === 0 ? data(subject("PR_2")) : dismiss(r) });
scenarios.push({ ...d, file: "actions-queue/dismiss-scope-refused.json", name: "review not dismissible", answer: r => r.index === 1 ? data(scope("COMMENTED")) : dismiss(r) });
scenarios.push({ ...d, file: "actions-queue/dismiss-scope-foreign.json", name: "review scope changed", answer: r => r.index === 1 ? data(scope("APPROVED", "PR_2")) : dismiss(r) });
for (const name of ["enqueue", "dequeue"]) {
  const s = scenarios.find(s => s.name === name)!;
  for (const [variant, value] of [["disabled", state(false)], ["wrong-head", state(true, name === "dequeue", false, "0".repeat(40))], ["wrong-queue", state(true, name === "enqueue")], ["auto-merge", state(true, false, true)]] as const) {
    if (name === "dequeue" && variant === "auto-merge") continue;
    scenarios.push({ ...s, file: `actions-queue/${name}-${variant}.json`, name: `${name} ${variant}`, answer: r => r.index === 0 ? data(value) : s.answer(r) });
  }
}

scenarios.push({ ...d, file: "actions-queue/dismiss-malformed-repository.json", name: "malformed subject repository", answer: r => r.index === 0 ? data({ repository: {}, node: subject().node }) : dismiss(r) });
scenarios.push({ ...d, file: "actions-queue/dismiss-null-subject.json", name: "review node missing", answer: r => r.index === 0 ? data({ repository: { pullRequest: { id: "PR_1" } }, node: null }) : dismiss(r) });
