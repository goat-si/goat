// v1 reference: packages/contracts/src/pullRequest.ts:698-764, apps/server/src/ws.ts:2564-2572.
// The session gates each handler on the command advertised in host_status.
import {
  PullRequestActivity, PullRequestDiffInput, PullRequestDiffResult, PullRequestDiffFileContentsInput,
  PullRequestDiffFileContentsResult, PullRequestLinkedThreadsResult, PullRequestOperationError,
  PullRequestFilesViewedResult, PullRequestRef, WS_METHODS,
} from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type { CommandBody } from "./frames.ts";
import { mapPullRequestError, resolveProjectCwd, toWirePullRequestRef } from "./prMethods.ts";
import { REMOTE_MACHINE_ID_PREFIX } from "./remoteThreadIdentity.ts";
import type { Goat2Wire } from "./threadRegistry.ts";

function read(wire: Goat2Wire, input: PullRequestRef & { readonly threadId?: string }, operation: string, type: string, field: string, extra: Record<string, unknown> = {}) {
  if (input.threadId?.startsWith(REMOTE_MACHINE_ID_PREFIX)) return Effect.fail(new PullRequestOperationError({ operation, detail: "This pull request operation on another machine is not available from here yet." }));
  return resolveProjectCwd(wire, input, operation).pipe(
    Effect.flatMap((cwd) => wire.command({ type, cwd, pullRequest: toWirePullRequestRef(input), ...extra } as unknown as CommandBody)),
    Effect.flatMap((result) => {
      const value = (result as unknown as Record<string, unknown> | undefined)?.[field];
      return value === undefined
        ? Effect.fail(new PullRequestOperationError({ operation, detail: `Host did not return ${operation}` }))
        : Effect.succeed(value);
    }),
    Effect.mapError((error) => mapPullRequestError(operation, error)),
  );
}
function decodeError(operation: string, cause: unknown) {
  return new PullRequestOperationError({ operation, detail: `Invalid ${operation} response`, cause });
}
export function getGoat2PullRequestTimeline(wire: Goat2Wire, input: PullRequestRef & { readonly threadId?: string }) {
  return read(wire, input, "activity", "pull_request_timeline", "pullRequestTimeline").pipe(
    Effect.flatMap((value) => Effect.try({ try: () => Schema.decodeUnknownSync(PullRequestActivity)(value), catch: (error) => decodeError("activity", error) })),
  );
}
export function getGoat2PullRequestDiff(wire: Goat2Wire, input: PullRequestDiffInput & { readonly threadId?: string }) {
  return read(wire, input, "diff", "pull_request_diff", "pullRequestDiff", {
    ...(input.cursor === undefined ? {} : { cursor: input.cursor }),
    ...(input.commit === undefined ? {} : { commit: input.commit }),
    ...(input.path === undefined ? {} : { path: input.path }),
    ...(input.revision === undefined ? {} : { revision: input.revision }),
  }).pipe(Effect.flatMap((value) => Effect.try({ try: () => Schema.decodeUnknownSync(PullRequestDiffResult)(value), catch: (error) => decodeError("diff", error) })));
}
export function getGoat2PullRequestDiffFileContents(wire: Goat2Wire, input: PullRequestDiffFileContentsInput & { readonly threadId?: string }) {
  return read(wire, input, "diffFileContents", "pull_request_diff_file_contents", "pullRequestDiffFileContents", {
    ...(input.commit === undefined ? {} : { commit: input.commit }), changeType: input.changeType, oldPath: input.oldPath, newPath: input.newPath,
  }).pipe(Effect.flatMap((value) => Effect.try({ try: () => Schema.decodeUnknownSync(PullRequestDiffFileContentsResult)(value), catch: (error) => decodeError("diffFileContents", error) })));
}
export function getGoat2PullRequestLinkedThreads(wire: Goat2Wire, input: PullRequestRef & { readonly threadId?: string }) {
  return read(wire, input, "linkedThreads", "pull_request_linked_threads", "pullRequestLinkedThreads").pipe(
    Effect.flatMap((value) => Effect.try({ try: () => {
      if (value && typeof value === "object" && "threads" in value && Array.isArray(value.threads)) {
        value = { ...value, threads: value.threads.filter((thread: unknown) => !(thread && typeof thread === "object" && "projectId" in thread && thread.projectId === null)) };
      }
      return Schema.decodeUnknownSync(PullRequestLinkedThreadsResult)(value);
    }, catch: (error) => decodeError("linkedThreads", error) })),
  );
}
function withThread<T extends object>(value: T, original: unknown): T & { readonly threadId?: string } {
  const threadId = (original as { threadId?: unknown } | null)?.threadId;
  return typeof threadId === "string" ? { ...value, threadId } : value;
}

export const registerGoat2PrReadMethods = () => ({
  [WS_METHODS.pullRequestsFilesViewed]: (wire: Goat2Wire, input: unknown) => {
    const ref = withThread(Schema.decodeUnknownSync(PullRequestRef)(input), input);
    // The read frame has no account guard. Never fall through to a different viewer's marks.
    if (ref.expectedAccountId !== undefined) {
      return Effect.fail(new PullRequestOperationError({
        operation: "filesViewed", detail: "This host cannot verify the requested viewer for viewed files.",
      }));
    }
    return read(wire, ref, "filesViewed", "pull_request_viewed_files", "pullRequestViewedFiles").pipe(
      Effect.flatMap((value) => Effect.try({
        try: () => Schema.decodeUnknownSync(PullRequestFilesViewedResult)(value),
        catch: (cause) => decodeError("filesViewed", cause),
      })),
    );
  },
  [WS_METHODS.pullRequestsActivity]: (wire: Goat2Wire, input: unknown) => getGoat2PullRequestTimeline(wire, withThread(Schema.decodeUnknownSync(PullRequestRef)(input), input)),
  [WS_METHODS.pullRequestsLinkedThreads]: (wire: Goat2Wire, input: unknown) => getGoat2PullRequestLinkedThreads(wire, withThread(Schema.decodeUnknownSync(PullRequestRef)(input), input)),
  [WS_METHODS.pullRequestsDiffFileContents]: (wire: Goat2Wire, input: unknown) => getGoat2PullRequestDiffFileContents(wire, withThread(Schema.decodeUnknownSync(PullRequestDiffFileContentsInput)(input), input)),
  "pullRequests.diff": (wire: Goat2Wire, input: unknown) => getGoat2PullRequestDiff(wire, withThread(Schema.decodeUnknownSync(PullRequestDiffInput)(input), input)),
});
