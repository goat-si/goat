import { encodeRemoteMachineThreadId, rememberRemoteMachine } from "./remoteThreadIdentity.ts";
import {
  MessageId,
  ORCHESTRATION_V2_WS_METHODS,
  OrchestrationSearchThreadsError,
  ProjectId,
  ThreadId,
  type OrchestrationThreadSearchMatch,
  type OrchestrationV2SearchThreadsInput,
  type OrchestrationV2SearchThreadsResult,
} from "@goat2/contracts";
import type { ThreadSearchHit } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import { folderProjectIdOf, isGoat2FolderProjectId, remoteFolderProjectIdOf } from "./shellProjection.ts";
import { getGoat2RecordedCard, getGoat2ThreadCwd } from "./threadRegistry.ts";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

const FOLDER_PROJECT_PREFIX = "goat2-folder:";
const FALLBACK_PROJECT_ID = ProjectId.make(FOLDER_PROJECT_PREFIX);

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

function resolveHitProject(
  wire: Wire,
  hit: ThreadSearchHit,
): {
  readonly projectId: ProjectId;
  readonly known: boolean;
} {
  if (hit.projectId && hit.projectId.length > 0) {
    return { projectId: ProjectId.make(hit.projectId), known: true };
  }
  // The folder project the thread shows under (folderPlacement.ts): its checkout, or No project.
  const card = getGoat2RecordedCard(wire, hit.threadId, hit.host);
  const placed = card ? (hit.host ? remoteFolderProjectIdOf(card, hit.host) : folderProjectIdOf(card)) : null;
  if (placed !== null) return { projectId: ProjectId.make(placed), known: true };
  // A hit from another machine is looked up by its machine-qualified id: a local thread with the same id has its own cwd.
  const cwd = getGoat2ThreadCwd(wire, hit.host ? encodeRemoteMachineThreadId(hit.host, hit.threadId) : hit.threadId);
  if (cwd !== undefined && cwd.length > 0) {
    return { projectId: ProjectId.make(`${FOLDER_PROJECT_PREFIX}${cwd}`), known: true };
  }
  return { projectId: FALLBACK_PROJECT_ID, known: false };
}

export function searchGoat2Threads(
  wire: Wire,
  input: OrchestrationV2SearchThreadsInput,
): Effect.Effect<OrchestrationV2SearchThreadsResult, OrchestrationSearchThreadsError> {
  const requestedProjectIds = input.projectIds ?? [];
  const realProjectIds = requestedProjectIds.filter((id) => !isGoat2FolderProjectId(id));
  const folderProjectIds = requestedProjectIds.filter((id) => isGoat2FolderProjectId(id));
  const hasFolderScope = folderProjectIds.length > 0;
  const requestedProjectIdSet = hasFolderScope ? new Set<string>(requestedProjectIds) : null;

  return wire
    .command({
      type: "search_threads",
      query: input.query,
      // Only send projectIds to the host when every requested scope is a real project;
      // synthetic folder IDs (goat2-folder:<cwd>) are not known to the host search index.
      ...(!hasFolderScope && realProjectIds.length > 0
        ? { projectIds: [...realProjectIds] }
        : {}),
      ...(input.titlesOnly !== undefined ? { titlesOnly: input.titlesOnly } : {}),
      // When filtering client-side for synthetic folders, avoid truncating before filtering.
      ...(!hasFolderScope && input.limit !== undefined ? { limit: input.limit } : {}),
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
        const filtered: Array<OrchestrationThreadSearchMatch> = [];
        for (const hit of result.matches) {
          const resolved = resolveHitProject(wire, hit);
          if (requestedProjectIdSet !== null) {
            if (!resolved.known || !requestedProjectIdSet.has(resolved.projectId)) {
              continue;
            }
          }
          // A federated hit from another machine names that machine (host): keep it, as every other remote thread id
          // on the phone does, so opening it reaches the owner and never a same-id thread on the paired host.
          if (hit.host) rememberRemoteMachine(wire, { nodeId: hit.host, name: hit.hostName ?? hit.host });
          filtered.push({
            threadId: ThreadId.make(hit.host ? encodeRemoteMachineThreadId(hit.host, hit.threadId) : hit.threadId),
            projectId: resolved.projectId,
            source: hit.source === "assistant" ? "assistant" : "user",
            snippet: hit.snippet.slice(0, 240),
            messageCreatedAt: hit.messageCreatedAt ?? null,
            ...(hit.messageId && hit.messageId.trim().length > 0
              ? { messageId: MessageId.make(hit.messageId) }
              : {}),
          });
        }
        const matches =
          hasFolderScope && input.limit !== undefined
            ? filtered.slice(0, input.limit)
            : filtered;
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
