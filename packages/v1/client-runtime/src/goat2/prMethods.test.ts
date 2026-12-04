import { describe, expect, it } from "@effect/vitest";
import {
  ProjectId,
  PullRequestOperationError,
  PullRequestUnavailableError,
} from "@goat/contracts";
import type { AgentSurfaceErrorCode } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import {
  getGoat2PullRequestDetail,
  getGoat2PullRequestFilterOptions,
  getGoat2PullRequestSummary,
  getGoat2ThreadPullRequest,
  listGoat2PullRequests,
} from "./prMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { recordGoat2ProjectRoot } from "./threadRegistry.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);

const SAMPLE_PR_SUMMARY = {
  host: "github.com",
  repository: "acme/app",
  number: 42,
  url: "https://github.com/acme/app/pull/42",
  state: "open",
  title: "Add feature",
  headBranch: "feat/x",
  baseBranch: "main",
  isDraft: false,
  updatedAt: "2026-12-03T12:00:00Z",
  syncedAt: "2026-12-03T12:00:00Z",
  author: { login: "alice", name: "Alice", avatarUrl: null },
} as const;

describe("GOAT 2 pull request lookup error classification", () => {
  it("skips non-repository projects without reporting lookup errors alongside valid repositories", async () => {
    const refreshes: Array<boolean | undefined> = [];
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "pull_request_list") {
                refreshes.push(frame.refresh);
                if (frame.cwd === "/work/notes") {
                  return {
                    type: "command_result",
                    ok: false,
                    error: {
                      code: "unavailable",
                      reason: "no_repository",
                      message: "No supported repository origin found.",
                      retryable: false,
                    },
                  };
                }
                return {
                  type: "command_result",
                  ok: true,
                  value: {
                    pullRequestList: {
                      scopeId: "scope-1",
                      host: "github.com",
                      repository: "acme/app",
                      items: [SAMPLE_PR_SUMMARY],
                      truncated: false,
                      continues: false,
                    },
                  },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          host.push({ type: "host_status", subId: "status", pullRequestMethods: ["pull_request_list"] });
          recordGoat2ProjectRoot(wire, "proj-repo", "/work/app");
          recordGoat2ProjectRoot(wire, "proj-notes", "/work/notes");

          return yield* listGoat2PullRequests(wire, { state: "open" });
        }),
      ),
    );

    expect(result.entries).toHaveLength(1);
    expect(result.entries[0]?.number).toBe(42);
    expect(result.providers).toHaveLength(1);
    expect(result.errors).toEqual([]);
    expect(refreshes).toEqual([true, true]);
  });

  it("returns an empty non-error listing with no providers when every project is not a repository", async () => {
    const refreshes: Array<boolean | undefined> = [];
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "pull_request_list") {
                refreshes.push(frame.refresh);
                return {
                  type: "command_result",
                  ok: false,
                  error: {
                    code: "unavailable",
                    reason: "no_repository",
                    message: "No supported repository origin found.",
                    retryable: false,
                  },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          recordGoat2ProjectRoot(wire, "proj-notes", "/work/notes");

          const list = yield* listGoat2PullRequests(wire, {
            state: "all",
            projectId: ProjectId.make("proj-notes"),
          });
          const filters = yield* getGoat2PullRequestFilterOptions(wire, {
            kind: "references",
            projectId: ProjectId.make("proj-notes"),
          });
          return { list, filters };
        }),
      ),
    );

    expect(result.list.entries).toEqual([]);
    expect(result.list.providers).toEqual([]);
    expect(result.list.errors).toEqual([]);
    expect(result.filters.references).toEqual([]);
    expect(refreshes.every((refresh) => refresh === undefined)).toBe(true);
  });

  it("fails with the host reason when all repository lookups fail instead of returning an empty state", async () => {
    const checkFailure = (error: {
      readonly code: AgentSurfaceErrorCode;
      readonly reason: string;
      readonly message: string;
    }) =>
      run(
        Effect.scoped(
          Effect.gen(function* () {
            const host = makeHostDouble({
              command: (frame) =>
                frame.type === "pull_request_list"
                  ? {
                      type: "command_result",
                      ok: false,
                      error: { ...error, retryable: false },
                    }
                  : undefined,
            });
            const wire = yield* makeGoat2Wire(host.socket);
            yield* wire.hello;
            recordGoat2ProjectRoot(wire, "proj-repo", "/work/app");
            const listErr = yield* Effect.flip(listGoat2PullRequests(wire, { state: "open" }));
            const filterErr = yield* Effect.flip(
              getGoat2PullRequestFilterOptions(wire, { kind: "authors" }),
            );
            return { listErr, filterErr };
          }),
        ),
      );

    const unauth = await checkFailure({
      code: "unauthenticated",
      reason: "authentication_required",
      message: "Forge authentication required",
    });
    expect(unauth.listErr).toBeInstanceOf(PullRequestUnavailableError);
    expect(unauth.listErr).toMatchObject({
      reason: "cli-unauthenticated",
      requirement: "Forge authentication required",
    });
    expect(unauth.listErr.message).toBe("Forge authentication required");
    expect(unauth.filterErr).toBeInstanceOf(PullRequestUnavailableError);

    const rateLimited = await checkFailure({
      code: "resource_exhausted",
      reason: "rate_limited",
      message: "Forge rate limit reached",
    });
    expect(rateLimited.listErr).toBeInstanceOf(PullRequestOperationError);
    expect(rateLimited.listErr.message).toContain("Forge rate limit reached");
    expect(rateLimited.filterErr).toBeInstanceOf(PullRequestOperationError);

    const forbidden = await checkFailure({
      code: "permission_denied",
      reason: "forbidden",
      message: "Forge access forbidden",
    });
    expect(forbidden.listErr).toBeInstanceOf(PullRequestOperationError);
    expect(forbidden.listErr.message).toContain("Forge access forbidden");
  });

  it("treats a missing pullRequestList payload as a lookup failure instead of an empty repository", async () => {
    const err = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) =>
              frame.type === "pull_request_list"
                ? { type: "command_result", ok: true, value: {} }
                : undefined,
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          recordGoat2ProjectRoot(wire, "proj-repo", "/work/app");
          return yield* Effect.flip(listGoat2PullRequests(wire, { state: "open" }));
        }),
      ),
    );
    expect(err).toBeInstanceOf(PullRequestOperationError);
    expect(err.message).toContain("Host did not return a pull request list");
  });

  it("keeps partial lookup errors alongside healthy repos while still dropping no_repository", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type !== "pull_request_list") return undefined;
              if (frame.cwd === "/work/notes") {
                return {
                  type: "command_result",
                  ok: false,
                  error: {
                    code: "unavailable",
                    reason: "no_repository",
                    message: "No supported repository origin found.",
                    retryable: false,
                  },
                };
              }
              if (frame.cwd === "/work/private") {
                return {
                  type: "command_result",
                  ok: false,
                  error: {
                    code: "resource_exhausted",
                    reason: "rate_limited",
                    message: "Forge rate limit reached",
                    retryable: true,
                  },
                };
              }
              return {
                type: "command_result",
                ok: true,
                value: {
                  pullRequestList: {
                    scopeId: "scope-1",
                    host: "github.com",
                    repository: "acme/app",
                    items: [],
                    truncated: false,
                    continues: false,
                  },
                },
              };
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          recordGoat2ProjectRoot(wire, "proj-empty-repo", "/work/app");
          recordGoat2ProjectRoot(wire, "proj-notes", "/work/notes");
          recordGoat2ProjectRoot(wire, "proj-private", "/work/private");
          return yield* listGoat2PullRequests(wire, { state: "open" });
        }),
      ),
    );

    expect(result.providers).toHaveLength(1);
    expect(result.entries).toEqual([]);
    expect(result.errors).toEqual([
      {
        projectId: ProjectId.make("proj-private"),
        projectTitle: "private",
        message: "Forge rate limit reached",
      },
    ]);
  });

  it("preserves host failure reasons on PR summary/detail/thread reads and treats thread no_repository as no PR", async () => {
    const result = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const host = makeHostDouble({
            command: (frame) => {
              if (frame.type === "pull_request_get" && frame.includeDetail) {
                return {
                  type: "command_result",
                  ok: false,
                  error: {
                    code: "unavailable",
                    reason: "not_available",
                    message: "Workspace folder is unavailable.",
                    retryable: false,
                  },
                };
              }
              if (frame.type === "pull_request_get" && !frame.includeDetail) {
                return {
                  type: "command_result",
                  ok: false,
                  error: {
                    code: "permission_denied",
                    reason: "forbidden",
                    message: "Forge access forbidden",
                    retryable: false,
                  },
                };
              }
              if (frame.type === "thread_pull_request") {
                if (frame.threadId === "t-non-repo") {
                  return {
                    type: "command_result",
                    ok: false,
                    error: {
                      code: "unavailable",
                      reason: "no_repository",
                      message: "No supported repository origin found.",
                      retryable: false,
                    },
                  };
                }
                return {
                  type: "command_result",
                  ok: false,
                  error: {
                    code: "timeout",
                    reason: "timeout",
                    message: "Forge lookup timed out",
                    retryable: true,
                  },
                };
              }
              return undefined;
            },
          });
          const wire = yield* makeGoat2Wire(host.socket);
          yield* wire.hello;
          recordGoat2ProjectRoot(wire, "proj-1", "/work/app");
          const ref = { projectId: ProjectId.make("proj-1"), repository: "acme/app", number: 7 };
          const detailErr = yield* Effect.flip(getGoat2PullRequestDetail(wire, ref));
          const summaryErr = yield* Effect.flip(getGoat2PullRequestSummary(wire, ref));
          const nonRepoThread = yield* getGoat2ThreadPullRequest(wire, { threadId: "t-non-repo" });
          const failedThread = yield* Effect.flip(
            getGoat2ThreadPullRequest(wire, { threadId: "t-failed" }),
          );
          return { detailErr, summaryErr, nonRepoThread, failedThread };
        }),
      ),
    );

    expect(result.detailErr).toBeInstanceOf(PullRequestOperationError);
    expect(result.detailErr.message).toContain("Workspace folder is unavailable.");
    expect(result.summaryErr).toBeInstanceOf(PullRequestOperationError);
    expect(result.summaryErr.message).toContain("Forge access forbidden");
    expect(result.nonRepoThread).toBeNull();
    expect(result.failedThread).toBeInstanceOf(PullRequestOperationError);
    expect(result.failedThread.message).toContain("Forge lookup timed out");
  });
});

it("refreshes an invalidated reference once without sending an invalidation frame", async () => {
  const { registerGoat2PrMethods } = await import("./prMethods.ts");
  const { WS_METHODS } = await import("@goat/contracts");
  const host = makeHostDouble({ command: (frame) => frame.type === "pull_request_get"
    ? { type: "command_result", ok: true, value: { pullRequest: SAMPLE_PR_SUMMARY } }
    : undefined });
  await run(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    yield* wire.hello;
    recordGoat2ProjectRoot(wire, "proj-1", "/work/app");
    const ref = { projectId: ProjectId.make("proj-1"), repository: "acme/app", number: 42 };
    yield* registerGoat2PrMethods()[WS_METHODS.pullRequestsInvalidate](wire, { reference: ref });
    yield* getGoat2PullRequestSummary(wire, ref);
    yield* getGoat2PullRequestSummary(wire, ref);
  })));
  expect(host.sent.map((frame) => frame.type)).toEqual(["pull_request_get", "pull_request_get"]);
  expect(host.sent[0]).toMatchObject({ refresh: true });
  expect(host.sent[1]).not.toHaveProperty("refresh");
});

it("classifies the host's unconfigured forge service as unsupported", async () => {
  const error = await run(Effect.scoped(Effect.gen(function* () {
    const host = makeHostDouble({ command: () => ({ type: "command_result", ok: false, error: {
      code: "unavailable", reason: "not_available", message: "forge service is not configured on this host", retryable: false,
    } }) });
    const wire = yield* makeGoat2Wire(host.socket);
    yield* wire.hello;
    recordGoat2ProjectRoot(wire, "proj-1", "/work/app");
    return yield* Effect.flip(getGoat2PullRequestSummary(wire, { projectId: ProjectId.make("proj-1"), repository: "acme/app", number: 42 }));
  })));
  expect(error).toMatchObject({ _tag: "PullRequestUnavailableError", reason: "provider-unsupported" });
});

it("handles global and files-viewed invalidations per wire and reference", async () => {
  const { registerGoat2PrMethods } = await import("./prMethods.ts");
  const { WS_METHODS } = await import("@goat/contracts");
  const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: { pullRequest: SAMPLE_PR_SUMMARY } }) });
  await run(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    yield* wire.hello;
    recordGoat2ProjectRoot(wire, "proj-1", "/work/app");
    const ref = { projectId: ProjectId.make("proj-1"), repository: "acme/app", number: 42 };
    const invalidate = registerGoat2PrMethods()[WS_METHODS.pullRequestsInvalidate];
    yield* invalidate(wire, { reference: ref, filesViewedOnly: true });
    yield* getGoat2PullRequestSummary(wire, ref);
    yield* invalidate(wire, {});
    yield* getGoat2PullRequestSummary(wire, ref);
    yield* getGoat2PullRequestSummary(wire, ref);
    yield* getGoat2PullRequestSummary(wire, { ...ref, number: 43 });
    yield* invalidate(wire, { reference: ref });
    yield* getGoat2PullRequestSummary(wire, ref);
  })));
  expect(host.sent.map((frame) => "refresh" in frame ? frame.refresh : undefined)).toEqual([undefined, true, undefined, true, true]);
});

it("matches an invalidation with the default host to an explicit default-host read", async () => {
  const { registerGoat2PrMethods } = await import("./prMethods.ts");
  const { WS_METHODS } = await import("@goat/contracts");
  const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: { pullRequest: SAMPLE_PR_SUMMARY } }) });
  await run(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    yield* wire.hello;
    recordGoat2ProjectRoot(wire, "proj-1", "/work/app");
    const ref = { projectId: ProjectId.make("proj-1"), repository: "acme/app", number: 42 };
    yield* registerGoat2PrMethods()[WS_METHODS.pullRequestsInvalidate](wire, { reference: ref });
    yield* getGoat2PullRequestSummary(wire, { ...ref, host: "github.com" });
  })));
  expect(host.sent[0]).toMatchObject({ refresh: true });
});

it("ends a refresh-everything request once its memory is full instead of refreshing again", async () => {
  const { registerGoat2PrMethods } = await import("./prMethods.ts");
  const { WS_METHODS } = await import("@goat/contracts");
  const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: { pullRequest: SAMPLE_PR_SUMMARY } }) });
  await run(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket);
    yield* wire.hello;
    recordGoat2ProjectRoot(wire, "proj-1", "/work/app");
    const ref = (number: number) => ({ projectId: ProjectId.make("proj-1"), repository: "acme/app", number });
    yield* registerGoat2PrMethods()[WS_METHODS.pullRequestsInvalidate](wire, {});
    for (let number = 1; number <= 513; number += 1) yield* getGoat2PullRequestSummary(wire, ref(number));
    yield* getGoat2PullRequestSummary(wire, ref(1));
  })));
  const refreshed = host.sent.map((frame) => "refresh" in frame && frame.refresh === true);
  expect(refreshed.slice(0, 513).every(Boolean)).toBe(true);
  expect(refreshed[513]).toBe(false);
});

describe("GOAT 2 pull request refresh after an invalidation", () => {
  const ref = { projectId: ProjectId.make("proj-1"), repository: "acme/app", number: 42 };
  const ok = (reqId: string) => ({ type: "command_result", ok: true, value: { pullRequest: SAMPLE_PR_SUMMARY }, reqId });

  it("matches host and repository regardless of case, as routing does", async () => {
    const { registerGoat2PrMethods } = await import("./prMethods.ts");
    const { WS_METHODS } = await import("@goat/contracts");
    const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: { pullRequest: SAMPLE_PR_SUMMARY } }) });
    await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      recordGoat2ProjectRoot(wire, "proj-1", "/work/app");
      yield* registerGoat2PrMethods()[WS_METHODS.pullRequestsInvalidate](wire, {
        reference: { ...ref, host: "GitHub.com", repository: "Acme/App" },
      });
      yield* getGoat2PullRequestSummary(wire, ref);
    })));
    expect(host.sent[0]).toMatchObject({ refresh: true });
  });

  it("holds a concurrent read until the refreshing read has answered", async () => {
    const { registerGoat2PrMethods } = await import("./prMethods.ts");
    const { WS_METHODS } = await import("@goat/contracts");
    const host = makeHostDouble({ command: (frame) => (frame.type === "pull_request_get" && "refresh" in frame ? undefined : { type: "command_result", ok: true, value: { pullRequest: SAMPLE_PR_SUMMARY } }) });
    const sentWhileRefreshing = await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      recordGoat2ProjectRoot(wire, "proj-1", "/work/app");
      yield* registerGoat2PrMethods()[WS_METHODS.pullRequestsInvalidate](wire, { reference: ref });
      const first = yield* Effect.forkChild(getGoat2PullRequestSummary(wire, ref));
      yield* Effect.sleep("10 millis");
      const second = yield* Effect.forkChild(getGoat2PullRequestSummary(wire, ref));
      yield* Effect.sleep("10 millis");
      const sent = host.sent.length;
      const refreshing = host.sent[0];
      if (refreshing?.type !== "pull_request_get") throw new Error("expected the refreshing read first");
      host.push(ok(refreshing.reqId));
      yield* Fiber.join(first);
      yield* Fiber.join(second);
      return sent;
    })));
    expect(sentWhileRefreshing).toBe(1);
    expect(host.sent.map((frame) => "refresh" in frame)).toEqual([true, false]);
  });

  it("keeps the refresh for the next read when the refreshing read fails", async () => {
    const { registerGoat2PrMethods } = await import("./prMethods.ts");
    const { WS_METHODS } = await import("@goat/contracts");
    let calls = 0;
    const host = makeHostDouble({ command: () => (++calls === 1
      ? { type: "command_result", ok: false, error: { code: "unavailable", reason: "timeout", message: "Forge lookup timed out", retryable: true } }
      : { type: "command_result", ok: true, value: { pullRequest: SAMPLE_PR_SUMMARY } }) });
    await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      recordGoat2ProjectRoot(wire, "proj-1", "/work/app");
      yield* registerGoat2PrMethods()[WS_METHODS.pullRequestsInvalidate](wire, { reference: ref });
      yield* Effect.flip(getGoat2PullRequestSummary(wire, ref));
      yield* getGoat2PullRequestSummary(wire, ref);
      yield* getGoat2PullRequestSummary(wire, ref);
    })));
    expect(host.sent.map((frame) => "refresh" in frame)).toEqual([true, true, false]);
  });
});
