// The demo host matches the host (goat2-host-ws ws/mod.rs: a refused subscribe_pull_request removes its subId) when a
// pull request subscription reuses the subId of a live stream: the refusal ends that stream.
import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { demoForgePullRequests } from "./demoPullRequests.ts";
import { FakeHost } from "./fakeHost.ts";
import { openCommandHost, recordHost } from "./__tests__/fakeHostFixtures.ts";
import { tick } from "./client.test-utils.ts";

const demoCwd = "/demo/web-dashboard";

function forgeHost() {
  const world = { ...demoWorld(), forgePullRequests: demoForgePullRequests("2026-12-07T00:00:00Z") };
  const repo = { host: "github.com", repository: "goat-si/goat" };
  return {
    ...recordHost(new FakeHost(world)), world,
    pullRequest: { ...repo, number: 7712 },
    issue: { ...repo, number: 7688 },
  };
}

it("a refused pull request subscription replaces the stream its subId named", async () => {
  const { host, frames, send } = await openCommandHost();
  host.send({ type: "subscribe_cards", subId: "s", after: null });
  await tick();
  expect(frames.some((f) => "subId" in f && f.subId === "s" && f.type !== "error")).toBe(true);
  host.send({ type: "subscribe_pull_request", subId: "s", cwd: demoCwd, threadId: "t-copy", pullRequest: { host: "github.com", repository: "a/b", number: 1 } });
  await tick();
  expect(frames.at(-1)).toMatchObject({ type: "error", subId: "s", code: "not_available" });
  const before = frames.length;
  send("r1", { type: "send_input", threadId: "t-copy", text: "hi", mode: "steer" }, "c1");
  await tick(20);
  expect(frames.slice(before).some((f) => f.type === "command_result")).toBe(true);
  expect(frames.slice(before).filter((f) => "subId" in f && f.subId === "s")).toEqual([]);
});

// The host projects linked pull requests onto the thread card and sends card_changed (thread chips render from it).
it("projects linked pull requests onto the thread card like the host", async () => {
  const { host, frames, send } = await openCommandHost();
  host.send({ type: "subscribe_cards", subId: "cards", after: null });
  await tick();
  const pullRequest = { host: "github.com", repository: "a/b", number: 7 };
  const cardPrs = () => frames.filter((f) => f.type === "card_changed" && f.card.id === "t-copy").at(-1);
  send("link", { type: "link_thread_pull_request", threadId: "t-copy", pullRequest });
  await tick();
  expect(cardPrs()).toMatchObject({ card: { pullRequests: [{ host: "github.com", repository: "a/b", number: 7, state: "open" }] } });
  send("unlink", { type: "unlink_thread_pull_request", threadId: "t-copy", pullRequest });
  await tick();
  const after = cardPrs();
  expect(after?.type === "card_changed" ? after.card.pullRequests ?? [] : null).toEqual([]);
  host.close();
});

it("advertises comment deletion alongside viewed-file support in the demo", async () => {
  const { host, send, result, pullRequest } = forgeHost();
  await tick();
  send("caps", { type: "pull_request_capabilities", cwd: demoCwd, pullRequest });
  send("viewed", { type: "pull_request_viewed_files", cwd: demoCwd, pullRequest });
  await tick();
  const actions = ["cancel-workflow-run", "approve-deployment", "reject-deployment", "dismiss-review", "rerun-failed-checks", "rerun-all-checks", "dispatch-workflow", "enqueue-merge-queue", "dequeue-merge-queue", "approve-workflows"];
  expect(result("caps")).toMatchObject({ ok: true, value: { pullRequestCapabilities: { capabilities: { diff: true, deleteComment: true, viewedFiles: "host", actions }, viewerPermissions: { comment: true, requestReviewers: false, actions } } } });
  expect(result("viewed")).toMatchObject({ ok: true, value: { pullRequestViewedFiles: { files: expect.any(Array) } } });
  host.close();
});

it("binds demo deployment reviews to the current head and clears the pending review", async () => {
  const { host, send, result, pullRequest, world } = forgeHost();
  const headSha = world.forgePullRequests.details[7712]?.headSha;
  expect(headSha).toBeTruthy();
  await tick();
  send("read", { type: "pull_request_deployments", cwd: demoCwd, pullRequest });
  await tick();
  expect(result("read")).toMatchObject({ ok: true, value: { pullRequestDeployments: { headSha, pendingReviews: [{ runId: 1, canApprove: true }] } } });
  send("wrong", { type: "pull_request_run_action", cwd: demoCwd, pullRequest, input: { action: "approve-deployment", headSha: "wrong", runId: 1, environmentIds: [42] } });
  await tick();
  expect(result("wrong")).toMatchObject({ ok: false });
  send("approve", { type: "pull_request_run_action", cwd: demoCwd, pullRequest, input: { action: "approve-deployment", headSha: headSha!, runId: 1, environmentIds: [42] } });
  await tick();
  send("after", { type: "pull_request_deployments", cwd: demoCwd, pullRequest });
  await tick();
  expect(result("approve")).toMatchObject({ ok: true });
  expect(result("after")).toMatchObject({ ok: true, value: { pullRequestDeployments: { pendingReviews: [] } } });
  host.close();
});

it("serves the configured demo issue only for its exact repository and number", async () => {
  const { host, send, result, issue } = forgeHost();
  await tick();
  send("issue", { type: "issue_get", cwd: demoCwd, issue });
  send("other", { type: "issue_get", cwd: demoCwd, issue: { ...issue, repository: "other/repo" } });
  await tick();
  expect(result("issue")).toMatchObject({ ok: true, value: { issue: { title: "Keep provider caches isolated" } } });
  expect(result("other")).toMatchObject({ ok: false });
  host.close();
});

it("serves the demo issue only for its own repository", async () => {
  const { host, frames, send, result, issue, world } = forgeHost();
  await tick();
  host.send({ type: "subscribe_host_status", subId: "status" });
  send("issue", { type: "issue_get", cwd: demoCwd, issue });
  send("foreign", { type: "issue_get", cwd: demoCwd, issue: { ...issue, repository: "elsewhere/repo" } });
  send("search", { type: "issue_search", cwd: world.forgePullRequests.cwd ?? demoCwd, input: { state: "open", query: "cache", labels: ["bug"], assignedToMe: false, page: 1 } });
  await tick();
  expect(frames.find((frame) => frame.type === "host_status")).toMatchObject({ pullRequestMethods: expect.arrayContaining(["issue_get", "issue_comments", "issue_search"]) });
  expect(result("issue")).toMatchObject({ ok: true, value: { issue: { title: "Keep provider caches isolated" } } });
  expect(result("foreign")).toMatchObject({ ok: false });
  expect(result("search")).toMatchObject({ ok: true, value: { issueSearch: { items: [{ number: 7688 }] } } });
  host.close();
});

it("serves bounded issue capabilities and applies one demo issue comment", async () => {
  const { host, send, result, issue, world } = forgeHost();
  await tick();
  send("caps", { type: "issue_write", cwd: demoCwd, issue, input: { kind: "capabilities" } });
  send("comment", { type: "issue_write", cwd: demoCwd, issue, expectedAccountId: "demo-viewer", input: { kind: "comment", body: "hello" } });
  await tick();
  expect(result("caps")).toMatchObject({ ok: true, value: { issueWrite: { kind: "capabilities", accountId: "demo-viewer", comment: true } } });
  expect(result("comment")).toMatchObject({ ok: true, value: { issueWrite: { kind: "applied" } } });
  expect(world.forgePullRequests.issues?.find((item) => item.number === 7688)?.commentCount).toBe(2);
  expect(world.forgePullRequests.issueComments?.[7688]?.items.at(-1)?.body).toBe("hello");
  host.close();
});

it("rechecks demo-created issues using the viewer and creation time", async () => {
  const { host, send, result, world } = forgeHost();
  await tick();
  const cwd = world.forgePullRequests.cwd ?? demoCwd;
  const issue = { host: "github.com", repository: "goat-si/goat", number: 1 };
  send("create", { type: "issue_write", cwd, issue, expectedAccountId: "demo-viewer", input: { kind: "create", title: "Recheck demo", body: "" } });
  await tick();
  const created = result("create");
  expect(created).toMatchObject({ ok: true, value: { issueWrite: { kind: "created" } } });
  const number = world.forgePullRequests.issues?.find((value) => value.title === "Recheck demo")?.number;
  expect(number).toBeDefined();
  send("close", { type: "issue_write", cwd, issue: { ...issue, number: number! }, expectedAccountId: "demo-viewer", input: { kind: "state", state: "closed", stateReason: "completed" } });
  await tick();
  const createdSince = new Date(Math.floor((Date.now() - 120_000) / 1000) * 1000).toISOString().replace(".000Z", "Z");
  const input = {
    state: "open" as const, query: "", labels: [], assignedToMe: false, page: 1, createdSince,
    expectedAccountId: "demo-viewer", expectedHost: "github.com", expectedRepository: "goat-si/goat",
  };
  send("recheck", { type: "issue_search", cwd, input });
  send("wrong-viewer", { type: "issue_search", cwd, input: { ...input, expectedAccountId: "other" } });
  await tick();
  expect(result("recheck")).toMatchObject({ ok: true, value: { issueSearch: { incomplete: false, items: [{ number, title: "Recheck demo", state: "closed" }] } } });
  expect(result("wrong-viewer")).toMatchObject({ ok: false });
  host.close();
});
