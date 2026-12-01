import {
  MessageId,
  ORCHESTRATION_V2_WS_METHODS,
  OrchestrationSearchThreadsError,
  ProjectId,
  ThreadId,
  type OrchestrationThreadSearchMatch,
  type OrchestrationV2SearchThreadsInput,
  type OrchestrationV2SearchThreadsResult,
} from "@goat/contracts";
import * as Effect from "effect/Effect";
import { isGoat2FolderProjectId } from "./shellProjection.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

const FALLBACK_PROJECT_ID = ProjectId.make("goat2-folder:");

function wireDetail(error: unknown, fallback: string): string {
  if (error instanceof Goat2CommandError || error instanceof Goat2WireError) {
    return error.message || fallback;
  }
  if (error instanceof Goat2WireClosedError || error instanceof Goat2ResultUnknownError) {
    return error.reason || fallback;
  }
  if (error instanceof Error && error.message.trim().length > 0) return error.message;
  return fallback;
}

export function searchGoat2Threads(
  wire: Wire,
  input: OrchestrationV2SearchThreadsInput,
): Effect.Effect<OrchestrationV2SearchThreadsResult, OrchestrationSearchThreadsError> {
  const realProjectIds = input.projectIds?.filter((id) => !isGoat2FolderProjectId(id));
  if (
    input.projectIds !== undefined &&
    input.projectIds.length > 0 &&
    (realProjectIds === undefined || realProjectIds.length === 0)
  ) {
    return Effect.succeed<OrchestrationV2SearchThreadsResult>({ matches: [] });
  }
  return wire
    .command({
      type: "search_threads",
      query: input.query,
      ...(realProjectIds !== undefined && realProjectIds.length > 0
        ? { projectIds: [...realProjectIds] }
        : {}),
      ...(input.titlesOnly !== undefined ? { titlesOnly: input.titlesOnly } : {}),
      ...(input.limit !== undefined ? { limit: input.limit } : {}),
    })
    .pipe(
      Effect.flatMap((value) => {
        const result = value?.searchThreads;
        if (!result) {
          return Effect.fail(
            new OrchestrationSearchThreadsError({
              message: "Host did not return thread search results",
            }),
          );
        }
        const matches: Array<OrchestrationThreadSearchMatch> = result.matches.map((hit) => ({
          threadId: ThreadId.make(hit.threadId),
          projectId: hit.projectId ? ProjectId.make(hit.projectId) : FALLBACK_PROJECT_ID,
          source: hit.source === "assistant" ? "assistant" : "user",
          snippet: hit.snippet.slice(0, 240),
          messageCreatedAt: hit.messageCreatedAt ?? null,
          ...(hit.messageId && hit.messageId.trim().length > 0
            ? { messageId: MessageId.make(hit.messageId) }
            : {}),
        }));
        return Effect.succeed<OrchestrationV2SearchThreadsResult>({ matches });
      }),
      Effect.mapError((error) =>
        error instanceof OrchestrationSearchThreadsError
          ? error
          : new OrchestrationSearchThreadsError({
              message: wireDetail(error, "Failed to search threads"),
              cause: error,
            }),
      ),
    );
}

export const registerGoat2SearchMethods = () => ({
  [ORCHESTRATION_V2_WS_METHODS.searchThreads]: (wire: Wire, input: unknown) =>
    searchGoat2Threads(wire, input as OrchestrationV2SearchThreadsInput),
});
