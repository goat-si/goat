// The demo host matches the host (goat2-host-ws ws/mod.rs: a refused subscribe_pull_request removes its subId) when a
// pull request subscription reuses the subId of a live stream: the refusal ends that stream.
import { expect, it } from "vitest";
import { demoWorld } from "./demoWorld.ts";
import { demoForgePullRequests } from "./demoPullRequests.ts";
import { FakeHost } from "./fakeHost.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

it("a refused pull request subscription replaces the stream its subId named", async () => {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await tick();
  host.send({ type: "subscribe_cards", subId: "s", after: null });
  await tick();
  expect(frames.some((f) => "subId" in f && f.subId === "s" && f.type !== "error")).toBe(true);
  host.send({ type: "subscribe_pull_request", subId: "s", cwd: "/demo/web-dashboard", threadId: "t-copy", pullRequest: { host: "github.com", repository: "a/b", number: 1 } } as ClientFrame);
  await tick();
  expect(frames.at(-1)).toMatchObject({ type: "error", subId: "s", code: "not_available" });
  const before = frames.length;
  host.send({ type: "send_input", reqId: "r1", clientRequestId: "c1", threadId: "t-copy", text: "hi", mode: "steer" } as unknown as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(frames.slice(before).some((f) => f.type === "command_result")).toBe(true);
  expect(frames.slice(before).filter((f) => "subId" in f && f.subId === "s")).toEqual([]);
});

// The host projects linked pull requests onto the thread card and sends card_changed (thread chips render from it).
it("projects linked pull requests onto the thread card like the host", async () => {
  const host = new FakeHost(demoWorld(), { runStepMs: 60_000 });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await tick();
  host.send({ type: "subscribe_cards", subId: "cards", after: null });
  await tick();
  const pullRequest = { host: "github.com", repository: "a/b", number: 7 };
  const cardPrs = () => frames.filter((f) => f.type === "card_changed" && f.card.id === "t-copy").at(-1);
  host.send({ type: "link_thread_pull_request", reqId: "link", clientRequestId: "link", threadId: "t-copy", pullRequest } as ClientFrame);
  await tick();
  expect(cardPrs()).toMatchObject({ card: { pullRequests: [{ host: "github.com", repository: "a/b", number: 7, state: "open" }] } });
  host.send({ type: "unlink_thread_pull_request", reqId: "unlink", clientRequestId: "unlink", threadId: "t-copy", pullRequest } as ClientFrame);
  await tick();
  const after = cardPrs();
  expect(after?.type === "card_changed" ? after.card.pullRequests ?? [] : null).toEqual([]);
  host.close();
});

it("advertises comment deletion alongside viewed-file support in the demo", async () => {
  const world = demoWorld();
  world.forgePullRequests = demoForgePullRequests("2026-12-07T00:00:00Z");
  const host = new FakeHost(world);
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await tick();
  const pullRequest = { host: "github.com", repository: "goat-si/goat", number: 7712 };
  host.send({ type: "pull_request_capabilities", reqId: "caps", clientRequestId: "caps", cwd: "/demo/web-dashboard", pullRequest } as ClientFrame);
  host.send({ type: "pull_request_viewed_files", reqId: "viewed", clientRequestId: "viewed", cwd: "/demo/web-dashboard", pullRequest } as ClientFrame);
  await tick();
  const actions = ["cancel-workflow-run", "approve-deployment", "reject-deployment", "dismiss-review", "rerun-failed-checks", "rerun-all-checks", "dispatch-workflow", "enqueue-merge-queue", "dequeue-merge-queue", "approve-workflows"];
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "caps")).toMatchObject({ ok: true, value: { pullRequestCapabilities: { capabilities: { diff: true, deleteComment: true, viewedFiles: "host", actions }, viewerPermissions: { comment: true, requestReviewers: false, actions } } } });
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "viewed")).toMatchObject({ ok: true, value: { pullRequestViewedFiles: { files: expect.any(Array) } } });
  host.close();
});

it("binds demo deployment reviews to the current head and clears the pending review", async () => {
  const world = demoWorld();
  const scene = demoForgePullRequests("2026-12-07T00:00:00Z");
  world.forgePullRequests = scene;
  const host = new FakeHost(world);
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  const pullRequest = { host: "github.com", repository: "goat-si/goat", number: 7712 };
  const headSha = scene.details[7712]?.headSha;
  expect(headSha).toBeTruthy();
  await tick();
  host.send({ type: "pull_request_deployments", reqId: "read", clientRequestId: "read", cwd: "/demo/web-dashboard", pullRequest } as ClientFrame);
  await tick();
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "read")).toMatchObject({ ok: true, value: { pullRequestDeployments: { headSha, pendingReviews: [{ runId: 1, canApprove: true }] } } });
  host.send({ type: "pull_request_run_action", reqId: "wrong", clientRequestId: "wrong", cwd: "/demo/web-dashboard", pullRequest, input: { action: "approve-deployment", headSha: "wrong", runId: 1, environmentIds: [42] } } as ClientFrame);
  await tick();
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "wrong")).toMatchObject({ ok: false });
  host.send({ type: "pull_request_run_action", reqId: "approve", clientRequestId: "approve", cwd: "/demo/web-dashboard", pullRequest, input: { action: "approve-deployment", headSha, runId: 1, environmentIds: [42] } } as ClientFrame);
  await tick();
  host.send({ type: "pull_request_deployments", reqId: "after", clientRequestId: "after", cwd: "/demo/web-dashboard", pullRequest } as ClientFrame);
  await tick();
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "approve")).toMatchObject({ ok: true });
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "after")).toMatchObject({ ok: true, value: { pullRequestDeployments: { pendingReviews: [] } } });
  host.close();
});

it("serves the configured demo issue only for its exact repository and number", async () => {
  const world = demoWorld(); world.forgePullRequests = demoForgePullRequests("2026-12-07T00:00:00Z");
  const host = new FakeHost(world); const frames: HostFrame[] = []; host.onFrame((frame) => frames.push(frame)); await tick();
  host.send({ type: "issue_get", reqId: "issue", clientRequestId: "issue", cwd: "/demo/web-dashboard", issue: { host: "github.com", repository: "goat-si/goat", number: 7688 } } as ClientFrame);
  host.send({ type: "issue_get", reqId: "other", clientRequestId: "other", cwd: "/demo/web-dashboard", issue: { host: "github.com", repository: "other/repo", number: 7688 } } as ClientFrame); await tick();
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "issue")).toMatchObject({ ok: true, value: { issue: { title: "Keep provider caches isolated" } } });
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "other")).toMatchObject({ ok: false });
  host.close();
});

it("serves the demo issue only for its own repository", async () => {
  const world = demoWorld();
  world.forgePullRequests = demoForgePullRequests("2026-12-07T00:00:00Z");
  const host = new FakeHost(world);
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await tick();
  const issue = { host: "github.com", repository: "goat-si/goat", number: 7688 };
  host.send({ type: "subscribe_host_status", subId: "status" } as ClientFrame);
  host.send({ type: "issue_get", reqId: "issue", clientRequestId: "issue", cwd: "/demo/web-dashboard", issue } as ClientFrame);
  host.send({ type: "issue_get", reqId: "foreign", clientRequestId: "foreign", cwd: "/demo/web-dashboard", issue: { ...issue, repository: "elsewhere/repo" } } as ClientFrame);
  host.send({ type: "issue_search", reqId: "search", clientRequestId: "search", cwd: world.forgePullRequests.cwd ?? "/demo/web-dashboard", input: { state: "open", query: "cache", labels: ["bug"], assignedToMe: false, page: 1 } } as ClientFrame);
  await tick();
  expect(frames.find((frame) => frame.type === "host_status")).toMatchObject({ pullRequestMethods: expect.arrayContaining(["issue_get", "issue_comments", "issue_search"]) });
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "issue")).toMatchObject({ ok: true, value: { issue: { title: "Keep provider caches isolated" } } });
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "foreign")).toMatchObject({ ok: false });
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "search")).toMatchObject({ ok: true, value: { issueSearch: { items: [{ number: 7688 }] } } });
  host.close();
});

it("serves bounded issue capabilities and applies one demo issue comment", async () => {
  const world = demoWorld(); world.forgePullRequests = demoForgePullRequests("2026-12-07T00:00:00Z");
  const host = new FakeHost(world); const frames: HostFrame[] = []; host.onFrame((frame) => frames.push(frame)); await tick();
  const issue = { host: "github.com", repository: "goat-si/goat", number: 7688 };
  host.send({ type: "issue_write", reqId: "caps", clientRequestId: "caps", cwd: "/demo/web-dashboard", issue, input: { kind: "capabilities" } } as ClientFrame);
  host.send({ type: "issue_write", reqId: "comment", clientRequestId: "comment", cwd: "/demo/web-dashboard", issue, expectedAccountId: "demo-viewer", input: { kind: "comment", body: "hello" } } as ClientFrame);
  await tick();
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "caps")).toMatchObject({ ok: true, value: { issueWrite: { kind: "capabilities", accountId: "demo-viewer", comment: true } } });
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "comment")).toMatchObject({ ok: true, value: { issueWrite: { kind: "applied" } } });
  expect(world.forgePullRequests.issues?.find((item) => item.number === 7688)?.commentCount).toBe(2);
  expect(world.forgePullRequests.issueComments?.[7688]?.items.at(-1)?.body).toBe("hello");
  host.close();
});

it("rechecks demo-created issues using the viewer and creation time", async () => {
  const world = demoWorld(); world.forgePullRequests = demoForgePullRequests("2026-12-07T00:00:00Z");
  const host = new FakeHost(world); const frames: HostFrame[] = []; host.onFrame((frame) => frames.push(frame)); await tick();
  const cwd = world.forgePullRequests.cwd ?? "/demo/web-dashboard";
  const issue = { host: "github.com", repository: "goat-si/goat", number: 1 };
  host.send({ type: "issue_write", reqId: "create", clientRequestId: "create", cwd, issue, expectedAccountId: "demo-viewer", input: { kind: "create", title: "Recheck demo", body: "" } } as ClientFrame);
  await tick();
  const created = frames.find((frame) => frame.type === "command_result" && frame.reqId === "create");
  expect(created).toMatchObject({ ok: true, value: { issueWrite: { kind: "created" } } });
  const number = world.forgePullRequests.issues?.find((value) => value.title === "Recheck demo")?.number;
  expect(number).toBeDefined();
  host.send({ type: "issue_write", reqId: "close", clientRequestId: "close", cwd, issue: { ...issue, number }, expectedAccountId: "demo-viewer", input: { kind: "state", state: "closed", stateReason: "completed" } } as ClientFrame);
  await tick();
  const input = { state: "open", query: "", labels: [], assignedToMe: false, page: 1, createdSince: new Date(Math.floor((Date.now() - 120_000) / 1000) * 1000).toISOString().replace(".000Z", "Z"), expectedAccountId: "demo-viewer", expectedHost: "github.com", expectedRepository: "goat-si/goat" };
  host.send({ type: "issue_search", reqId: "recheck", clientRequestId: "recheck", cwd, input } as ClientFrame);
  host.send({ type: "issue_search", reqId: "wrong-viewer", clientRequestId: "wrong-viewer", cwd, input: { ...input, expectedAccountId: "other" } } as ClientFrame);
  await tick();
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "recheck")).toMatchObject({ ok: true, value: { issueSearch: { incomplete: false, items: [{ number, title: "Recheck demo", state: "closed" }] } } });
  expect(frames.find((frame) => frame.type === "command_result" && frame.reqId === "wrong-viewer")).toMatchObject({ ok: false });
  host.close();
});
