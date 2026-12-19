import { encodeRemoteMachineThreadId, rememberRemoteMachine, wireThread } from "./remoteThreadIdentity.ts";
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
import { ProjectCardPager, type ProjectPageAnswer } from "@goat2/client";
import type { HostFrame, ProjectCardRequest, ThreadCard, ThreadSearchHit } from "@goat2/contracts-rs";
import { Deferred, Effect, Stream } from "effect";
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
      Effect.tap(value => value?.searchThreads?.matches.length
        ? hydrateProjectHits(wire, value.searchThreads.matches).pipe(
            Effect.flatMap(ok => ok ? Effect.void : Effect.fail(
              new OrchestrationSearchThreadsError({ message: "Failed to load matching thread cards" }),
            )),
          )
        : Effect.void),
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

// The mobile UI retains a pager by environment. A wire may service it only
// between this shell's card_page + cards_caught_up and its finalizer.
type Answer = Extract<HostFrame, { type: "card_page" }>;
type Connection = {
  load: (request: ProjectCardRequest) => Promise<ProjectPageAnswer>;
  accept: (cards: readonly ThreadCard[]) => void;
  close: () => void;
  selected: (id: string) => void;
  hydrate: (hits: readonly ThreadSearchHit[]) => Effect.Effect<boolean>;
};

class ProjectPages {
  current?: Connection;
  readonly pager = new ProjectCardPager(
    request => this.current?.load(request) ?? Promise.reject(new Error("Shell disconnected")),
    cards => this.current?.accept(cards),
  );
}

const environments = new Map<string, ProjectPages>();
const connections = new WeakMap<Wire, Connection>();
const selected = new WeakMap<Wire, Map<string, number>>();

function pagesFor(environmentId: string) {
  let pages = environments.get(environmentId);
  if (!pages) {
    pages = new ProjectPages();
    environments.set(environmentId, pages);
  }
  return pages;
}

export function projectCardPagerFor(environmentId: string): ProjectCardPager {
  return pagesFor(environmentId).pager;
}

// wire.subscribe owns a fresh subId and sends unsubscribe on stream release,
// including interruption, host errors and a terminal frame in the same batch.
function readPage(wire: Wire, projectPage: ProjectCardRequest, includeRemote: boolean) {
  return wire.subscribe({ type: "subscribe_cards", after: null, includeRemote, projectPage }).pipe(
    Stream.takeUntil(frame => frame.type !== "card_changed" && frame.type !== "cards_changed"),
    Stream.runCollect,
    Effect.flatMap(frames => {
      const terminal = frames.at(-1);
      if (terminal?.type !== "card_page") return Effect.fail(new Error("Expected terminal card_page"));
      const cards: ThreadCard[] = [];
      for (const frame of frames) {
        if (frame.type === "card_changed") cards.push(frame.card);
        else if (frame.type === "cards_changed") cards.push(...frame.cards);
      }
      return Effect.succeed({ cards, pages: terminal.pages });
    }),
    Effect.timeout("15 seconds"),
  );
}

export function bindProjectPages(
  environmentId: string,
  wire: Wire,
  includeRemote: boolean,
  run: typeof Effect.runPromise,
  drainLive: Effect.Effect<void>,
  accept: Connection["accept"],
  fleetThreadPages = false,
) {
  const scope = pagesFor(environmentId);
  scope.current?.close();
  const { pager } = scope;
  pager.reset();
  let controller = new AbortController();
  let ready = Deferred.makeUnsafe<void>();
  let partial = false;
  const pending: Answer[] = [];
  const cancel = () => {
    controller.abort();
    controller = new AbortController();
  };
  const connection: Connection = {
    load(request) {
      if (
        !pager.supported ||
        (request.kind === "list" && !pager.fleetListSupported) ||
        (!includeRemote && "nodeId" in request && request.nodeId !== undefined)
      ) {
        return Promise.reject(new Error("Project paging unavailable"));
      }
      return run(readPage(wire, request, includeRemote).pipe(Effect.tap(() => drainLive)), { signal: controller.signal });
    },
    accept,
    selected(id) {
      if (!pager.supported || !pager.partial) return;
      const { threadId, machine } = wireThread(id, wire);
      if (!getGoat2RecordedCard(wire, threadId, machine?.nodeId)) {
        void pager.lookup([threadId], machine?.nodeId);
      }
    },
    hydrate(hits) {
      return Deferred.await(ready).pipe(Effect.flatMap(() => {
        if (scope.current !== connection) return Effect.succeed(false);
        if (!pager.supported || !pager.partial) return Effect.succeed(true);
        const groups = new Map<string | undefined, string[]>();
        for (const hit of hits) {
          const node = hit.host || undefined;
          if ((!includeRemote && node) || getGoat2RecordedCard(wire, hit.threadId, node)) continue;
          const ids = groups.get(node) ?? [];
          ids.push(hit.threadId);
          groups.set(node, ids);
        }
        return Effect.forEach([...groups], ([node, ids]) =>
          Effect.promise(() => scope.current === connection ? pager.lookup(ids, node) : Promise.resolve(false)))
          .pipe(Effect.map(results => results.every(Boolean)));
      }));
    },
    close() {
      if (scope.current !== connection) return;
      delete scope.current;
      connections.delete(wire);
      Deferred.doneUnsafe(ready, Effect.void);
      controller.abort();
      pager.disconnect();
    },
  };
  scope.current = connection;
  connections.set(wire, connection);
  return {
    close: connection.close,
    get partial() { return partial; },
    get current() { return scope.current === connection; },
    changed(id: string, nodeId?: string) {
      if (scope.current === connection) pager.changed(id, nodeId);
    },
    receive(frame: Answer) {
      if (scope.current !== connection) return;
      pending.push(frame);
      // Keep a partial boot cursorless even after the last browse page. Search
      // and selection may have populated unrelated rows in the same card map.
      partial ||= frame.pages.some(page => page.remaining > 0);
    },
    reset(nodeId?: string) {
      if (scope.current !== connection) return;
      cancel();
      if (nodeId === undefined) {
        pending.length = 0;
        partial = false;
        Deferred.doneUnsafe(ready, Effect.void);
        ready = Deferred.makeUnsafe<void>();
      }
      pager.reset(nodeId);
    },
    caughtUp() {
      if (scope.current !== connection) return;
      if (pending.length) {
        cancel();
        for (const frame of pending.splice(0)) pager.replace(frame.pages, frame.nodeId, "settled");
        pager.setFleetListSupport(fleetThreadPages);
        for (const id of selected.get(wire)?.keys() ?? []) connection.selected(id);
      } else if (!pager.supported) {
        // A legacy peer ignored the opt-in. Never probe it with a one-shot:
        // that would start another unbounded live subscription.
        pager.reset();
      } else {
        pager.setFleetListSupport(fleetThreadPages);
      }
      Deferred.doneUnsafe(ready, Effect.void);
    },
  };
}

function hydrateProjectHits(wire: Wire, hits: readonly ThreadSearchHit[]) {
  return connections.get(wire)?.hydrate(hits) ?? Effect.succeed(true);
}

// A restored detail route can subscribe before the shell or after catch-up.
// Keep it in the lookup set only while its thread stream is actually mounted.
export function withProjectSelection<A, E>(wire: Wire, id: string, stream: Stream.Stream<A, E>) {
  return Stream.unwrap(Effect.acquireRelease(
    Effect.sync(() => {
      const ids = selected.get(wire) ?? new Map<string, number>();
      selected.set(wire, ids);
      ids.set(id, (ids.get(id) ?? 0) + 1);
      connections.get(wire)?.selected(id);
      return ids;
    }),
    ids => Effect.sync(() => {
      const count = ids.get(id) ?? 0;
      if (count <= 1) ids.delete(id);
      else ids.set(id, count - 1);
    }),
  ).pipe(Effect.as(stream)));
}
