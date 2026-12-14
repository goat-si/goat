import { EnvironmentId, ProjectId, WS_METHODS, ORCHESTRATION_V2_WS_METHODS } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { describe, expect, it } from "vite-plus/test";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import { isUnknownRequestTagError } from "../hubNodes.ts";
import { goat2Methods, makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";

// PR reads are enabled when host_status advertises their individual wire commands.
const SERVED = {
  "pullRequests.list": "pull_request_list",
  "pullRequests.filterOptions": "pull_request_list",
  "pullRequests.summary": "pull_request_get",
  "pullRequests.detail": "pull_request_get",
  "pullRequests.preview": "pull_request_get",
  "pullRequests.checks": "pull_request_get",
  "pullRequests.invalidate": "refresh flag on the next pull_request_get",
  "pullRequests.subscribeRefreshes": "subscribe_pull_request_refreshes",
  "pullRequests.filesViewed": "pull_request_viewed_files",
  "pullRequests.setFilesViewed": "pull_request_set_file_viewed",
  "pullRequests.activity": "pull_request_timeline",
  "pullRequests.diffFileContents": "pull_request_diff_file_contents",
  "pullRequests.linkedThreads": "pull_request_linked_threads",
  "pullRequests.runAction": "pull_request_run_action",
  "pullRequests.update": "pull_request_update",
  "pullRequests.comment": "pull_request_comment",
  "pullRequests.updateComment": "pull_request_update_comment",
  "pullRequests.submitReview": "pull_request_submit_review",
  "pullRequests.replyToThread": "pull_request_reply_thread",
  "pullRequests.setThreadResolution": "pull_request_set_thread_resolution",
  "pullRequests.setReaction": "pull_request_set_reaction",
  "pullRequests.requestReviewers": "pull_request_request_reviewers",
  "pullRequests.setLabels": "pull_request_set_labels",
  "pullRequests.reviewerCandidates": "pull_request_reviewer_candidates",
  "pullRequests.labelCandidates": "pull_request_label_candidates",
} as const;

const prMethods = Object.values(WS_METHODS).filter((method) => method.startsWith("pullRequests."));
const unsupported = prMethods.filter((method) => !(method in SERVED));

function makePrepared(): PreparedConnection {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  return {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
}

describe("phone pull request actions on a GOAT 2 host", () => {
  it("dispatches PR checkout only when its command is advertised", async () => {
    const expected = { pullRequest: { number: 7, title: "Fix", url: "https://github.com/a/b/pull/7", baseBranch: "main", headBranch: "fix", state: "open" }, branch: "fix", worktreePath: null, isOnPullRequestHead: true };
    const host = makeHostDouble({ command: (frame) => frame.type === "git_prepare_pull_request_thread" ? { type: "command_result", ok: true, value: { gitPreparePullRequestThread: expected } } : undefined });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false, subscribeProvidersOnConnect: false });
      yield* session.ready;
      host.push({ type: "host_status", subId: "status" });
      const input = { cwd: "/repo", reference: "7", mode: "local" as const };
      const off = yield* Effect.flip(session.client[WS_METHODS.gitPreparePullRequestThread](input));
      host.push({ type: "host_status", subId: "status", pullRequestMethods: ["git_prepare_pull_request_thread"] });
      const on = yield* session.client[WS_METHODS.gitPreparePullRequestThread](input);
      return { off, on };
    })));
    expect(isUnknownRequestTagError(result.off, WS_METHODS.gitPreparePullRequestThread)).toBe(true);
    expect(result.on).toEqual(expected);
  });
  it("gates viewed reads and ordered per-file writes on the two advertised commands", async () => {
    const at = "2026-11-01T00:00:00Z";
    const viewed = { files: [{ path: "one", state: "viewed" as const }], truncated: true };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 0 } }],
        subscribe_projects: [{ type: "projects", projects: [{ id: "p", title: "P", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) => frame.type === "pull_request_viewed_files"
        ? { type: "command_result", ok: true, value: { pullRequestViewedFiles: viewed } }
        : { type: "command_result", ok: true },
    });
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false, subscribeProvidersOnConnect: false });
      yield* session.ready;
      yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(Stream.filter((item) => item.kind === "snapshot"), Stream.runHead);
      const ref = { projectId: ProjectId.make("p"), repository: "a/b", number: 7 };
      const files = [{ path: "one", viewed: false }, { path: "two", viewed: true }];
      const write = { ...ref, expectedAccountId: "actor", files };
      host.push({ type: "host_status", subId: "status", pullRequestMethods: ["pull_request_viewed_files"] });
      expect(yield* session.client[WS_METHODS.pullRequestsFilesViewed](ref)).toEqual(viewed);
      const denied = yield* Effect.flip(session.client[WS_METHODS.pullRequestsSetFilesViewed](write));
      expect(isUnknownRequestTagError(denied, WS_METHODS.pullRequestsSetFilesViewed)).toBe(true);
      host.push({ type: "host_status", subId: "status", pullRequestMethods: ["pull_request_set_file_viewed"] });
      yield* session.client[WS_METHODS.pullRequestsSetFilesViewed](write);
      const frames = host.sent.filter((f) => f.type === "pull_request_set_file_viewed");
      expect(frames.map((f) => f.input)).toEqual(files.map((file) => ({ ...file, expectedAccountId: "actor" })));
      expect(new Set(frames.map((f) => f.clientRequestId)).size).toBe(2);
    })));
  });
  it("immediately dispatches a PR read when status already advertises it", async () => {
    const at = "2026-11-01T00:00:00Z";
    const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 0 } }],
        subscribe_projects: [{ type: "projects", projects: [{ id: "p", title: "P", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) => frame.type === "pull_request_timeline" ? { type: "command_result", ok: true, value: { pullRequestTimeline: activity } } : undefined,
    });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false, subscribeProvidersOnConnect: false });
      yield* session.ready;
      yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(Stream.filter((item) => item.kind === "snapshot"), Stream.runHead, Effect.map(Option.getOrThrow));
      host.push({ type: "host_status", subId: "status", pullRequestMethods: ["pull_request_timeline"] });
      return yield* session.client[WS_METHODS.pullRequestsActivity]({ projectId: ProjectId.make("p"), host: "github.com", repository: "a/b", number: 7 });
    })));
    expect(result).toEqual(activity);
  });
  it("waits for delayed host status before dispatching an early PR read", async () => {
    const at = "2026-11-01T00:00:00Z";
    const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 0 } }],
        subscribe_projects: [{ type: "projects", projects: [{ id: "p", title: "P", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) => frame.type === "pull_request_timeline" ? { type: "command_result", ok: true, value: { pullRequestTimeline: activity } } : undefined,
    });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false, subscribeProvidersOnConnect: false });
      yield* session.ready;
      yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(Stream.filter((item) => item.kind === "snapshot"), Stream.runHead, Effect.map(Option.getOrThrow));
      const call = yield* Effect.forkChild(session.client[WS_METHODS.pullRequestsActivity]({ projectId: ProjectId.make("p"), host: "github.com", repository: "a/b", number: 7 }));
      yield* Effect.yieldNow;
      host.push({ type: "host_status", subId: "status", pullRequestMethods: ["pull_request_timeline"] });
      return yield* Fiber.join(call);
    })));
    expect(result).toEqual(activity);
  });
  it("reports a retryable timeout and succeeds on the same session when status arrives late", async () => {
    const at = "2026-11-01T00:00:00Z";
    const activity = { comments: [], commentCount: 0, commentsTruncated: false, reviewThreads: [], commits: [] };
    const host = makeHostDouble({
      subscriptions: {
        subscribe_cards: [{ type: "cards_caught_up", cursor: { epoch: "e", cardSeq: 0 } }],
        subscribe_projects: [{ type: "projects", projects: [{ id: "p", title: "P", workspaceRoot: "/repo", defaultModelSelection: null, scripts: [], createdAt: at, updatedAt: at, deletedAt: null }] }],
        subscribe_inbox: [{ type: "inbox", items: [] }],
      },
      command: (frame) => frame.type === "pull_request_timeline" ? { type: "command_result", ok: true, value: { pullRequestTimeline: activity } } : undefined,
    });
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false, subscribeProvidersOnConnect: false });
      yield* session.ready;
      yield* session.client[ORCHESTRATION_V2_WS_METHODS.subscribeShell]({}).pipe(Stream.filter((item) => item.kind === "snapshot"), Stream.runHead, Effect.map(Option.getOrThrow));
      const input = { projectId: ProjectId.make("p"), host: "github.com", repository: "a/b", number: 7 };
      const error = yield* Effect.flip(session.client[WS_METHODS.pullRequestsActivity](input));
      host.push({ type: "host_status", subId: "status", pullRequestMethods: ["pull_request_timeline"] });
      const retry = yield* session.client[WS_METHODS.pullRequestsActivity](input);
      return { error, retry };
    })));
    expect(isUnknownRequestTagError(result.error, "pullRequests.activity")).toBe(false);
    expect(result.error).toMatchObject({ _tag: "ConnectionTransientError", reason: "session-pending", retryable: true });
    expect(result.retry).toEqual(activity);
  });
  it("enables a PR read only while its command is advertised", async () => {
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble();
      const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false, subscribeProvidersOnConnect: false });
      yield* session.ready;
      host.push({ type: "host_status", subId: "status" });
      const client = session.client as unknown as Record<string, (input: unknown) => Effect.Effect<unknown, unknown>>;
      const input = { projectId: ProjectId.make("missing"), host: "github.com", repository: "a/b", number: 7 };
      const off = yield* Effect.flip(client["pullRequests.activity"]!(input));
      host.push({ type: "host_status", subId: "status", pullRequestMethods: ["pull_request_timeline"] });
      const on = yield* Effect.flip(client["pullRequests.activity"]!(input));
      host.push({ type: "host_status", subId: "status" });
      const removed = yield* Effect.flip(client["pullRequests.activity"]!(input));
      return { off, on, removed };
    })));
    expect(isUnknownRequestTagError(result.off, "pullRequests.activity")).toBe(true);
    expect(isUnknownRequestTagError(result.on, "pullRequests.activity")).toBe(false);
    expect(isUnknownRequestTagError(result.removed, "pullRequests.activity")).toBe(true);
  });
  it("enables PR comments only while the host advertises the write", async () => {
    const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const host = makeHostDouble();
      const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, { recordIdentity: false, subscribeProvidersOnConnect: false });
      yield* session.ready;
      const client = session.client as unknown as Record<string, (input: unknown) => Effect.Effect<unknown, unknown>>;
      const input = { projectId: ProjectId.make("missing"), host: "github.com", repository: "a/b", number: 7, body: "hello" };
      host.push({type: "host_status", subId: "status"});
      const off = yield* Effect.flip(client["pullRequests.comment"]!(input));
      host.push({type: "host_status", subId: "status", pullRequestMethods: ["pull_request_comment"]});
      const on = yield* Effect.flip(client["pullRequests.comment"]!(input));
      host.push({type: "host_status", subId: "status"});
      const removed = yield* Effect.flip(client["pullRequests.comment"]!(input));
      return {off, on, removed};
    })));
    expect(isUnknownRequestTagError(result.off, "pullRequests.comment")).toBe(true);
    expect(isUnknownRequestTagError(result.on, "pullRequests.comment")).toBe(false);
    expect(isUnknownRequestTagError(result.removed, "pullRequests.comment")).toBe(true);
  });
  it("registers the PR methods the host can offer phones", () => {
    const registered = prMethods.filter((method) => method in goat2Methods).toSorted();
    expect(registered).toEqual(Object.keys(SERVED).toSorted());
    expect(unsupported.length).toBeGreaterThan(0);
    // Diff is an adapter-only tag and is not in the v1 WS_METHODS catalog.
    expect(goat2Methods["pullRequests.diff"]).toBeDefined();
  });

  it("fails every other pull request method with the unknown-method error the phone screens detect", async () => {
    const failures = await Effect.runPromise(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({ command: () => undefined });
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;
          const client = session.client as unknown as Record<
            string,
            (input: unknown) => Effect.Effect<unknown, unknown> | Stream.Stream<unknown, unknown>
          >;
          const results: Array<{ method: string; detected: boolean; message: string }> = [];
          for (const method of unsupported) {
            const call = client[method]!({});
            const effect = Stream.isStream(call) ? Stream.runDrain(call) : call;
            const error = yield* Effect.flip(effect);
            results.push({
              method,
              detected: isUnknownRequestTagError(error, method),
              message: (error as Error).message,
            });
          }
          return results;
        }),
      ),
    );
    for (const failure of failures) {
      expect(failure.detected, failure.method).toBe(true);
      expect(failure.message).toContain(`Method "${failure.method}" is not supported by this host`);
    }
    expect(failures.map((failure) => failure.method).toSorted()).toEqual(unsupported.toSorted());
  });
});
