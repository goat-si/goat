import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as ServerConfig from "../config.ts";
import * as GitManager from "../git/GitManager.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as ProjectService from "../project/ProjectService.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import * as WorktreeInventoryService from "./WorktreeInventoryService.ts";
import {
  type OrchestrationV2ThreadShell,
  type OrchestrationV2ShellThreadStatus,
  ProjectId,
  ThreadId,
} from "@goat/contracts";

interface ThreadFixture {
  readonly id: string;
  readonly worktreePath: string;
  readonly status?: OrchestrationV2ShellThreadStatus;
  readonly activeRunId?: string | null;
  readonly archived?: boolean;
  readonly branch?: string;
}

const shell = (fixture: ThreadFixture) =>
  ({
    id: ThreadId.make(fixture.id),
    projectId: ProjectId.make("project-1"),
    title: "Thread " + fixture.id,
    branch: fixture.branch ?? null,
    worktreePath: fixture.worktreePath,
    status: fixture.status ?? "completed",
    activeRunId: fixture.activeRunId ?? null,
    latestRunId: null,
    latestUserMessageAt: null,
    pendingRuntimeRequest: null,
    pendingBackgroundTasks: [],
  }) as unknown as OrchestrationV2ThreadShell;

/**
 * A repository cloned from a bare origin, registered as the only project, with
 * GOAT's thread list and pull request lookup under the test's control.
 */
export const fixture = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem;
  const config = yield* ServerConfig.ServerConfig;
  const git = yield* GitVcsDriver.GitVcsDriver;
  const run = (cwd: string, args: ReadonlyArray<string>) =>
    git.execute({ operation: "worktree-inventory-test", cwd, args });
  const root = yield* fs.realPath(yield* fs.makeTempDirectoryScoped({ prefix: "wt-inventory-" }));
  const origin = root + "/origin.git";
  const repo = root + "/repo";
  yield* run(root, ["init", "--bare", "-b", "main", origin]);
  yield* run(root, ["clone", origin, repo]);
  yield* run(repo, ["config", "user.email", "wt@example.test"]);
  yield* run(repo, ["config", "user.name", "Worktree test"]);
  yield* run(repo, ["commit", "--allow-empty", "-m", "initial"]);
  yield* run(repo, ["push", "origin", "HEAD:main"]);
  yield* fs.makeDirectory(config.worktreesDir, { recursive: true });
  const worktreesDir = yield* fs.realPath(config.worktreesDir);
  let threads: Array<ThreadFixture> = [];
  let mergedPullRequests: Array<{ branch: string; headSha: string }> = [];
  // Runs while removal waits on the pull request lookup, between its checks and the deletion.
  let duringPullRequestLookup: Effect.Effect<void> = Effect.void;
  // Runs while a sweep lists the projects, before any worktree is checked.
  let duringScan: Effect.Effect<void> = Effect.void;

  // GOAT places worktrees at <worktrees folder>/<repository>/<name>.
  const addWorktree = (branch: string, at = worktreesDir + "/repo/" + branch) =>
    run(repo, ["worktree", "add", "-b", branch, at]).pipe(Effect.as(at));
  const commit = (cwd: string) =>
    run(cwd, ["commit", "--allow-empty", "-m", "work"]).pipe(
      Effect.andThen(run(cwd, ["rev-parse", "HEAD"])),
      Effect.map((result) => result.stdout.trim()),
    );

  const context = yield* Layer.build(WorktreeInventoryService.layer).pipe(
    Effect.provideService(ThreadManagementService.ThreadManagementService, {
      getShellSnapshot: (options?: { location?: string }) =>
        Effect.sync(() => ({
          threads: threads
            .filter((thread) => (thread.archived === true) === (options?.location === "archive"))
            .map(shell),
          archivedThreads: [],
        })),
      getReviewLedgerEntries: () => Effect.die("unused review ledger query"),
      getThreadShell: (id: string) =>
        Effect.sync(() => {
          const thread = threads.find((entry) => entry.id === id);
          return thread === undefined ? null : shell(thread);
        }),
    } as unknown as ThreadManagementService.ThreadManagementService["Service"]),
    Effect.provideService(ProjectService.ProjectService, {
      listShells: () =>
        duringScan.pipe(Effect.as([{ id: ProjectId.make("project-1"), workspaceRoot: repo }])),
    } as unknown as ProjectService.ProjectService["Service"]),
    Effect.provideService(GitManager.GitManager, {
      branchPullRequest: (input: { branch: string }) =>
        duringPullRequestLookup.pipe(
          Effect.andThen(
            Effect.sync(() => {
              const merged = mergedPullRequests.find((entry) => entry.branch === input.branch);
              return merged === undefined
                ? null
                : { number: 7, state: "merged", headRef: input.branch, headSha: merged.headSha };
            }),
          ),
        ),
    } as unknown as GitManager.GitManager["Service"]),
  );
  const service = Context.get(context, WorktreeInventoryService.WorktreeInventoryService);

  return {
    service,
    fs,
    repo,
    run,
    addWorktree,
    commit,
    setThreads: (next: Array<ThreadFixture>) => {
      threads = next;
    },
    setMergedPullRequest: (
      next:
        | { branch: string; headSha: string }
        | ReadonlyArray<{ branch: string; headSha: string }>
        | null,
    ) => {
      mergedPullRequests = next === null ? [] : "branch" in next ? [next] : [...next];
    },
    setDuringPullRequestLookup: (next: Effect.Effect<void>) => {
      duringPullRequestLookup = next;
    },
    setDuringScan: (next: Effect.Effect<void>) => {
      duringScan = next;
    },
    root,
  };
});

export const testLayer = GitVcsDriver.layer.pipe(
  Layer.provideMerge(ServerSettings.layerTest({})),
  Layer.provideMerge(ServerConfig.layerTest(process.cwd(), { prefix: "wt-inventory-config-" })),
  Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
);
