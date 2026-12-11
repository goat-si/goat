// v1 packages/contracts/src/git.ts:174-180,315-321.
import { GitManagerError, GitPreparePullRequestThreadResult, type GitPreparePullRequestThreadInput } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { Goat2Wire } from "./threadRegistry.ts";

export function prepareGoat2PullRequestThread(wire: Goat2Wire, input: GitPreparePullRequestThreadInput) {
  return wire.command({ type: "git_prepare_pull_request_thread", cwd: input.cwd, reference: input.reference, mode: input.mode, ...(input.threadId ? { threadId: input.threadId } : {}) }).pipe(
    Effect.flatMap((result) => Effect.try({
      try: () => Schema.decodeUnknownSync(GitPreparePullRequestThreadResult)(result?.gitPreparePullRequestThread),
      catch: (cause) => cause,
    })),
    Effect.mapError((cause) => new GitManagerError({ operation: "preparePullRequestThread", cwd: input.cwd, detail: cause instanceof Error ? cause.message : "Could not prepare pull request checkout", cause })),
  );
}
