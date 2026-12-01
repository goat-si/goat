import { describe, expect, it } from "@effect/vitest";
import {
  GitCommandError,
  ORCHESTRATION_V2_WS_METHODS,
  ThreadId,
  WS_METHODS,
} from "@goat/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import {
  getGoat2FullThreadDiff,
  getGoat2TurnDiff,
  listGoat2VcsRefs,
  refreshGoat2VcsBranch,
  refreshGoat2VcsStatus,
  registerGoat2GitMethods,
  runGoat2GitStackedAction,
  subscribeGoat2VcsBranch,
  subscribeGoat2VcsStatus,
} from "./gitMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);
const scoped = <A, E>(
  fn: (host: ReturnType<typeof makeHostDouble>, wire: Wire) => Effect.Effect<A, E>,
  host = makeHostDouble(),
) =>
  Effect.scoped(
    Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* fn(host, wire);
    }),
  );

const SAMPLE_STATUS = {
  isRepo: true,
  hasPrimaryRemote: true,
  isDefaultRef: false,
  refName: "feat/mobile",
  hasUpstream: true,
  aheadCount: 2,
  behindCount: 0,
  aheadOfDefaultCount: 2,
  hasWorkingTreeChanges: true,
  workingTree: {
    rootPath: "/repo",
    files: [{ path: "src/a.ts", insertions: 5, deletions: 1 }],
    insertions: 5,
    deletions: 1,
  },
  pr: {
    host: "github.com",
    repository: "goat-si/goat",
    number: 42,
    url: "https://github.com/goat-si/goat/pull/42",
    state: "open",
    title: "Mobile wave",
    headBranch: "feat/mobile",
    baseBranch: "main",
    isDraft: false,
    updatedAt: "2026-12-01T10:00:00.000Z",
    syncedAt: "2026-12-01T10:00:01.000Z",
  },
};

describe("GOAT 2 git, vcs, and diff methods", () => {
  it("lists refs, reads/subscribes git status and branch, and runs stacked actions", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "list_refs") {
          return {
            type: "command_result",
            ok: true,
            value: {
              listRefs: {
                isAtRepositoryRoot: true,
                refs: [{ name: "main", current: true, isDefault: true, worktreePath: "/repo" }],
                isRepo: true,
                hasPrimaryRemote: true,
                nextCursor: null,
                totalCount: 1,
              },
            },
          };
        }
        if (frame.type === "git_status") {
          return { type: "command_result", ok: true, value: { gitStatus: SAMPLE_STATUS } };
        }
        if (frame.type === "git_run_action") {
          return {
            type: "command_result",
            ok: true,
            value: {
              gitAction: {
                action: frame.action,
                branch: { status: "skipped_not_requested" },
                commit: { status: "created", commitSha: "abc123", subject: "Ship it" },
                push: { status: "pushed", branch: "feat/mobile" },
                pr: { status: "created", url: "https://github.com/goat-si/goat/pull/42", number: 42 },
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });
    const result = await run(
      scoped(
        (_h, wire) =>
          Effect.gen(function* () {
            const refs = yield* listGoat2VcsRefs(wire, { cwd: "/repo", query: "ma", limit: 20 });
            const status = yield* refreshGoat2VcsStatus(wire, { cwd: "/repo" });
            const statusEvents = yield* subscribeGoat2VcsStatus(wire, { cwd: "/repo" }).pipe(
              Stream.take(1),
              Stream.runCollect,
            );
            const branchEvents = yield* subscribeGoat2VcsBranch(wire, { cwd: "/repo" }).pipe(
              Stream.take(1),
              Stream.runCollect,
            );
            const actionEvents = yield* runGoat2GitStackedAction(wire, {
              actionId: "act-1",
              cwd: "/repo",
              action: "commit_push_pr",
              commitMessage: "Ship it",
            }).pipe(Stream.runCollect);
            return { refs, status, statusEvents, branchEvents, actionEvents };
          }),
        host,
      ),
    );
    expect(result.refs.refs).toHaveLength(1);
    expect(result.status.refName).toBe("feat/mobile");
    expect(result.status.pr).toMatchObject({ number: 42, baseRef: "main", headRef: "feat/mobile", state: "open" });
    expect(result.statusEvents[0]).toMatchObject({ _tag: "snapshot", local: { refName: "feat/mobile" } });
    expect(result.branchEvents[0]).toEqual({ refName: "feat/mobile", isRepo: true });
    expect(result.actionEvents).toHaveLength(2);
    expect(result.actionEvents[0]).toMatchObject({ kind: "action_started", phases: ["commit", "push", "pr"] });
    expect(result.actionEvents[1]).toMatchObject({
      kind: "action_finished",
      result: {
        commit: { status: "created", commitSha: "abc123" },
        pr: { status: "created", url: "https://github.com/goat-si/goat/pull/42" },
        toast: { title: "Pull request created", cta: { kind: "open_pr", url: "https://github.com/goat-si/goat/pull/42" } },
      },
    });
  });

  it("reads full thread and turn diffs via vcs_diff + vcs_patch", async () => {
    const host = makeHostDouble({
      read: (frame) => {
        if (frame.type === "vcs_diff") {
          return {
            type: "vcs_diff",
            reqId: frame.reqId,
            threadId: frame.threadId,
            diff: {
              scope: frame.scope,
              state: "ready",
              from: "aaa111",
              to: "bbb222",
              files: [{ path: "src/app.ts", previousPath: null, changeType: "change", additions: 2, deletions: 1 }],
              totals: { count: 1, additions: 2, deletions: 1 },
              turns: [{ turn: 1, runId: "run-1", status: "ready", capturedAt: "2026-12-01T10:00:00.000Z" }],
            },
          };
        }
        if (frame.type === "vcs_patch") {
          return {
            type: "vcs_patch",
            reqId: frame.reqId,
            threadId: frame.threadId,
            patch: { patch: "diff --git a/src/app.ts b/src/app.ts\n+hello\n", truncated: false },
          };
        }
        return undefined;
      },
    });
    const { full, turn, sent } = await run(
      scoped(
        (h, wire) =>
          Effect.gen(function* () {
            const full = yield* getGoat2FullThreadDiff(wire, {
              threadId: ThreadId.make("t-1"),
              toTurnCount: 1,
            });
            const turn = yield* getGoat2TurnDiff(wire, {
              threadId: ThreadId.make("t-1"),
              fromTurnCount: 1,
              toTurnCount: 1,
            });
            return { full, turn, sent: h.sent };
          }),
        host,
      ),
    );
    expect(full.diff).toContain("diff --git a/src/app.ts");
    expect(turn.diff).toContain("+hello");
    expect(sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "vcs_diff", threadId: "t-1", scope: "turn", runId: "run-1" }),
        expect.objectContaining({ type: "vcs_patch", from: "aaa111", to: "bbb222", paths: ["src/app.ts"] }),
      ]),
    );
  });

  it("maps list_refs errors to GitCommandError and registers all git/diff RPC methods", async () => {
    const methods = registerGoat2GitMethods();
    expect(Object.keys(methods)).toEqual(
      expect.arrayContaining([
        WS_METHODS.vcsListRefs,
        WS_METHODS.vcsRefreshStatus,
        WS_METHODS.subscribeVcsStatus,
        WS_METHODS.subscribeVcsBranch,
        WS_METHODS.vcsRefreshBranch,
        WS_METHODS.gitRunStackedAction,
        ORCHESTRATION_V2_WS_METHODS.getFullThreadDiff,
        ORCHESTRATION_V2_WS_METHODS.getTurnDiff,
      ]),
    );
    const host = makeHostDouble({
      command: () => ({
        type: "command_result",
        ok: false,
        error: { code: "failed_precondition", reason: "not_a_repository", message: "Not a git repo", retryable: false },
      }),
    });
    const err = await run(scoped((_h, wire) => Effect.flip(listGoat2VcsRefs(wire, { cwd: "/tmp" })), host));
    expect(err).toBeInstanceOf(GitCommandError);
    expect(err.detail).toBe("Not a git repo");
  });

  it("pushes live updates to subscribeVcsBranch and subscribeVcsStatus on refresh and stacked actions", async () => {
    let currentStatus = { ...SAMPLE_STATUS, refName: "feat/initial", aheadCount: 1 };
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "git_status") {
          return { type: "command_result", ok: true, value: { gitStatus: currentStatus } };
        }
        if (frame.type === "git_run_action") {
          currentStatus = { ...currentStatus, refName: "feat/after-action", aheadCount: 3 };
          return {
            type: "command_result",
            ok: true,
            value: {
              gitAction: {
                action: frame.action,
                branch: { status: "created", name: "feat/after-action" },
                commit: { status: "created", commitSha: "def456", subject: "Commit" },
                push: { status: "skipped_not_requested" },
                pr: { status: "skipped_not_requested" },
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    const { statusEvents, branchEvents } = await run(
      scoped(
        (_h, wire) =>
          Effect.gen(function* () {
            const statusReady = yield* Deferred.make<void>();
            const branchReady = yield* Deferred.make<void>();
            const statusFiber = yield* Effect.forkChild(
              subscribeGoat2VcsStatus(wire, { cwd: "/repo" }).pipe(
                Stream.tap(() => Deferred.succeed(statusReady, undefined).pipe(Effect.ignore)),
                Stream.take(4),
                Stream.runCollect,
              ),
            );
            const branchFiber = yield* Effect.forkChild(
              subscribeGoat2VcsBranch(wire, { cwd: "/repo" }).pipe(
                Stream.tap(() => Deferred.succeed(branchReady, undefined).pipe(Effect.ignore)),
                Stream.take(3),
                Stream.runCollect,
              ),
            );
            yield* Deferred.await(statusReady);
            yield* Deferred.await(branchReady);

            currentStatus = { ...currentStatus, refName: "feat/refreshed", aheadCount: 2 };
            yield* refreshGoat2VcsBranch(wire, { cwd: "/repo" });
            currentStatus = { ...currentStatus, aheadCount: 3 };
            yield* refreshGoat2VcsStatus(wire, { cwd: "/repo" });

            yield* runGoat2GitStackedAction(wire, {
              actionId: "act-live",
              cwd: "/repo",
              action: "commit",
              featureBranch: true,
              commitMessage: "Commit",
            }).pipe(Stream.runDrain);

            const statusEvents = yield* Fiber.join(statusFiber);
            const branchEvents = yield* Fiber.join(branchFiber);
            return { statusEvents, branchEvents };
          }),
        host,
      ),
    );

    expect(branchEvents).toEqual([
      { refName: "feat/initial", isRepo: true },
      { refName: "feat/refreshed", isRepo: true },
      { refName: "feat/after-action", isRepo: true },
    ]);
    expect(
      statusEvents.map((event) =>
        event._tag === "snapshot" ? [event.local.refName, event.remote?.aheadCount] : null,
      ),
    ).toEqual([
      ["feat/initial", 1],
      ["feat/refreshed", 2],
      ["feat/refreshed", 3],
      ["feat/after-action", 3],
    ]);
  });
});
