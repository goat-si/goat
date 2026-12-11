import { describe, expect, it } from "@effect/vitest";
import {
  GitCommandError,
  ORCHESTRATION_V2_WS_METHODS,
  ThreadId,
  WS_METHODS,
} from "@goat2/contracts";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import {
  createGoat2VcsRef,
  deleteGoat2GitBranch,
  getGoat2FullThreadDiff,
  getGoat2TurnDiff,
  listGoat2VcsRefs,
  refreshGoat2VcsBranch,
  refreshGoat2VcsStatus,
  registerGoat2GitMethods,
  remoteGitStatusBound,
  removeGoat2VcsWorktree,
  runGoat2GitStackedAction,
  subscribeGoat2VcsBranch,
  subscribeGoat2VcsStatus,
  switchGoat2VcsRef,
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
  it("accepts Unicode whitespace as a git pull ref", async () => {
    const methods = registerGoat2GitMethods();
    const host = makeHostDouble({
      subscriptions: { subscribe_host_status: [{ type: "host_status", gitPull: true } as never] },
      command: () => ({ type: "command_result", ok: true, value: { gitPull: { status: "pulled", refName: "\u00a0", upstreamRef: "\u00a0" } } } as never),
    });
    const result = await run(scoped((_host, wire) => methods[WS_METHODS.vcsPull](wire, { cwd: "/repo" }), host));
    expect(result).toEqual({ status: "pulled", refName: "\u00a0", upstreamRef: "\u00a0" });
  });

  it("routes remote Git status and refs to the thread owner", async () => {
    const host = makeHostDouble({ command: (frame) => frame.type === "git_status"
      ? { type: "command_result", ok: true, value: { gitStatus: SAMPLE_STATUS } }
      : { type: "command_result", ok: true, value: { listRefs: { refs: [], isRepo: true, hasPrimaryRemote: true, nextCursor: null, totalCount: 0 } } } });
    const threadId = ThreadId.make("goat2-remote:node:thread");
    await run(scoped((_h, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remotePanels: true });
      yield* refreshGoat2VcsStatus(wire, { cwd: "/repo", threadId });
      yield* listGoat2VcsRefs(wire, { cwd: "/repo", threadId });
      yield* switchGoat2VcsRef(wire, { cwd: "/repo", refName: "branch", threadId });
      yield* createGoat2VcsRef(wire, { cwd: "/repo", refName: "new", threadId });
    }), host));
    for (const type of ["git_status", "list_refs", "git_checkout_branch", "git_create_branch"]) expect(host.sent.find((frame) => frame.type === type)).toMatchObject({ threadId: "thread", machine: { nodeId: "node", name: "node" } });
  });

  it("ends a remote thread's Git status the host never answers with an error (lane goat2_remote_workspace_identity)", async () => {
    // No answer to git_status, ever: a peer panel request stuck on the owner. The phone stops loading within the bound.
    const host = makeHostDouble({ command: (frame) => frame.type === "git_status" ? undefined : { type: "command_result", ok: true } });
    const previous = remoteGitStatusBound.ms;
    remoteGitStatusBound.ms = 200;
    try {
      const failure = await run(scoped((_h, wire) => Effect.gen(function* () {
        yield* wire.hello;
        host.push({ type: "host_status", remotePanels: true });
        return yield* Effect.flip(refreshGoat2VcsStatus(wire, { cwd: "/repo", threadId: "goat2-remote:node:thread" }));
      }), host));
      expect(failure).toMatchObject({ operation: "git_status", detail: "The machine running this thread did not answer in 1 s." });
      expect(host.sent.filter((frame) => frame.type === "git_status")).toHaveLength(1);
    } finally {
      remoteGitStatusBound.ms = previous;
    }
  });

  it("pulls a remote thread's branch on its owner machine, and a local cwd as a project pull", async () => {
    const methods = registerGoat2GitMethods();
    const host = makeHostDouble({
      subscriptions: { subscribe_host_status: [{ type: "host_status", gitPull: true, remotePanels: true } as never] },
      command: () => ({ type: "command_result", ok: true, value: { gitPull: { status: "pulled", refName: "main", upstreamRef: "origin/main" } } } as never),
    });
    await run(scoped((_h, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remotePanels: true, gitPull: true });
      yield* methods[WS_METHODS.vcsPull](wire, { cwd: "/repo", threadId: "goat2-remote:node:thread" });
      yield* methods[WS_METHODS.vcsPull](wire, { cwd: "/local" });
    }), host));
    const pulls = host.sent.filter((frame) => String(frame.type) === "git_pull");
    expect(pulls[0]).toMatchObject({ cwd: "/repo", threadId: "thread", machine: { nodeId: "node", name: "node" } });
    expect(pulls[0]).not.toHaveProperty("cwdOnlyIntent");
    expect(pulls[1]).toMatchObject({ cwd: "/local", cwdOnlyIntent: "project" });
    expect(pulls[1]).not.toHaveProperty("threadId");
  });

  it("gates vcs.pull on host_status.gitPull and maps the pull result", async () => {
    const methods = registerGoat2GitMethods();
    expect(methods[WS_METHODS.vcsPull]).toBeDefined();
    const disabled = makeHostDouble({ subscriptions: { subscribe_host_status: [{ type: "host_status" } as never] } });
    const disabledResult = await run(scoped((_host, wire) => Effect.flip(methods[WS_METHODS.vcsPull](wire, { cwd: "/repo" })), disabled));
    expect(disabledResult).toBeInstanceOf(GitCommandError);
    expect(disabled.sent.some((frame) => String(frame.type) === "git_pull")).toBe(false);

    const enabled = makeHostDouble({
      subscriptions: { subscribe_host_status: [{ type: "host_status", gitPull: true } as never] },
      command: () => ({ type: "command_result", ok: true, value: { gitPull: { status: "pulled", refName: "main", upstreamRef: "origin/main" } } } as never),
    });
    const result = await run(scoped((_host, wire) => methods[WS_METHODS.vcsPull](wire, { cwd: "/repo" }), enabled));
    expect(result).toEqual({ status: "pulled", refName: "main", upstreamRef: "origin/main" });
    expect(enabled.sent.some((frame) => String(frame.type) === "git_pull")).toBe(true);
  });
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
              ...{ branchName: "feat/ship", prTitle: "Ship", prBody: "Details", prBaseBranch: "main", prDraft: false },
              ...{ cwdOnlyIntent: "local_draft" as const },
            }).pipe(Stream.runCollect);
            return { refs, status, statusEvents, branchEvents, actionEvents };
          }),
        host,
      ),
    );
    expect(host.sent.find((frame) => frame.type === "git_run_action")).toMatchObject({
      type: "git_run_action", cwdOnlyIntent: "local_draft", branchName: "feat/ship",
      prTitle: "Ship", prBody: "Details", prBaseBranch: "main", prDraft: false,
    });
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

  it("requests scope 'turn' with Turn 1 runId when fromTurnCount=0 and toTurnCount=1 in a multi-turn thread", async () => {
    const diffCalls: Array<{ scope: string; runId?: string | undefined }> = [];
    const host = makeHostDouble({
      read: (frame) => {
        if (frame.type === "vcs_diff") {
          diffCalls.push({ scope: frame.scope, runId: frame.runId });
          const isTurn1 = frame.scope === "turn" && frame.runId === "run-1";
          return {
            type: "vcs_diff",
            reqId: frame.reqId,
            threadId: frame.threadId,
            diff: {
              scope: frame.scope,
              state: "ready",
              ...(frame.runId !== undefined ? { runId: frame.runId } : {}),
              from: "sha-0",
              to: isTurn1 ? "sha-1" : "sha-3",
              files: [{ path: isTurn1 ? "a.ts" : "all.ts", previousPath: null, additions: 1, deletions: 0 }],
              totals: { count: 1, additions: 1, deletions: 0 },
              turns: [
                { turn: 1, runId: "run-1", status: "ready", capturedAt: "2026-12-01T00:01:00.000Z" },
                { turn: 2, runId: "run-2", status: "ready", capturedAt: "2026-12-01T00:02:00.000Z" },
                { turn: 3, runId: "run-3", status: "ready", capturedAt: "2026-12-01T00:03:00.000Z" },
              ],
            },
          };
        }
        if (frame.type === "vcs_patch") {
          return {
            type: "vcs_patch",
            reqId: frame.reqId,
            threadId: frame.threadId,
            patch: {
              from: frame.from,
              to: frame.to,
              patch: frame.to === "sha-1" ? "diff turn-1" : "diff full-thread",
              truncated: false,
            },
          };
        }
        return undefined;
      },
    });

    const { turn1, fullRange } = await run(
      scoped(
        (_h, wire) =>
          Effect.gen(function* () {
            const turn1 = yield* getGoat2TurnDiff(wire, {
              threadId: ThreadId.make("t-multi"),
              fromTurnCount: 0,
              toTurnCount: 1,
            });
            const fullRange = yield* getGoat2TurnDiff(wire, {
              threadId: ThreadId.make("t-multi"),
              fromTurnCount: 0,
              toTurnCount: 3,
            });
            return { turn1, fullRange };
          }),
        host,
      ),
    );

    expect(turn1.diff).toBe("diff turn-1");
    expect(fullRange.diff).toBe("diff full-thread");
    expect(diffCalls).toEqual([
      { scope: "thread", runId: undefined },
      { scope: "turn", runId: "run-1" },
      { scope: "thread", runId: undefined },
      { scope: "thread", runId: undefined },
    ]);
  });

  it("wires git_create_branch, git_checkout_branch, git_delete_branch, and remove_worktree", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "git_create_branch") {
          return { type: "command_result", ok: true, value: { gitCreateBranch: { branch: frame.branch, commitSha: "abc1234", checkedOut: Boolean(frame.checkout) } } };
        }
        if (frame.type === "git_checkout_branch") {
          return { type: "command_result", ok: true, value: { gitCheckoutBranch: { branch: frame.branch, commitSha: "def5678" } } };
        }
        if (frame.type === "git_delete_branch") {
          return { type: "command_result", ok: true, value: { gitDeleteBranch: { branch: frame.branch, forced: Boolean(frame.force), deletedSha: "abc1234" } } };
        }
        if (frame.type === "remove_worktree" || frame.type === "git_status") {
          return { type: "command_result", ok: true };
        }
        return undefined;
      },
    });

    const { created, switched, sent } = await run(
      scoped(
        (h, wire) =>
          Effect.gen(function* () {
            const created = yield* createGoat2VcsRef(wire, { cwd: "/repo", refName: "feat/new", switchRef: true });
            const switched = yield* switchGoat2VcsRef(wire, { cwd: "/repo", refName: "main" });
            yield* deleteGoat2GitBranch(wire, { cwd: "/repo", branch: "feat/new", force: true });
            yield* removeGoat2VcsWorktree(wire, { cwd: "/repo", path: "/repo-wt", force: true });
            return { created, switched, sent: h.sent };
          }),
        host,
      ),
    );

    expect(created).toEqual({ refName: "feat/new" });
    expect(switched).toEqual({ refName: "main" });
    expect(sent).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ type: "git_create_branch", cwd: "/repo", branch: "feat/new", checkout: true }),
        expect.objectContaining({ type: "git_checkout_branch", cwd: "/repo", branch: "main" }),
        expect.objectContaining({ type: "git_delete_branch", cwd: "/repo", branch: "feat/new", force: true }),
        expect.objectContaining({ type: "remove_worktree", path: "/repo-wt", force: true }),
      ]),
    );
  });

  it("streams live git_action_progress events (phase, hook_started, hook_output, hook_finished) before action_finished", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "git_status") {
          return { type: "command_result", ok: true, value: { gitStatus: SAMPLE_STATUS } };
        }
        if (frame.type === "git_run_action") {
          host.push({
            type: "git_action_progress",
            reqId: frame.reqId,
            cwd: frame.cwd,
            action: frame.action,
            event: { kind: "action_started", phases: ["commit"] },
          });
          host.push({
            type: "git_action_progress",
            reqId: frame.reqId,
            cwd: frame.cwd,
            action: frame.action,
            event: { kind: "phase_started", phase: "commit", label: "Committing..." },
          });
          host.push({
            type: "git_action_progress",
            reqId: frame.reqId,
            cwd: frame.cwd,
            action: frame.action,
            event: { kind: "hook_started", hookName: "pre-commit" },
          });
          host.push({
            type: "git_action_progress",
            reqId: frame.reqId,
            cwd: frame.cwd,
            action: frame.action,
            event: { kind: "hook_output", hookName: "pre-commit", stream: "stdout", text: "lint ok" },
          });
          host.push({
            type: "git_action_progress",
            reqId: frame.reqId,
            cwd: frame.cwd,
            action: frame.action,
            event: { kind: "hook_output", hookName: "pre-commit", stream: "stderr", text: "1 warning" },
          });
          host.push({
            type: "git_action_progress",
            reqId: frame.reqId,
            cwd: frame.cwd,
            action: frame.action,
            event: { kind: "hook_finished", hookName: "pre-commit", exitCode: 0, durationMs: 42 },
          });
          return {
            type: "command_result",
            ok: true,
            value: {
              gitAction: {
                action: frame.action,
                branch: { status: "skipped_not_requested" },
                commit: { status: "created", commitSha: "def456", subject: "Hooked commit" },
                push: { status: "skipped_not_requested" },
                pr: { status: "skipped_not_requested" },
              },
            },
          };
        }
        return undefined;
      },
    });
    const events = await run(
      scoped(
        (_h, wire) =>
          runGoat2GitStackedAction(wire, {
            actionId: "act-hook-1",
            cwd: "/repo",
            action: "commit",
            commitMessage: "Hooked commit",
            cwdOnlyIntent: "local_draft",
          }).pipe(Stream.runCollect),
        host,
      ),
    );
    expect(events.map((e) => e.kind)).toEqual([
      "action_started",
      "phase_started",
      "hook_started",
      "hook_output",
      "hook_output",
      "hook_finished",
      "action_finished",
    ]);
    expect(events[2]).toMatchObject({ actionId: "act-hook-1", kind: "hook_started", hookName: "pre-commit" });
    expect(events[3]).toMatchObject({ kind: "hook_output", stream: "stdout", text: "lint ok" });
    expect(events[4]).toMatchObject({ kind: "hook_output", stream: "stderr", text: "1 warning" });
    expect(events[5]).toMatchObject({ kind: "hook_finished", hookName: "pre-commit", exitCode: 0, durationMs: 42 });
  });

  it("streams live vcs_status_changed, vcs_branch_changed, and vcs_refresh_upstream when host_status.vcsLiveStatus is true", async () => {
    const host = makeHostDouble({
      subscriptions: {
        subscribe_host_status: [{ type: "host_status", vcsLiveStatus: true } as never],
        subscribe_vcs_status: [
          {
            type: "vcs_status_changed",
            cwd: "/repo-live",
            revision: 1,
            updateKind: "snapshot",
            status: { ...SAMPLE_STATUS, behindCount: 0 },
          } as never,
          {
            type: "vcs_status_changed",
            cwd: "/repo-live",
            revision: 2,
            updateKind: "local",
            status: {
              ...SAMPLE_STATUS,
              workingTree: { ...SAMPLE_STATUS.workingTree, insertions: 9 },
              behindCount: 0,
            },
          } as never,
          {
            type: "vcs_status_changed",
            cwd: "/repo-live",
            revision: 3,
            updateKind: "remote",
            status: {
              ...SAMPLE_STATUS,
              workingTree: { ...SAMPLE_STATUS.workingTree, insertions: 9 },
              behindCount: 2,
            },
          } as never,
        ],
        subscribe_vcs_branch: [
          { type: "vcs_branch_changed", cwd: "/repo-live", refName: "main", isRepo: true } as never,
          { type: "vcs_branch_changed", cwd: "/repo-live", refName: "feat/live", isRepo: true } as never,
        ],
      },
      command: (frame) => {
        if (frame.type === "vcs_refresh_upstream") {
          return {
            type: "command_result",
            ok: true,
            value: { gitStatus: { ...SAMPLE_STATUS, behindCount: 3 } },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    const { statusEvents, branchEvents, refreshed } = await run(
      scoped(
        (_h, wire) =>
          Effect.gen(function* () {
            yield* wire.subscribe({ type: "subscribe_host_status" }).pipe(Stream.take(1), Stream.runDrain);
            const statusEvents = yield* subscribeGoat2VcsStatus(wire, { cwd: "/repo-live" }).pipe(
              Stream.take(5),
              Stream.runCollect,
            );
            const branchEvents = yield* subscribeGoat2VcsBranch(wire, { cwd: "/repo-live" }).pipe(
              Stream.take(2),
              Stream.runCollect,
            );
            const refreshed = yield* refreshGoat2VcsStatus(wire, { cwd: "/repo-live" });
            return { statusEvents, branchEvents, refreshed };
          }),
        host,
      ),
    );

    expect(host.sent.some((f) => f.type === "subscribe_vcs_status")).toBe(true);
    expect(host.sent.some((f) => f.type === "subscribe_vcs_branch")).toBe(true);
    expect(host.sent.some((f) => f.type === "vcs_refresh_upstream")).toBe(true);
    expect(statusEvents[0]).toMatchObject({ _tag: "snapshot", local: { refName: "feat/mobile" }, remote: { behindCount: 0 } });
    expect(statusEvents[1]).toMatchObject({ _tag: "localUpdated", local: { workingTree: { insertions: 9 } } });
    expect(statusEvents[3]).toMatchObject({ _tag: "remoteUpdated", remote: { behindCount: 2 } });
    expect(branchEvents).toEqual([
      { refName: "main", isRepo: true },
      { refName: "feat/live", isRepo: true },
    ]);
    expect(refreshed.behindCount).toBe(3);
  });
});
